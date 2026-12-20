//! Short-lived, revocable document previews. No API or browser headers reach a guest.
//! The trusted viewer places the untrusted document in a separate opaque, scriptless frame.
use super::*;
use crate::security::Principal;
use axum::{Extension, body::Body, response::IntoResponse};
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::timeout;

#[derive(Clone)]
struct Link {
    _permit: Option<Arc<goldenhoop_store::capacity::Transient>>,
    sandbox: Uuid,
    port: u16,
    owner: Principal,
    expires: DateTime<Utc>,
    digest: [u8; 32],
}
pub(super) struct Links {
    entries: std::sync::Mutex<HashMap<Uuid, Link>>,
    slots: tokio::sync::Semaphore,
}
impl Default for Links {
    fn default() -> Self {
        Self {
            entries: Default::default(),
            slots: tokio::sync::Semaphore::new(16),
        }
    }
}
fn rejected() -> ApiError {
    ApiError::new(ErrorCode::NotFound, "preview unavailable or expired")
}
fn unavailable() -> ApiError {
    ApiError::new(
        ErrorCode::BackendUnavailable,
        "could not read the selected HTTP service",
    )
}
impl Links {
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, HashMap<Uuid, Link>>, ApiError> {
        let mut map = self.entries.lock().map_err(|_| unavailable())?;
        let now = Utc::now();
        map.retain(|_, v| v.expires > now);
        Ok(map)
    }
    fn lookup(&self, id: Uuid, token: &str) -> Result<Link, ApiError> {
        use subtle::ConstantTimeEq;
        let map = self.lock()?;
        let link = map.get(&id).ok_or_else(rejected)?;
        if !bool::from(link.digest.ct_eq(&Sha256::digest(token.as_bytes()))) {
            return Err(rejected());
        }
        Ok(link.clone())
    }
}

#[utoipa::path(get,path="/v1/sandboxes/{id}/preview-links",operation_id="listPreviewLinks",tag="optional",
    params(("id"=Uuid,Path)),responses((status=200,description="Active preview IDs, without bearer tokens",body=[PreviewAccess]),
        (status="default",description="Unavailable",body=ApiError)))]
pub(super) async fn list(
    State(app): State<AppState>,
    Extension(owner): Extension<Principal>,
    ApiPath(sid): ApiPath<Uuid>,
) -> Result<Json<Vec<PreviewAccess>>, HttpError> {
    owner.require(KeyPermission::Execute)?;
    let map = app.previews.lock()?;
    let mut values: Vec<_> = map
        .iter()
        .filter(|(_, v)| {
            v.sandbox == sid
                && (owner.key.is_none()
                    || owner.key.as_ref().map(|k| k.id) == v.owner.key.as_ref().map(|k| k.id))
        })
        .map(|(id, v)| PreviewAccess {
            id: *id,
            port: v.port,
            expires_at: v.expires,
        })
        .collect();
    values.sort_by_key(|v| v.expires_at);
    Ok(Json(values))
}

async fn rpc(
    app: &App,
    sandbox: Uuid,
    request: PreviewRequest,
) -> Result<PreviewResponse, ApiError> {
    let answer: AgentResponse = worker_call(
        app,
        "internal/preview",
        &InternalFileCall {
            sandbox_id: sandbox,
            request: AgentRequest::Preview { request },
        },
    )
    .await?;
    match answer {
        AgentResponse::Preview(value) => Ok(value),
        _ => Err(unavailable()),
    }
}

#[utoipa::path(post,path="/v1/sandboxes/{id}/preview-links",operation_id="issuePreviewLink",tag="optional",
    params(("id"=Uuid,Path)),request_body=CreatePreviewLink,
    responses((status=201,description="Revocable root page preview",body=PreviewLink),
    (status="default",description="Unavailable",body=ApiError)))]
pub(super) async fn issue(
    State(app): State<AppState>,
    Extension(owner): Extension<Principal>,
    ApiPath(sandbox): ApiPath<Uuid>,
    ApiJson(spec): ApiJson<CreatePreviewLink>,
) -> Result<(StatusCode, Json<PreviewLink>), HttpError> {
    if !(1..=600).contains(&spec.ttl_seconds)
        || spec.port < 1024
        || matches!(spec.port, 5900 | 31808 | 31809)
    {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "expected an application port and a lifetime of 1..600 seconds",
        )
        .into());
    }
    let PreviewResponse::Ports { ports } = rpc(&app, sandbox, PreviewRequest::Ports).await? else {
        return Err(unavailable().into());
    };
    if !ports.contains(&spec.port) {
        return Err(rejected().into());
    }
    let mut expires_at = (Utc::now() + chrono::Duration::seconds(spec.ttl_seconds.into()))
        .min(app.store.sandbox(sandbox).await?.sandbox.expires_at);
    if let Some(key) = &owner.key {
        expires_at = expires_at.min(key.expires_at);
    }
    let permit = app
        .store
        .preview_slot(sandbox, (expires_at - Utc::now()).num_seconds().max(0) + 1)
        .await?;
    let mut map = app.previews.lock()?;
    if permit.is_none() && map.len() >= 256 {
        return Err(ApiError::new(ErrorCode::QuotaExceeded, "preview link limit reached").into());
    }
    let id = Uuid::new_v4();
    let secret = zeroize::Zeroizing::new(format!(
        "{}{}",
        Uuid::new_v4().simple(),
        Uuid::new_v4().simple()
    ));
    let installation_id = app.store.installation_id();
    map.insert(
        id,
        Link {
            _permit: permit,
            sandbox,
            port: spec.port,
            owner,
            expires: expires_at,
            digest: Sha256::digest(secret.as_bytes()).into(),
        },
    );
    Ok((
        StatusCode::CREATED,
        Json(PreviewLink {
            id,
            installation_id,
            expires_at,
            relative_url: format!(
                "console/preview.html#{installation_id}/{id}/{}",
                secret.as_str()
            ),
        }),
    ))
}

#[utoipa::path(delete,path="/v1/sandboxes/{id}/preview-links/{link}",operation_id="revokePreviewLink",tag="optional",
    params(("id"=Uuid,Path),("link"=Uuid,Path)),
    responses((status=204,description="Revoked or already expired"),(status="default",description="Unavailable",body=ApiError)))]
pub(super) async fn revoke(
    State(app): State<AppState>,
    Extension(principal): Extension<Principal>,
    ApiPath((sandbox, id)): ApiPath<(Uuid, Uuid)>,
) -> Result<StatusCode, HttpError> {
    let mut map = app.previews.lock()?;
    if let Some(link) = map.get(&id)
        && (link.sandbox != sandbox
            || principal.key.is_some()
                && link.owner.key.as_ref().map(|k| k.id) != principal.key.as_ref().map(|k| k.id))
    {
        return Err(rejected().into());
    }
    map.remove(&id);
    Ok(StatusCode::NO_CONTENT)
}

async fn relay(
    app: &App,
    sid: Uuid,
    stream: Uuid,
    mut pipe: tokio::io::DuplexStream,
) -> Result<(), ApiError> {
    let mut buf = [0u8; 4096];
    for n in 1..=512 {
        let count = match timeout(Duration::from_millis(8), pipe.read(&mut buf)).await {
            Ok(Ok(0)) => return Ok(()),
            Ok(Ok(n)) => n,
            Ok(Err(_)) => return Err(unavailable()),
            Err(_) => 0,
        };
        let PreviewResponse::Data {
            sequence,
            data_base64,
            eof,
        } = rpc(
            app,
            sid,
            PreviewRequest::Exchange {
                stream,
                sequence: n,
                data_base64: STANDARD.encode(&buf[..count]),
            },
        )
        .await?
        else {
            return Err(unavailable());
        };
        if sequence != n || data_base64.len() > 87384 {
            return Err(unavailable());
        }
        let data = STANDARD.decode(data_base64).map_err(|_| unavailable())?;
        pipe.write_all(&data).await.map_err(|_| unavailable())?;
        if eof {
            return Ok(());
        }
    }
    Err(unavailable())
}

async fn document(io: tokio::io::DuplexStream, port: u16) -> Result<serde_json::Value, ApiError> {
    use hyper::client::conn::http1;
    let (mut sender, connection) = http1::handshake(hyper_util::rt::TokioIo::new(io))
        .await
        .map_err(|_| unavailable())?;
    let read = async {
        let req = axum::http::Request::get("/")
            .header(header::HOST, format!("127.0.0.1:{port}"))
            .header(header::CONNECTION, "close")
            .header(header::ACCEPT_ENCODING, "identity")
            .body(Body::empty())
            .map_err(|_| unavailable())?;
        let reply = sender.send_request(req).await.map_err(|_| unavailable())?;
        if !reply.status().is_success() || reply.headers().contains_key(header::CONTENT_ENCODING) {
            return Err(unavailable());
        }
        let html = reply
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|s| {
                s.split(';')
                    .next()
                    .is_some_and(|v| v.trim().eq_ignore_ascii_case("text/html"))
            });
        let raw = axum::body::to_bytes(Body::new(reply.into_body()), 2 * 1024 * 1024)
            .await
            .map_err(|_| unavailable())?;
        let text = std::str::from_utf8(&raw).map_err(|_| unavailable())?;
        Ok(serde_json::json!({"html":html,"text":text}))
    };
    tokio::pin!(read);
    tokio::select! {r=&mut read=>r,_=connection=>read.await}
}

#[utoipa::path(post,path="/preview/{installation}",operation_id="openPreviewDocument",tag="optional",
    summary="Read the root HTTP document using an unexpired preview link only",
    security(("previewGrant"=[])),params(("installation"=Uuid,Path)),
    responses((status=200,description="Read-only UTF-8 document",body=serde_json::Value),
        (status=404,description="Link is missing, expired or revoked")))]
pub(super) async fn view(
    State(app): State<AppState>,
    ApiPath(installation): ApiPath<Uuid>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    let no = StatusCode::NOT_FOUND;
    if installation != app.store.installation_id()
        || headers.contains_key(header::AUTHORIZATION)
        || headers.contains_key(header::COOKIE)
    {
        return Err(no);
    }
    let grant = headers
        .get("x-goldenhoop-preview")
        .and_then(|h| h.to_str().ok())
        .ok_or(no)?;
    let (id, secret) = grant.split_once('/').ok_or(no)?;
    if secret.len() != 64 {
        return Err(no);
    }
    let id = Uuid::parse_str(id).map_err(|_| no)?;
    let link = app.previews.lookup(id, secret).map_err(|_| no)?;
    let _permit = app
        .previews
        .slots
        .try_acquire()
        .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
    link.owner.check(&app.store).await.map_err(|_| no)?;
    let sid = link.sandbox;
    let PreviewResponse::Opened { stream } =
        rpc(&app, sid, PreviewRequest::Open { port: link.port })
            .await
            .map_err(|_| no)?
    else {
        return Err(no);
    };
    let (a, b) = tokio::io::duplex(65536);
    let value = timeout(Duration::from_secs(12), async {
        let read = document(a, link.port);
        tokio::pin!(read);
        tokio::select! {r=&mut read=>r, r=relay(&app,sid,stream,b)=>{r?;read.await}}
    })
    .await;
    let _ = rpc(&app, sid, PreviewRequest::Close { stream }).await;
    link.owner.check(&app.store).await.map_err(|_| no)?;
    app.previews.lookup(id, secret).map_err(|_| no)?;
    app.store
        .authorize_work(sid, Capability::Commands)
        .await
        .map_err(|_| no)?;
    Ok((
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        Json(
            value
                .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
                .map_err(|_| StatusCode::BAD_GATEWAY)?,
        ),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn document_does_not_forward_credentials_and_drops_response_headers() {
        let (client, mut server) = tokio::io::duplex(4096);
        let guest = async move {
            let mut buf = [0u8; 4096];
            let n = server.read(&mut buf).await.unwrap();
            let req = std::str::from_utf8(&buf[..n]).unwrap().to_lowercase();
            assert!(
                req.starts_with("get / http/1.1")
                    && !req.contains("authorization")
                    && !req.contains("cookie")
            );
            server.write_all(b"HTTP/1.1 200 OK\r\nSet-Cookie: unsafe=1\r\nContent-Type: text/html\r\nContent-Length: 2\r\n\r\nok").await.unwrap();
        };
        let (result, ()) = tokio::join!(document(client, 8000), guest);
        assert_eq!(
            result.unwrap(),
            serde_json::json!({"html":true,"text":"ok"})
        );
    }
}

struct LiveApp {
    permit: std::sync::OnceLock<Arc<goldenhoop_store::capacity::Transient>>,
    app: std::sync::Weak<App>,
    sandbox: Uuid,
    owner: Principal,
}
#[async_trait::async_trait]
impl crate::interactive::Backend for LiveApp {
    async fn admit(&self, ttl: i64) -> Result<bool, ApiError> {
        let app = self.app.upgrade().ok_or_else(unavailable)?;
        if let Some(slot) = app.store.preview_slot(self.sandbox, ttl).await? {
            self.permit.set(slot).map_err(|_| unavailable())?;
            return Ok(true);
        }
        Ok(false)
    }
    async fn valid(&self) -> bool {
        let Some(app) = self.app.upgrade() else {
            return false;
        };
        self.owner.check(&app.store).await.is_ok()
            && app
                .store
                .authorize_work(self.sandbox, Capability::Commands)
                .await
                .is_ok()
    }
    async fn rpc(&self, req: PreviewRequest) -> Result<PreviewResponse, ApiError> {
        let app = self.app.upgrade().ok_or_else(unavailable)?;
        rpc(&app, self.sandbox, req).await
    }
}
#[utoipa::path(post,path="/v1/sandboxes/{id}/interactive-previews",operation_id="openInteractivePreview",tag="optional",
 params(("id"=Uuid,Path)),request_body=CreatePreviewLink,
 responses((status=201,description="Single-use browser entry point, returned once",body=InteractivePreview),
 (status="default",description="Unavailable",body=ApiError)))]
pub(super) async fn open_app(
    State(app): State<AppState>,
    Extension(owner): Extension<Principal>,
    ApiPath(sandbox): ApiPath<Uuid>,
    ApiJson(spec): ApiJson<CreatePreviewLink>,
) -> Result<(StatusCode, Json<InteractivePreview>), HttpError> {
    owner.require(KeyPermission::Execute)?;
    let mut end = app.store.sandbox(sandbox).await?.sandbox.expires_at;
    if let Some(key) = &owner.key {
        end = end.min(key.expires_at)
    }
    let key = owner.key.as_ref().map(|k| k.id);
    let backend = Arc::new(LiveApp {
        permit: Default::default(),
        app: Arc::downgrade(&app),
        sandbox,
        owner,
    });
    Ok((
        StatusCode::CREATED,
        Json(app.live.issue(sandbox, key, end, spec, backend).await?),
    ))
}
#[utoipa::path(get,path="/v1/sandboxes/{id}/interactive-previews",operation_id="listInteractivePreviews",tag="optional",
 params(("id"=Uuid,Path)),responses((status=200,description="Open apps, excluding browser secrets",body=[PreviewAccess]),
 (status="default",description="Unavailable",body=ApiError)))]
pub(super) async fn apps(
    State(app): State<AppState>,
    Extension(owner): Extension<Principal>,
    ApiPath(sid): ApiPath<Uuid>,
) -> Result<Json<Vec<PreviewAccess>>, HttpError> {
    owner.require(KeyPermission::Execute)?;
    Ok(Json(app.live.list(sid, owner.key.map(|k| k.id))?))
}
#[utoipa::path(delete,path="/v1/sandboxes/{id}/interactive-previews/{link}",operation_id="closeInteractivePreview",tag="optional",
 params(("id"=Uuid,Path),("link"=Uuid,Path)),responses((status=204,description="Listener and streams closed"),
 (status="default",description="Unavailable",body=ApiError)))]
pub(super) async fn close_app(
    State(app): State<AppState>,
    Extension(owner): Extension<Principal>,
    ApiPath((sid, id)): ApiPath<(Uuid, Uuid)>,
) -> Result<StatusCode, HttpError> {
    owner.require(KeyPermission::Execute)?;
    app.live.revoke(sid, owner.key.map(|k| k.id), id)?;
    Ok(StatusCode::NO_CONTENT)
}
