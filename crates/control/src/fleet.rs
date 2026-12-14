//! Optional single-team gateway for independent GoldenHoop API/worker pairs.
//! Each installation retains its local locks, runtime and metadata. Replicas
//! of this gateway share a placement ledger and never move an accepted job.
mod placement;
mod relay;

use crate::{
    admission,
    http::{self, ApiJson, ApiPath, ApiQuery, BearerAuth, HttpError},
};
use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderMap, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use futures_util::{StreamExt, stream};
use goldenhoop_protocol::*;
use goldenhoop_store::{FleetResource, Store, fingerprint};
use serde::{Deserialize, de::DeserializeOwned};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::time::{Instant, timeout};
use uuid::Uuid;
use zeroize::Zeroizing;

const INSTALLATION: &str = "x-goldenhoop-installation";
const MAX_WORKERS: usize = 64;
const RPC_SLOTS: usize = 64;
const EVENT_SLOTS: usize = 64;
const FILE_SLOTS: usize = 16;
const CONTROL_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Member {
    installation_id: Uuid,
    endpoint: String,
    token_file: PathBuf,
    #[serde(default)]
    drain: bool,
    #[serde(default)]
    cached_images: BTreeSet<String>,
    #[serde(default)]
    reserve_disk_bytes: u64,
}

struct Worker {
    config: Member,
    token: Zeroizing<String>,
    client: reqwest::Client,
    sample: tokio::sync::RwLock<Option<placement::Sample>>,
    in_flight: Arc<tokio::sync::Semaphore>,
    events: Arc<tokio::sync::Semaphore>,
    transfers: Arc<tokio::sync::Semaphore>,
    list_slots: tokio::sync::Semaphore,
}

struct Fleet {
    store: Store,
    members: BTreeMap<Uuid, Worker>,
    admission: Arc<admission::Admission>,
}

type Shared = Arc<Fleet>;

fn unavailable() -> ApiError {
    let mut error = ApiError::new(
        ErrorCode::BackendUnavailable,
        "worker unavailable or installation identity changed; retry with the same key",
    );
    error.retryable = true;
    error
}

fn invalid(message: &'static str) -> ApiError {
    ApiError::new(ErrorCode::InvalidRequest, message)
}

// Upstreams check the immutable installation before any side effects, even
// after DNS changes or restoration of a different database at the same URL.
pub(crate) async fn check_installation(
    State(actual): State<Uuid>,
    request: Request,
    next: Next,
) -> Response {
    let Some(value) = request.headers().get(INSTALLATION).cloned() else {
        return next.run(request).await;
    };
    if value.to_str().ok().and_then(|s| Uuid::parse_str(s).ok()) != Some(actual)
        || request.headers().get_all(INSTALLATION).iter().count() != 1
    {
        return HttpError::from(unavailable()).into_response();
    }
    let mut response = next.run(request).await;
    response.headers_mut().insert(INSTALLATION, value);
    response.headers_mut().insert(
        "x-goldenhoop-grants",
        axum::http::HeaderValue::from_static("1"),
    );
    response
}

impl Worker {
    fn new(mut config: Member, client: reqwest::Client) -> Result<Self, ApiError> {
        let url =
            reqwest::Url::parse(&config.endpoint).map_err(|_| invalid("invalid worker URL"))?;
        let loopback = url
            .host_str()
            .and_then(|s| s.trim_matches(['[', ']']).parse::<std::net::IpAddr>().ok())
            .is_some_and(|ip| ip.is_loopback());
        if !(url.scheme() == "https" || url.scheme() == "http" && loopback)
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
            || config.installation_id.is_nil()
            || config.cached_images.len() > 4096
        {
            return Err(invalid(
                "expected a worker identity and HTTPS or loopback HTTP origin",
            ));
        }
        config.endpoint = url.origin().ascii_serialization();
        let bytes = goldenhoop_credentials::read_private_config(&config.token_file)?;
        let token = Zeroizing::new(
            std::str::from_utf8(&bytes)
                .map_err(|_| invalid("invalid worker credential"))?
                .trim_end_matches(['\r', '\n'])
                .to_owned(),
        );
        BearerAuth::new(&token)?;
        Ok(Self {
            config,
            token,
            client,
            sample: Default::default(),
            in_flight: Arc::new(tokio::sync::Semaphore::new(RPC_SLOTS)),
            events: Arc::new(tokio::sync::Semaphore::new(EVENT_SLOTS)),
            transfers: Arc::new(tokio::sync::Semaphore::new(FILE_SLOTS)),
            list_slots: tokio::sync::Semaphore::new(8),
        })
    }

    fn request(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        self.client
            .request(method, format!("{}{path}", self.config.endpoint))
            .bearer_auth(self.token.as_str())
            .header(INSTALLATION, self.config.installation_id.to_string())
    }

    async fn send(&self, request: reqwest::RequestBuilder) -> Result<reqwest::Response, ApiError> {
        self.send_with_deadline(request, CONTROL_TIMEOUT).await
    }

    async fn send_with_deadline(
        &self,
        request: reqwest::RequestBuilder,
        deadline: Duration,
    ) -> Result<reqwest::Response, ApiError> {
        let response = timeout(deadline, request.send())
            .await
            .map_err(|_| unavailable())?
            .map_err(|_| unavailable())?;
        if response
            .headers()
            .get(INSTALLATION)
            .and_then(|h| h.to_str().ok())
            .and_then(|s| Uuid::parse_str(s).ok())
            != Some(self.config.installation_id)
        {
            return Err(unavailable());
        }
        Ok(response)
    }

    async fn fetch<T: DeserializeOwned>(&self, path: &str) -> Result<T, ApiError> {
        let response = self.send(self.request(Method::GET, path)).await?;
        if response.status() != StatusCode::OK {
            return Err(unavailable());
        }
        decode(response).await
    }
}

async fn decode<T: DeserializeOwned>(response: reqwest::Response) -> Result<T, ApiError> {
    let bytes = timeout(
        CONTROL_TIMEOUT,
        axum::body::to_bytes(Body::from_stream(response.bytes_stream()), 1024 * 1024),
    )
    .await
    .map_err(|_| unavailable())?
    .map_err(|_| unavailable())?;
    serde_json::from_slice(&bytes).map_err(|_| unavailable())
}

/// Serve the core SDK lifecycle and workspace file routes for a trusted team.
/// A dedicated routing store permits multiple stateless gateway replicas.
///
/// # Errors
/// Reject invalid credentials, duplicate installation IDs and unsafe origins.
pub async fn router(store: Store, token: &str, path: &Path) -> Result<Router, ApiError> {
    let auth = BearerAuth::new(token)?;
    let data = goldenhoop_credentials::read_private_config(path)?;
    let config: Vec<Member> =
        serde_json::from_slice(&data).map_err(|_| invalid("invalid fleet worker inventory"))?;
    if !(1..=MAX_WORKERS).contains(&config.len()) {
        return Err(invalid("fleet requires 1 to 64 workers"));
    }
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(2))
        .read_timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| unavailable())?;
    let mut members = BTreeMap::new();
    let mut endpoints = BTreeSet::new();
    for entry in config {
        let id = entry.installation_id;
        let worker = Worker::new(entry, client.clone())?;
        if id == store.installation_id()
            || !endpoints.insert(worker.config.endpoint.clone())
            || members.insert(id, worker).is_some()
        {
            return Err(invalid(
                "worker endpoints and installation IDs must be distinct; use a separate fleet database",
            ));
        }
    }
    let pool = Arc::new(Fleet {
        store,
        members,
        admission: admission::Admission::configured()?,
    });
    placement::refresh(&pool).await;
    let weak = Arc::downgrade(&pool);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(3)).await;
            let Some(fleet) = weak.upgrade() else {
                break;
            };
            placement::refresh(&fleet).await;
        }
    });
    let relay = relay::forward;
    Ok(Router::new()
        .route("/healthz", get(placement::health))
        .route("/readyz", get(placement::ready))
        .route("/metrics", get(placement::metrics))
        .route("/v1/profiles", get(placement::profiles))
        .route("/v1/sandboxes", post(relay::create).get(relay::list))
        .route("/v1/sandboxes/{id}", get(relay).delete(relay))
        .route("/v1/sandboxes/{id}/pause", post(relay))
        .route("/v1/sandboxes/{id}/resume", post(relay))
        .route("/v1/sandboxes/{id}/commands", post(relay))
        .route("/v1/sandboxes/{id}/diagnostics", get(relay))
        .route(
            "/v1/sandboxes/{id}/files",
            get(relay).put(relay).delete(relay),
        )
        .route("/v1/sandboxes/{id}/files/content", get(relay).put(relay))
        .route("/v1/sandboxes/{id}/files/upload", put(relay).delete(relay))
        .route("/v1/sandboxes/{id}/directories", get(relay))
        .route("/v1/operations/{id}", get(relay))
        .route("/v1/executions/{id}", get(relay))
        .route("/v1/executions/{id}/cancel", post(relay))
        .route("/v1/executions/{id}/events", get(relay))
        .fallback(http::not_found)
        .layer(DefaultBodyLimit::max(65536))
        .layer(middleware::from_fn_with_state(auth, http::authenticate))
        .layer(middleware::from_fn_with_state(
            pool.admission.clone(),
            admission::limit,
        ))
        .route("/livez", get(|| async { StatusCode::NO_CONTENT }))
        .with_state(pool))
}
