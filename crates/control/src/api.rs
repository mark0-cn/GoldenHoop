use std::{convert::Infallible, sync::Arc, time::Duration};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware,
    response::Response,
    response::sse::{Event, KeepAlive, Sse},
    routing::{get, post, put},
};
use goldenhoop_core::{request_fingerprint, require_capability};
use goldenhoop_protocol::*;
use goldenhoop_store::{Store, fingerprint};
use serde::Deserialize;
use uuid::Uuid;

use crate::{InternalArtifactCall, InternalFileCall, InternalSandboxCall, http::*};
use base64::{Engine, engine::general_purpose::STANDARD};

mod batches;
mod console;
pub use console::routes as console_routes;
mod contexts;
mod credentials;
pub(crate) mod desktop;
pub(crate) mod desktop_lifecycle;
mod desktop_socket;
mod desktop_viewer;
mod event_stream;
mod file_stream;
pub use desktop_viewer::{desktop_asset_routes, desktop_portal_routes, routes as viewer_routes};
use event_stream::{EventsQuery, events};
mod isolated;
mod jobs;
mod network_policy;
pub(crate) mod nodes;
pub use nodes::monitored_supply;
mod observability;
mod pools;
mod previews;
mod projects;
mod quota;
mod security;
mod sessions;
mod skill;
mod snapshots;
mod template_allocations;
mod templates;
mod volumes;
mod wake;

/// Router marker for a single installation with the Kubernetes and KVM
/// workers sharing the same control database and quota.
#[derive(Clone, Copy)]
pub struct SharedControl;
/// Set only after the authenticated workbench has verified the envelope.
/// HTTP headers cannot turn a legacy submission into an extended request.
#[derive(Clone, Copy)]
pub struct WorkbenchAdmission;

struct App {
    admission: Arc<crate::admission::Admission>,
    store: Store,
    vault: Option<goldenhoop_credentials::VaultKey>,
    desktop_browser: Option<Arc<crate::desktop_grants::DesktopBrowserAuth>>,
    worker_client: reqwest::Client,
    previews: previews::Links,
    live: crate::interactive::Hub,
    session_sockets: Arc<tokio::sync::Semaphore>,
    desktop_sockets: Arc<tokio::sync::Semaphore>,
    context_streams: Arc<tokio::sync::Semaphore>,
    event_streams: event_stream::Hub,
    transfers: Arc<tokio::sync::Semaphore>,
    transfer_slots: usize,
    metrics: observability::CreateMetrics,
}
type AppState = Arc<App>;

pub fn router(store: Store, token: &str) -> Result<Router, ApiError> {
    router_with_vault(store, token, None)
}

pub fn router_with_vault(
    store: Store,
    token: &str,
    vault: Option<goldenhoop_credentials::VaultKey>,
) -> Result<Router, ApiError> {
    router_with_desktop_origin(store, token, vault, None)
}

/// Enable browser ticket exchange only when the operator supplies its exact public origin.
pub fn router_with_desktop_origin(
    store: Store,
    token: &str,
    vault: Option<goldenhoop_credentials::VaultKey>,
    origin: Option<&str>,
) -> Result<Router, ApiError> {
    router_with_desktop_mode(store, token, vault, origin, true)
}

/// Command-only installations omit all desktop routes, including SDK enrollment.
pub fn router_with_desktop_mode(
    store: Store,
    token: &str,
    vault: Option<goldenhoop_credentials::VaultKey>,
    origin: Option<&str>,
    enabled: bool,
) -> Result<Router, ApiError> {
    if !enabled && origin.is_some() {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "desktop origin requires desktop support",
        ));
    }
    let desktop_browser = origin
        .map(crate::desktop_grants::DesktopBrowserAuth::new)
        .transpose()?
        .map(Arc::new);
    let viewer_enabled = desktop_browser.is_some();
    let auth = crate::security::Authorizer {
        bootstrap: BearerAuth::new(token)?,
        store: store.clone(),
        desktop_browser: desktop_browser.clone(),
    };
    let worker_client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|_| {
            ApiError::new(
                ErrorCode::Internal,
                "could not initialize private worker transport",
            )
        })?;
    let shared = store.development_catalog().is_ok();
    let transfer_slots = if shared {
        file_stream::transfer_slots()
    } else {
        8
    };
    let desktop_slots = if shared {
        (transfer_slots * 4).min(512)
    } else {
        16
    };
    let app = Arc::new(App {
        admission: crate::admission::Admission::configured()?,
        store,
        vault,
        desktop_browser,
        worker_client,
        previews: previews::Links::default(),
        live: crate::interactive::Hub::loopback(),
        session_sockets: Arc::new(tokio::sync::Semaphore::new(64)),
        desktop_sockets: Arc::new(tokio::sync::Semaphore::new(desktop_slots)),
        context_streams: Arc::new(tokio::sync::Semaphore::new(16)),
        event_streams: event_stream::Hub::default(),
        transfers: Arc::new(tokio::sync::Semaphore::new(transfer_slots)),
        transfer_slots,
        metrics: observability::CreateMetrics::default(),
    });
    let routes = Router::new()
        .route("/healthz", get(health))
        .route("/readyz", get(observability::ready))
        .route("/metrics", get(observability::metrics))
        .route("/v1/host-resources", get(console::resources))
        .route(
            "/v1/quota",
            get(quota::read)
                .put(quota::update)
                .layer(DefaultBodyLimit::max(4096)),
        )
        .route("/v1/nodes", get(nodes::list))
        .route("/v1/api-keys", post(security::issue))
        .route(
            "/v1/api-keys/{id}",
            get(security::inspect).delete(security::revoke),
        )
        .route("/v1/audit", get(security::audit))
        .route("/v1/sandboxes/{id}/credentials", get(credentials::list))
        .route(
            "/v1/sandboxes/{id}/credential-ca",
            get(credentials::public_ca),
        )
        .route(
            "/v1/sandboxes/{id}/credentials/{binding}",
            get(credentials::inspect)
                .put(credentials::put)
                .delete(credentials::revoke)
                .layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route("/v1/profiles", get(profiles))
        .route("/v1/capabilities", get(capabilities))
        .merge(if enabled {
            private_desktop_routes()
        } else {
            Router::new()
        })
        .route(
            "/v1/templates",
            get(templates::list).post(templates::create),
        )
        .route(
            "/v1/templates/{id}",
            get(templates::inspect).delete(templates::retire),
        )
        .route(
            "/v1/templates/{id}/versions",
            get(templates::versions)
                .post(templates::publish)
                .layer(DefaultBodyLimit::max(131_072)),
        )
        .route(
            "/v1/templates/{id}/versions/{version}",
            get(templates::version).delete(templates::retire_version),
        )
        .route("/v1/projects", get(projects::list))
        .route("/v1/volumes/{id}/project", post(projects::register))
        .route("/v1/volumes/{id}/open", post(projects::open))
        .route(
            "/v1/sandboxes/{id}/handoff",
            get(jobs::handoff).post(jobs::change_handoff),
        )
        .route("/v1/sandboxes/{id}/timeline", get(jobs::timeline))
        .route("/v1/jobs", get(jobs::all))
        .route(
            "/v1/sandboxes/{id}/jobs",
            get(jobs::list).post(jobs::submit),
        )
        .route(
            "/v1/sandboxes/{id}/jobs/{job}",
            get(jobs::review).post(jobs::control),
        )
        .route("/v1/sandboxes", get(list).post(create))
        .route("/v1/sandbox-overview", get(sandbox_overview))
        .route(
            "/v1/sandbox-batches",
            get(batches::list)
                .post(batches::create)
                .layer(DefaultBodyLimit::max(128 * 1024)),
        )
        .route(
            "/v1/sandbox-batches/{id}",
            get(batches::inspect).delete(batches::terminate),
        )
        .route(
            "/v1/sandbox-pools",
            get(pools::list)
                .post(pools::create)
                .layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route(
            "/v1/sandbox-pools/{id}",
            get(pools::inspect).delete(pools::retire),
        )
        .route("/v1/sandbox-pools/{id}/claims", post(pools::claim))
        .route("/v1/volumes", get(volumes::list).post(volumes::create))
        .route(
            "/v1/volumes/{id}",
            get(volumes::inspect).delete(volumes::delete),
        )
        .route(
            "/v1/templates/{id}/allocations",
            post(template_allocations::create).layer(DefaultBodyLimit::max(8192)),
        )
        .route(
            "/v1/sandboxes/{id}/template-allocation",
            get(template_allocations::inspect),
        )
        .route("/v1/sandboxes/{id}", get(inspect).delete(terminate))
        .route(
            "/v1/sandboxes/{id}/isolated-sessions",
            get(isolated::list).post(isolated::create),
        )
        .route("/v1/sandboxes/{id}/scope", get(isolated::scope))
        .route("/v1/sandboxes/{id}/pause", post(pause))
        .route("/v1/sandboxes/{id}/resume", post(resume))
        .route("/v1/sandboxes/{id}/diagnostics", get(diagnostics))
        .route(
            "/v1/sandboxes/{id}/network-policy",
            get(network_policy::get_policy)
                .put(network_policy::set_policy)
                .layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route("/v1/sandboxes/{id}/commands", post(command))
        .route(
            "/v1/sandboxes/{id}/snapshots",
            post(snapshots::create).layer(DefaultBodyLimit::max(8192)),
        )
        .route("/v1/snapshots", get(snapshots::list))
        .route("/v1/snapshots/{id}/fork", post(snapshots::fork_memory))
        .route(
            "/v1/snapshots/{id}/restore",
            post(snapshots::restore).layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route(
            "/v1/sandboxes/{id}/restoration",
            get(snapshots::restoration),
        )
        .route(
            "/v1/snapshots/{id}",
            get(snapshots::inspect).delete(snapshots::delete),
        )
        .route("/v1/executions/{id}", get(execution))
        .route("/v1/executions/{id}/cancel", post(cancel))
        .route("/v1/executions/{id}/events", get(events))
        .route("/v1/operations/{id}", get(operation))
        .route(
            "/v1/sandboxes/{id}/files",
            put(write_file).get(read_file).delete(remove_file),
        )
        .route("/v1/sandboxes/{id}/directories", get(list_files))
        .route(
            "/v1/sandboxes/{id}/files/content",
            put(file_stream::upload).get(file_stream::download),
        )
        .route(
            "/v1/sandboxes/{id}/files/upload",
            put(file_stream::resumable::part).delete(file_stream::resumable::cancel),
        )
        .route("/v1/sandboxes/{id}/preview", post(preview))
        .route(
            "/v1/sandboxes/{id}/workspace-capacity",
            post(workspace_capacity),
        )
        .route(
            "/v1/sandboxes/{id}/interactive-previews",
            get(previews::apps).post(previews::open_app),
        )
        .route(
            "/v1/sandboxes/{id}/interactive-previews/{link}",
            axum::routing::delete(previews::close_app),
        )
        .route(
            "/v1/sandboxes/{id}/preview-links",
            get(previews::list).post(previews::issue),
        )
        .route(
            "/v1/sandboxes/{id}/preview-links/{link}",
            axum::routing::delete(previews::revoke),
        )
        .route("/v1/sandboxes/{id}/artifacts", post(create_artifact))
        .route("/v1/artifacts", get(list_artifacts))
        .route("/v1/artifacts/{id}", get(artifact).delete(delete_artifact))
        .route("/v1/artifacts/{id}/content", get(artifact_content))
        .route("/v1/sandboxes/{id}/sessions", post(sessions::create))
        .route("/v1/sessions", get(sessions::list))
        .route("/v1/sessions/{id}", get(sessions::get_session))
        .route("/v1/sessions/{id}/cancel", post(sessions::cancel_session))
        .route("/v1/sessions/{id}/events", get(sessions::session_events))
        .route("/v1/sessions/{id}/controls", post(sessions::control))
        .route(
            "/v1/sessions/{id}/controls/{sequence}",
            get(sessions::control_status),
        )
        .route("/v1/sessions/{id}/socket", get(sessions::socket))
        .route("/v1/sandboxes/{id}/code-contexts", post(contexts::create))
        .route("/v1/code-contexts", get(contexts::list))
        .route(
            "/v1/code-contexts/{id}",
            get(contexts::inspect).delete(contexts::close),
        )
        .route(
            "/v1/code-contexts/{id}/runs",
            get(contexts::runs).post(contexts::start),
        )
        .route("/v1/code-contexts/{id}/events", get(contexts::events))
        .route("/v1/code-runs/{id}", get(contexts::run))
        .route("/v1/code-runs/{id}/cancel", post(contexts::cancel))
        .fallback(not_found)
        .layer(middleware::from_fn_with_state(
            wake::Wake::new(app.clone()),
            wake::after_write,
        ))
        .layer(middleware::from_fn_with_state(
            crate::telemetry::Exporter::new("goldenhoop-api")?,
            crate::telemetry::record,
        ))
        .layer(DefaultBodyLimit::max(24 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(
            auth,
            crate::security::authenticate,
        ))
        .layer(middleware::from_fn_with_state(
            app.admission.clone(),
            crate::admission::limit,
        ))
        .layer(middleware::from_fn_with_state(
            app.store.installation_id(),
            crate::fleet::check_installation,
        ))
        // Process liveness must not depend on authorization, worker or store I/O.
        .route("/livez", get(observability::live))
        .route("/preview/{installation}", post(previews::view))
        .with_state(app)
        .merge(console::routes());
    Ok(if viewer_enabled {
        routes.merge(desktop_viewer::routes())
    } else {
        routes
    })
}

fn private_desktop_routes() -> Router<AppState> {
    Router::new()
        .route("/v1/workspaces", get(desktop_lifecycle::list))
        .route(desktop_lifecycle::STATE_PATH, get(desktop_lifecycle::state))
        .route(
            desktop_lifecycle::DISCARD_PATH,
            post(desktop_lifecycle::discard),
        )
        .route(
            desktop_lifecycle::HIBERNATE_PATH,
            post(desktop_lifecycle::hibernate),
        )
        .route(
            desktop_lifecycle::RESUME_PATH,
            post(desktop_lifecycle::resume),
        )
        .route(desktop::METADATA_PATH, get(desktop::metadata))
        .route(desktop::ENROLL_PATH, post(desktop::enroll))
        .route(desktop::SOCKET_PATH, get(desktop::socket))
        .route(desktop::TICKETS_PATH, post(desktop::ticket))
        .route(desktop::EXCHANGE_PATH, post(desktop::exchange))
}

#[derive(serde::Serialize, utoipa::ToSchema)]
struct HealthStatus {
    version: &'static str,
    installation_id: Uuid,
    worker_ready: bool,
}

/// Machine-readable contract for the core public sandbox lifecycle.
pub fn openapi() -> utoipa::openapi::OpenApi {
    use utoipa::{
        OpenApi as _,
        openapi::security::{
            ApiKey as OpenApiKey, ApiKeyValue, HttpAuthScheme, HttpBuilder, SecurityRequirement,
            SecurityScheme,
        },
    };

    #[derive(utoipa::OpenApi)]
    #[openapi(paths(
        observability::live,
        observability::ready,
        observability::metrics,
        console::resources,
        quota::read,
        quota::update,
        nodes::list,
        health,
        profiles,
        capabilities,
        desktop_lifecycle::list,
        desktop_lifecycle::state,
        desktop_lifecycle::hibernate,
        desktop_lifecycle::resume,
        desktop_lifecycle::discard,
        desktop::metadata,
        desktop::enroll,
        desktop::socket,
        desktop::ticket,
        desktop::exchange,
        create,
        list,
        sandbox_overview,
        projects::list,
        projects::register,
        projects::open,
        jobs::timeline,
        jobs::all,
        jobs::list,
        jobs::submit,
        jobs::control,
        jobs::handoff,
        jobs::change_handoff,
        jobs::review,
        inspect,
        terminate,
        operation,
        command,
        execution,
        event_stream::events,
        preview,
        workspace_capacity,
        previews::issue,
        previews::list,
        previews::revoke,
        previews::view,
        previews::open_app,
        previews::apps,
        previews::close_app,
        write_file,
        read_file,
        file_stream::upload,
        file_stream::download,
        file_stream::resumable::part,
        file_stream::resumable::cancel,
        security::issue,
        security::inspect,
        security::revoke,
        security::audit,
        credentials::list,
        credentials::public_ca,
        credentials::inspect,
        credentials::put,
        credentials::revoke,
        templates::list,
        templates::create,
        templates::inspect,
        templates::retire,
        templates::versions,
        templates::publish,
        templates::version,
        templates::retire_version,
        batches::list,
        batches::create,
        batches::inspect,
        batches::terminate,
        pools::list,
        pools::create,
        pools::inspect,
        pools::retire,
        pools::claim,
        volumes::list,
        volumes::create,
        volumes::inspect,
        volumes::delete,
        template_allocations::create,
        template_allocations::inspect,
        isolated::list,
        isolated::create,
        isolated::scope,
        pause,
        resume,
        diagnostics,
        network_policy::get_policy,
        network_policy::set_policy,
        snapshots::create,
        snapshots::list,
        snapshots::restore,
        snapshots::fork_memory,
        snapshots::restoration,
        snapshots::inspect,
        snapshots::delete,
        cancel,
        remove_file,
        list_files,
        create_artifact,
        list_artifacts,
        artifact,
        delete_artifact,
        artifact_content,
        sessions::create,
        sessions::list,
        sessions::get_session,
        sessions::cancel_session,
        sessions::session_events,
        sessions::control,
        sessions::control_status,
        sessions::socket,
        contexts::create,
        contexts::list,
        contexts::inspect,
        contexts::close,
        contexts::runs,
        contexts::start,
        contexts::events,
        contexts::run,
        contexts::cancel,
    ))]
    struct Lifecycle;

    let mut spec = goldenhoop_protocol::domain_schema();
    spec.merge(Lifecycle::openapi());
    spec.info.title = "GoldenHoop API".into();
    spec.info.description = Some(
        "Authenticated sandbox API. Optional operations depend on the configured backend and permissions."
            .into(),
    );
    let components = spec.components.as_mut().expect("domain models");
    components.add_security_scheme(
        "bearer",
        SecurityScheme::Http(HttpBuilder::new().scheme(HttpAuthScheme::Bearer).build()),
    );
    components.add_security_scheme(
        "previewGrant",
        SecurityScheme::ApiKey(OpenApiKey::Header(ApiKeyValue::new("x-goldenhoop-preview"))),
    );
    components.add_security_scheme(
        "desktopCookie",
        SecurityScheme::ApiKey(OpenApiKey::Cookie(ApiKeyValue::new(
            crate::desktop_grants::DESKTOP_COOKIE,
        ))),
    );
    spec.security = Some(vec![SecurityRequirement::new(
        "bearer",
        std::iter::empty::<String>(),
    )]);
    spec.extensions.get_or_insert_with(Default::default).insert(
        "x-goldenhoop-desktop".into(),
        serde_json::json!({
            "ttl_seconds": DESKTOP_TTL_SECONDS,
            "service_seconds": DESKTOP_SERVICE_SECONDS,
            "snapshot_reserve_seconds": DESKTOP_SNAPSHOT_RESERVE_SECONDS,
            "min_idle_seconds": DESKTOP_MIN_IDLE_SECONDS,
            "max_idle_seconds": DESKTOP_MAX_IDLE_SECONDS,
            "min_retention_seconds": DESKTOP_MIN_RETENTION_SECONDS,
        }),
    );
    spec
}

#[utoipa::path(
    get, path = "/healthz", operation_id = "getHealth",
    summary = "Read the service version and worker registration",
    responses((status = 200, description = "Service status", body = HealthStatus),
        (status = "default", description = "Request rejected or a backend is unavailable", body = ApiError))
)]
async fn health(State(app): State<AppState>) -> Json<HealthStatus> {
    Json(HealthStatus {
        version: env!("CARGO_PKG_VERSION"),
        installation_id: app.store.installation_id(),
        worker_ready: app.store.registered_workers().await.is_ok(),
    })
}
#[utoipa::path(get,path="/v1/capabilities",operation_id="discoverCapabilities",
    summary="Discover available operations, scope and registered environments for this caller",
    responses((status=200,description="Current task discovery",body=AgentCapabilities),
        (status="default",description="Read access required",body=ApiError)))]
async fn capabilities(
    State(app): State<AppState>,
    axum::Extension(principal): axum::Extension<crate::security::Principal>,
) -> Result<Json<AgentCapabilities>, HttpError> {
    let mut report = AgentCapabilities::new(
        app.store.installation_id(),
        principal.key.as_ref(),
        env!("CARGO_PKG_VERSION"),
    );
    let quota = if report.global_access {
        Some(app.store.installation_quota().await?)
    } else {
        None
    };
    if let Ok(profiles) = app.store.runtime_profiles().await {
        for p in &profiles {
            report.add(p, quota.as_ref().map(|q| &q.available), &[]);
        }
    }
    Ok(Json(report.finish(app.desktop_browser.is_some())))
}

#[utoipa::path(
    get, path = "/v1/profiles", operation_id = "listProfiles",
    summary = "List available and unavailable runtime profiles",
    responses((status = 200, description = "Runtime profiles", body = [RuntimeProfile]),
        (status = "default", description = "Request rejected or a backend is unavailable", body = ApiError))
)]
async fn profiles(State(app): State<AppState>) -> Result<Json<Vec<RuntimeProfile>>, HttpError> {
    Ok(Json(app.store.runtime_profiles().await?))
}
async fn profile(
    app: &App,
    id: &str,
    capability: Option<Capability>,
) -> Result<RuntimeProfile, ApiError> {
    let profile = app
        .store
        .runtime_profiles()
        .await?
        .into_iter()
        .find(|profile| profile.id == id)
        .ok_or_else(|| {
            ApiError::new(
                ErrorCode::UnsupportedCapability,
                "requested runtime profile is not registered",
            )
        })?;
    if let Some(capability) = capability {
        require_capability(&profile, capability)?;
    }
    Ok(profile)
}

#[utoipa::path(
    post, path = "/v1/sandboxes", operation_id = "createSandbox",
    summary = "Accept a sandbox creation request",
    request_body = CreateSandbox,
    params(("idempotency-key" = String, Header, description = "Replay key for this request")),
    responses((status = 202, description = "Accepted; wait for the operation and sandbox state", body = SandboxCreated),
        (status = "default", description = "Request rejected or a backend is unavailable", body = ApiError))
)]
async fn create(
    State(app): State<AppState>,
    axum::Extension(principal): axum::Extension<crate::security::Principal>,
    headers: HeaderMap,
    catalog: Option<axum::Extension<crate::qemu::Registry>>,
    scope: Option<axum::Extension<goldenhoop_store::capacity::Scope>>,
    ApiJson(request): ApiJson<CreateSandbox>,
) -> Result<AdmissionResponse, HttpError> {
    check_public_disk(catalog.as_deref(), &request)?;
    let started = std::time::Instant::now();
    let result = create_sandbox(
        &app,
        principal,
        headers,
        request,
        scope.as_ref().map(|s| &s.0),
    )
    .await;
    app.metrics.observe(started.elapsed());
    result
}

#[utoipa::path(get,path="/v1/sandbox-overview",operation_id="sandboxOverview",tag="optional",
    summary="List recent visible active sandboxes and counts for the dashboard",
    responses((status=200,description="Bounded rows and totals across the active set",body=SandboxOverview),
              (status="default",description="Read unavailable",body=ApiError)))]
async fn sandbox_overview(
    State(app): State<AppState>,
    axum::Extension(p): axum::Extension<crate::security::Principal>,
) -> Result<Json<SandboxOverview>, HttpError> {
    let mut result = app.store.sandbox_overview().await?;
    if p.key.is_some() {
        result
            .items
            .retain(|row| !row.sandbox.metadata.contains_key(qemu::ADMIN_TRIAL));
    }
    Ok(Json(result))
}

// Check typed input after authentication. Raw requests, batches and warm
// pools cannot opt into the private workbench review path using metadata.
fn check_public_disk(
    registry: Option<&crate::qemu::Registry>,
    request: &CreateSandbox,
) -> Result<(), ApiError> {
    let Some(registry) = registry else {
        return Ok(());
    };
    if request.metadata.contains_key(qemu::WEB_WORKSPACE)
        || request.metadata.contains_key(qemu::WINDOWS_LAYER)
        || request.metadata.contains_key(qemu::ADMIN_TRIAL)
        || request.metadata.contains_key(qemu::DISK)
        || (qemu::profile(&request.profile)
            && !request
                .image
                .split_once('@')
                .is_some_and(|(env, _)| registry.published(env).is_ok()))
    {
        return Err(ApiError::new(
            ErrorCode::Forbidden,
            "Use a published QEMU template",
        ));
    }
    Ok(())
}

type AdmissionResponse = (
    StatusCode,
    [(&'static str, &'static str); 1],
    Json<SandboxCreated>,
);

fn admitted(created: SandboxCreated, fresh: bool) -> AdmissionResponse {
    (
        StatusCode::ACCEPTED,
        [(
            "x-goldenhoop-admission",
            if fresh { "new" } else { "replay" },
        )],
        Json(created),
    )
}

async fn create_sandbox(
    app: &App,
    principal: crate::security::Principal,
    headers: HeaderMap,
    request: CreateSandbox,
    scope: Option<&goldenhoop_store::capacity::Scope>,
) -> Result<AdmissionResponse, HttpError> {
    if request.network != NetworkPolicy::default() {
        principal.require(KeyPermission::Network)?;
    }
    let key = idempotency_key(&headers)?;
    if let Some(id) = app
        .store
        .idempotent_resource("sandboxes:create", key, &request_fingerprint(&request)?)
        .await?
    {
        return Ok(admitted(app.store.created(id).await?, false));
    }
    validate_desktop_policy(&request)?;
    let profile = profile(app, &request.profile, None).await?;
    let (created, fresh) = app
        .store
        .admit_scoped(&profile, &request, key, scope)
        .await?;
    Ok(admitted(created, fresh))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PageQuery {
    after: Option<Uuid>,
    limit: Option<u32>,
}
#[utoipa::path(
    get, path = "/v1/sandboxes", operation_id = "listSandboxes",
    summary = "List visible sandboxes",
    params(("after" = Option<Uuid>, Query, description = "Cursor from the prior page"), ("limit" = Option<u32>, Query, description = "Page size")),
    responses((status = 200, description = "A page of sandboxes", body = SandboxPage),
        (status = "default", description = "Request rejected or a backend is unavailable", body = ApiError))
)]
async fn list(
    State(app): State<AppState>,
    axum::Extension(principal): axum::Extension<crate::security::Principal>,
    ApiQuery(query): ApiQuery<PageQuery>,
) -> Result<Json<SandboxPage>, HttpError> {
    let mut page = app
        .store
        .list_sandboxes(query.after, query.limit.unwrap_or(100))
        .await?;
    if principal.key.is_some() {
        page.items
            .retain(|s| !s.metadata.contains_key(qemu::ADMIN_TRIAL));
    }
    for value in &mut page.items {
        app.store.redact_template_sandbox(value).await?;
    }
    Ok(Json(page))
}
#[utoipa::path(
    get, path = "/v1/sandboxes/{id}", operation_id = "getSandbox",
    summary = "Read sandbox state and cleanup",
    params(("id" = Uuid, Path, description = "Sandbox ID")),
    responses((status = 200, description = "Current sandbox state", body = Sandbox),
        (status = "default", description = "Request rejected or a backend is unavailable", body = ApiError))
)]
async fn inspect(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<Sandbox>, HttpError> {
    let mut value = app.store.sandbox(id).await?.sandbox;
    app.store.redact_template_sandbox(&mut value).await?;
    Ok(Json(value))
}
#[utoipa::path(
    delete, path = "/v1/sandboxes/{id}", operation_id = "deleteSandbox",
    summary = "Request sandbox termination",
    params(("id" = Uuid, Path, description = "Sandbox ID"), ("idempotency-key" = String, Header, description = "Replay key for this request")),
    responses((status = 202, description = "Accepted; cleanup must be confirmed on the sandbox", body = Operation),
        (status = "default", description = "Request rejected or a backend is unavailable", body = ApiError))
)]
async fn terminate(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<Operation>), HttpError> {
    Ok((
        StatusCode::ACCEPTED,
        Json(
            app.store
                .set_desired(id, DesiredState::Terminated, idempotency_key(&headers)?)
                .await?,
        ),
    ))
}
async fn change_state(
    app: &App,
    id: Uuid,
    desired: DesiredState,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<Operation>), HttpError> {
    let key = idempotency_key(&headers)?;
    let kind = if desired == DesiredState::Paused {
        "pause"
    } else {
        "resume"
    };
    if let Some(operation) = app
        .store
        .idempotent_resource(
            &format!("sandboxes:{id}:{kind}"),
            key,
            &fingerprint(&desired)?,
        )
        .await?
    {
        return Ok((
            StatusCode::ACCEPTED,
            Json(app.store.operation(operation).await?),
        ));
    }
    let stored = app.store.sandbox(id).await?;
    profile(app, &stored.sandbox.profile, Some(Capability::Pause)).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(app.store.set_desired(id, desired, key).await?),
    ))
}
#[utoipa::path(
    post, path = "/v1/sandboxes/{id}/pause", operation_id = "pause", tag = "optional",
    params(("id" = Uuid, Path), ("idempotency-key" = String, Header)),
    responses((status = 202, description = "Accepted for processing", body = Operation),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
async fn pause(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<Operation>), HttpError> {
    change_state(&app, id, DesiredState::Paused, headers).await
}
#[utoipa::path(
    post, path = "/v1/sandboxes/{id}/resume", operation_id = "resume", tag = "optional",
    params(("id" = Uuid, Path), ("idempotency-key" = String, Header)),
    responses((status = 202, description = "Accepted for processing", body = Operation),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
async fn resume(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<Operation>), HttpError> {
    change_state(&app, id, DesiredState::Running, headers).await
}
#[utoipa::path(
    get, path = "/v1/operations/{id}", operation_id = "getOperation",
    summary = "Read an accepted sandbox operation",
    params(("id" = Uuid, Path, description = "Operation ID")),
    responses((status = 200, description = "Operation state", body = Operation),
        (status = "default", description = "Request rejected or a backend is unavailable", body = ApiError))
)]
async fn operation(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<Operation>, HttpError> {
    Ok(Json(app.store.public_operation(id).await?))
}

#[utoipa::path(
    post, path = "/v1/sandboxes/{id}/commands", operation_id = "createExecution",
    summary = "Accept a command for execution",
    request_body = CommandSpec,
    params(("id" = Uuid, Path, description = "Sandbox ID"), ("idempotency-key" = String, Header, description = "Replay key for this request")),
    responses((status = 202, description = "Accepted; inspect the execution for its final result", body = Execution),
        (status = "default", description = "Request rejected or a backend is unavailable", body = ApiError))
)]
async fn command(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    headers: HeaderMap,
    ApiJson(spec): ApiJson<CommandSpec>,
) -> Result<(StatusCode, Json<Execution>), HttpError> {
    let key = idempotency_key(&headers)?;
    if let Some(execution) = app
        .store
        .idempotent_resource(&format!("commands:{id}"), key, &fingerprint(&spec)?)
        .await?
    {
        return Ok((
            StatusCode::ACCEPTED,
            Json(app.store.public_execution(execution).await?),
        ));
    }
    let sandbox = app.store.sandbox(id).await?.sandbox;
    profile(&app, &sandbox.profile, Some(Capability::Commands)).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(app.store.create_execution(id, &spec, key).await?),
    ))
}
#[utoipa::path(
    get, path = "/v1/executions/{id}", operation_id = "getExecution",
    summary = "Read command execution and its final state",
    params(("id" = Uuid, Path, description = "Execution ID")),
    responses((status = 200, description = "Execution state", body = Execution),
        (status = "default", description = "Request rejected or a backend is unavailable", body = ApiError))
)]
async fn execution(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<Execution>, HttpError> {
    Ok(Json(app.store.public_execution(id).await?))
}
#[utoipa::path(
    post, path = "/v1/executions/{id}/cancel", operation_id = "cancel", tag = "optional",
    params(("id" = Uuid, Path)),
    responses((status = 202, description = "Accepted for processing", body = Execution),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
async fn cancel(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<(StatusCode, Json<Execution>), HttpError> {
    let mut value = app.store.cancel_execution(id).await?;
    app.store.redact_template_execution(&mut value).await?;
    Ok((StatusCode::ACCEPTED, Json(value)))
}
#[utoipa::path(post, path="/v1/sandboxes/{id}/preview",operation_id="previewService",
    summary="Discover and access a sandbox-local TCP service with execution authority",
    params(("id"=Uuid,Path,description="Sandbox ID")),request_body=PreviewRequest,
    responses((status=200,description="Loopback service response",body=PreviewResponse),
        (status="default",description="Rejected or unavailable",body=ApiError)))]
async fn preview(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    ApiJson(request): ApiJson<PreviewRequest>,
) -> Result<Json<PreviewResponse>, HttpError> {
    let result: AgentResponse = worker_call(
        &app,
        "internal/preview",
        &InternalFileCall {
            sandbox_id: id,
            request: AgentRequest::Preview { request },
        },
    )
    .await?;
    match result {
        AgentResponse::Preview(value) => Ok(Json(value)),
        _ => Err(ApiError::new(ErrorCode::Internal, "unexpected preview response").into()),
    }
}

async fn file_call(
    app: &App,
    sandbox_id: Uuid,
    request: AgentRequest,
) -> Result<AgentResponse, ApiError> {
    worker_call(
        app,
        "internal/files",
        &InternalFileCall {
            sandbox_id,
            request,
        },
    )
    .await
}

#[utoipa::path(
    get, path = "/v1/sandboxes/{id}/diagnostics", operation_id = "diagnostics", tag = "optional",
    params(("id" = Uuid, Path)),
    responses((status = 200, description = "Current result", body = SandboxDiagnostics),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
async fn diagnostics(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<SandboxDiagnostics>, HttpError> {
    app.store.sandbox(id).await?;
    let sample: SandboxDiagnostics = worker_call(
        &app,
        "internal/diagnostics",
        &InternalSandboxCall { sandbox_id: id },
    )
    .await?;
    if sample.sandbox.id != id
        || sample
            .runtime
            .as_ref()
            .is_some_and(|runtime| runtime.sandbox_id != id)
    {
        return Err(ApiError::new(
            ErrorCode::BackendUnavailable,
            "runtime diagnostics identity mismatch",
        )
        .into());
    }
    Ok(Json(sample))
}

fn private_endpoint(url: &str) -> Result<reqwest::Url, ApiError> {
    let endpoint = reqwest::Url::parse(url).map_err(|_| {
        ApiError::new(
            ErrorCode::BackendUnavailable,
            "invalid private worker endpoint",
        )
    })?;
    if endpoint.scheme() != "http"
        || endpoint.host_str() != Some("127.0.0.1")
        || endpoint.port().is_none()
        || endpoint.path() != "/"
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.query().is_some()
        || endpoint.fragment().is_some()
    {
        return Err(ApiError::new(
            ErrorCode::BackendUnavailable,
            "private worker endpoint must be an explicit loopback address",
        ));
    }
    Ok(endpoint)
}

mod targets;
use targets::WorkerTarget;

async fn worker_call<T: serde::de::DeserializeOwned>(
    app: &App,
    route: &str,
    request: &(impl WorkerTarget + serde::Serialize + Sync),
) -> Result<T, ApiError> {
    let worker = request.resolve(&app.store).await?;
    call_selected(app, &worker, route, request).await
}

async fn call_selected<T: serde::de::DeserializeOwned>(
    app: &App,
    worker: &goldenhoop_store::WorkerRegistration,
    route: &str,
    request: &(impl serde::Serialize + Sync),
) -> Result<T, ApiError> {
    let request = worker_request(app, worker, reqwest::Method::POST, route)?.json(request);
    worker_response(request).await?.json().await.map_err(|_| {
        ApiError::new(
            ErrorCode::BackendUnavailable,
            "invalid private worker reply",
        )
    })
}

fn worker_request(
    app: &App,
    worker: &goldenhoop_store::WorkerRegistration,
    method: reqwest::Method,
    route: &str,
) -> Result<reqwest::RequestBuilder, ApiError> {
    let endpoint = private_endpoint(&worker.endpoint)?;
    Ok(app
        .worker_client
        .request(
            method,
            endpoint
                .join(route)
                .map_err(|_| ApiError::new(ErrorCode::Internal, "invalid internal route"))?,
        )
        .bearer_auth(&worker.token)
        .headers(crate::telemetry::child_headers()))
}

async fn worker_response(request: reqwest::RequestBuilder) -> Result<reqwest::Response, ApiError> {
    let response = request.send().await.map_err(|_| {
        ApiError::new(
            ErrorCode::BackendUnavailable,
            "private worker transport failed",
        )
    })?;
    if !response.status().is_success() {
        let error = response.json::<ApiError>().await.map_err(|_| {
            ApiError::new(
                ErrorCode::BackendUnavailable,
                "invalid private worker error",
            )
        })?;
        return Err(if error.code == ErrorCode::Unauthorized {
            ApiError::new(
                ErrorCode::BackendUnavailable,
                "private worker authentication failed",
            )
        } else {
            error
        });
    }
    Ok(response)
}

#[utoipa::path(
    post, path = "/v1/sandboxes/{id}/artifacts", operation_id = "createArtifact", tag = "optional",
    request_body = CreateArtifact,
    params(("id" = Uuid, Path), ("idempotency-key" = String, Header)),
    responses((status = 202, description = "Accepted for processing", body = ArtifactCreated),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
async fn create_artifact(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    headers: HeaderMap,
    ApiJson(request): ApiJson<CreateArtifact>,
) -> Result<(StatusCode, Json<ArtifactCreated>), HttpError> {
    let key = idempotency_key(&headers)?;
    goldenhoop_core::validate_artifact(&request)?;
    if let Some(existing) = app
        .store
        .idempotent_resource(
            &format!("sandboxes:{id}:artifacts:create"),
            key,
            &fingerprint(&request)?,
        )
        .await?
    {
        return Ok((
            StatusCode::ACCEPTED,
            Json(app.store.artifact_created(existing).await?),
        ));
    }
    let sandbox = app.store.sandbox(id).await?.sandbox;
    profile(&app, &sandbox.profile, Some(Capability::Artifacts)).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(app.store.create_artifact(id, &request, key).await?),
    ))
}
#[utoipa::path(
    get, path = "/v1/artifacts/{id}", operation_id = "artifact", tag = "optional",
    params(("id" = Uuid, Path)),
    responses((status = 200, description = "Current result", body = Artifact),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
async fn artifact(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<Artifact>, HttpError> {
    Ok(Json(app.store.artifact(id).await?.artifact))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArtifactQuery {
    sandbox_id: Option<Uuid>,
    after: Option<Uuid>,
    limit: Option<u32>,
}
#[utoipa::path(
    get, path = "/v1/artifacts", operation_id = "listArtifacts", tag = "optional",
    params(("sandbox_id" = Option<Uuid>, Query), ("after" = Option<Uuid>, Query), ("limit" = Option<u32>, Query)),
    responses((status = 200, description = "Current result", body = ArtifactPage),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
async fn list_artifacts(
    State(app): State<AppState>,
    ApiQuery(query): ApiQuery<ArtifactQuery>,
) -> Result<Json<ArtifactPage>, HttpError> {
    Ok(Json(
        app.store
            .list_artifacts(query.sandbox_id, query.after, query.limit.unwrap_or(100))
            .await?,
    ))
}
#[utoipa::path(
    delete, path = "/v1/artifacts/{id}", operation_id = "deleteArtifact", tag = "optional",
    params(("id" = Uuid, Path), ("idempotency-key" = String, Header)),
    responses((status = 202, description = "Accepted for processing", body = Operation),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
async fn delete_artifact(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<Operation>), HttpError> {
    Ok((
        StatusCode::ACCEPTED,
        Json(
            app.store
                .delete_artifact(id, idempotency_key(&headers)?)
                .await?,
        ),
    ))
}
#[utoipa::path(
    get, path = "/v1/artifacts/{id}/content", operation_id = "artifactContent", tag = "optional",
    params(("id" = Uuid, Path)),
    responses((status = 200, description = "Current result", body = Vec<u8>, content_type = "application/octet-stream"),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
async fn artifact_content(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Response, HttpError> {
    let artifact = app.store.artifact(id).await?.artifact;
    if artifact.state != ArtifactState::Available
        || artifact.desired_state != ArtifactDesiredState::Available
    {
        return Err(
            ApiError::new(ErrorCode::InvalidState, "artifact content is not available").into(),
        );
    }
    let content: FileData = worker_call(
        &app,
        "internal/artifact-content",
        &InternalArtifactCall { artifact_id: id },
    )
    .await?;
    let bytes = STANDARD.decode(content.data_base64).map_err(|_| {
        ApiError::new(
            ErrorCode::BackendUnavailable,
            "invalid artifact content encoding",
        )
    })?;
    if bytes.len() > goldenhoop_artifacts::MAX_BLOB_BYTES
        || artifact.size_bytes != Some(bytes.len() as u64)
        || artifact.sha256.as_deref() != Some(&fingerprint_bytes(&bytes))
    {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "artifact content integrity check failed",
        )
        .into());
    }
    let mut response = Response::new(axum::body::Body::from(bytes));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    let name = artifact
        .name
        .as_bytes()
        .iter()
        .map(|byte| format!("%{byte:02X}"))
        .collect::<String>();
    response.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&format!("attachment; filename*=UTF-8''{name}"))
            .map_err(|_| ApiError::new(ErrorCode::Internal, "invalid artifact display name"))?,
    );
    Ok(response)
}
fn fingerprint_bytes(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}
#[utoipa::path(
    put, path = "/v1/sandboxes/{id}/files", operation_id = "writeFile",
    summary = "Write a workspace file from base64 data",
    request_body = WriteFile,
    params(("id" = Uuid, Path, description = "Sandbox ID")),
    responses((status = 204, description = "File written"),
        (status = "default", description = "Request rejected or a backend is unavailable", body = ApiError))
)]
async fn write_file(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    ApiJson(file): ApiJson<WriteFile>,
) -> Result<StatusCode, HttpError> {
    match file_call(
        &app,
        id,
        AgentRequest::WriteFile {
            path: file.path.clone(),
            data_base64: file.data_base64,
        },
    )
    .await?
    {
        AgentResponse::Ok => {
            jobs::ack(&app.store, id, ActivityKind::FileWritten, Some(file.path)).await;
            Ok(StatusCode::NO_CONTENT)
        }
        _ => Err(ApiError::new(ErrorCode::Internal, "unexpected file response").into()),
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileQuery {
    path: String,
    max_bytes: Option<u64>,
}
#[utoipa::path(
    get, path = "/v1/sandboxes/{id}/files", operation_id = "readFile",
    summary = "Read a workspace file as base64 data",
    params(("id" = Uuid, Path, description = "Sandbox ID"), ("path" = String, Query, description = "Relative workspace path"), ("max_bytes" = Option<u64>, Query, description = "Maximum number of bytes to read")),
    responses((status = 200, description = "File data", body = FileData),
        (status = "default", description = "Request rejected or a backend is unavailable", body = ApiError))
)]
async fn read_file(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    ApiQuery(query): ApiQuery<FileQuery>,
) -> Result<Json<FileData>, HttpError> {
    match file_call(
        &app,
        id,
        AgentRequest::ReadFile {
            path: query.path,
            max_bytes: query.max_bytes.unwrap_or(16 * 1024 * 1024),
        },
    )
    .await?
    {
        AgentResponse::File { data_base64 } => Ok(Json(FileData { data_base64 })),
        _ => Err(ApiError::new(ErrorCode::Internal, "unexpected file response").into()),
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PathQuery {
    path: String,
}
#[utoipa::path(
    delete, path = "/v1/sandboxes/{id}/files", operation_id = "removeFile", tag = "optional",
    params(("id" = Uuid, Path), ("path" = String, Query)),
    responses((status = 204, description = "Removed"),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
async fn remove_file(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    ApiQuery(query): ApiQuery<PathQuery>,
) -> Result<StatusCode, HttpError> {
    match file_call(
        &app,
        id,
        AgentRequest::RemoveFile {
            path: query.path.clone(),
        },
    )
    .await?
    {
        AgentResponse::Ok => {
            jobs::ack(&app.store, id, ActivityKind::FileDeleted, Some(query.path)).await;
            Ok(StatusCode::NO_CONTENT)
        }
        _ => Err(ApiError::new(ErrorCode::Internal, "unexpected file response").into()),
    }
}
#[utoipa::path(
    get, path = "/v1/sandboxes/{id}/directories", operation_id = "listFiles", tag = "optional",
    params(("id" = Uuid, Path), ("path" = String, Query)),
    responses((status = 200, description = "Current result", body = [FileInfo]),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
async fn list_files(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    ApiQuery(query): ApiQuery<PathQuery>,
) -> Result<Json<Vec<FileInfo>>, HttpError> {
    match file_call(&app, id, AgentRequest::ListFiles { path: query.path }).await? {
        AgentResponse::Files(files) => Ok(Json(files)),
        _ => Err(ApiError::new(ErrorCode::Internal, "unexpected file response").into()),
    }
}

#[utoipa::path(post,path="/v1/sandboxes/{id}/workspace-capacity",operation_id="workspaceCapacity",tag="optional",
 summary="Observe or increase a live Kubernetes developer workspace within its current memory budget",
 params(("id"=Uuid,Path)),request_body=WorkspaceResize,
 responses((status=200,description="Observed and requested sizes in MiB. Poll with an empty object until equal.",body=WorkspaceCapacity),
 (status="default",description="Unsupported, not running or concurrent change",body=ApiError)))]
async fn workspace_capacity(
    State(app): State<AppState>,
    ApiPath(sandbox_id): ApiPath<Uuid>,
    ApiJson(request): ApiJson<WorkspaceResize>,
) -> Result<Json<WorkspaceCapacity>, HttpError> {
    let ceiling = app
        .store
        .workspace_limit(sandbox_id, request.workspace_mib)
        .await?;
    let mut value: WorkspaceCapacity = worker_call(
        &app,
        "internal/workspace-capacity",
        &crate::InternalWorkspaceCall {
            sandbox_id,
            request,
        },
    )
    .await?;
    if value.sandbox_id != sandbox_id
        || value.workspace_mib == 0
        || value.workspace_mib > value.requested_mib
        || value.requested_mib > value.maximum_mib
    {
        return Err(ApiError::new(
            ErrorCode::BackendUnavailable,
            "workspace measurement is inconsistent",
        )
        .into());
    }
    if let Some(max) = ceiling {
        value.maximum_mib = value.maximum_mib.min(max.max(value.requested_mib));
    }
    Ok(Json(value))
}
