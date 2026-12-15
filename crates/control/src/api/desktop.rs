//! Desktop metadata and the generation-bound, authenticated noVNC attachment point.

use std::num::NonZeroU64;

use axum::Extension;

use super::*;

pub(crate) const METADATA_PATH: &str = "/v1/workspaces/{id}/desktop";
pub(crate) const ENROLL_PATH: &str = "/v1/sandboxes/{id}/desktop";
pub(crate) const SOCKET_PATH: &str = "/v1/workspaces/{id}/desktop/{generation}/socket";
pub(crate) const TICKETS_PATH: &str = "/v1/workspaces/{id}/desktop/{generation}/tickets";
pub(crate) const EXCHANGE_PATH: &str = "/v1/workspaces/{id}/desktop/{generation}/exchange";

#[utoipa::path(
    get, path = "/v1/workspaces/{id}/desktop", operation_id = "getWorkspaceDesktop",
    summary = "Read the active desktop binding",
    description = "Requires Read on the original workspace sandbox and its current sandbox. Only explicitly provisioned local-firecracker desktops have a binding. This describes the attachment protocol, not gateway availability.",
    params(("id" = Uuid, Path, description = "Stable workspace ID")),
    responses((status = 200, description = "Current binding", body = WorkspaceDesktop),
        (status = 404, description = "Workspace has no desktop binding", body = ApiError),
        (status = 409, description = "Current sandbox cannot serve the desktop", body = ApiError),
        (status = "default", description = "Request rejected or backend unavailable", body = ApiError))
)]
pub(super) async fn metadata(
    Extension(desktop): Extension<WorkspaceDesktop>,
) -> Json<WorkspaceDesktop> {
    Json(desktop)
}

#[utoipa::path(
    post, path = "/v1/sandboxes/{id}/desktop", operation_id = "enrollWorkspaceDesktop",
    summary = "Enroll an existing running desktop sandbox",
    description = "Requires installation-wide Write and Execute. Supply no query parameters or body. The worker checks the configured desktop image, current Firecracker incarnation, and live RFB service before registering the sandbox as a workspace.",
    params(("id" = Uuid, Path, description = "Original, running local-firecracker sandbox")),
    responses((status = 200, description = "Verified desktop binding", body = WorkspaceDesktop),
        (status = "default", description = "Sandbox cannot be enrolled or access denied", body = ApiError))
)]
pub(super) async fn enroll(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    request: axum::extract::Request,
) -> Result<Json<WorkspaceDesktop>, HttpError> {
    if request.uri().query().is_some()
        || axum::body::to_bytes(request.into_body(), 0).await.is_err()
    {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "desktop enrollment only accepts the sandbox ID",
        )
        .into());
    }
    app.desktop_browser.as_ref().ok_or_else(unavailable)?;
    let worker = app.store.worker_for_profile("local-firecracker").await?;
    let verified: WorkspaceDesktop = call_selected(
        &app,
        &worker,
        &format!("/internal/desktop-enroll/{id}/{}", worker.id),
        &(),
    )
    .await?;
    let recorded = app.store.desktop_binding(id).await?;
    if verified != recorded || recorded.sandbox_id != id || recorded.generation.get() != 1 {
        return Err(ApiError::new(ErrorCode::Conflict, "desktop changed during enrollment").into());
    }
    Ok(Json(recorded))
}

#[utoipa::path(
    get, path = "/v1/workspaces/{id}/desktop/{generation}/socket", operation_id = "connectWorkspaceDesktop",
    summary = "Request a connection to a specific desktop generation",
    security(("bearer"=[]), ("desktopCookie"=[])),
    description = "Requires Execute on both the original workspace sandbox and the current sandbox. Authenticate with a bearer header or a single-use, same-origin desktop cookie. Query parameters are not accepted. The worker verifies the active Firecracker desktop before upgrade. Only binary RFB traffic is accepted; revocation, suspension, or change of generation closes the connection.",
    params(("id" = Uuid, Path, description = "Stable workspace ID"),
        ("generation" = u64, Path, minimum = 1, description = "Generation returned by getWorkspaceDesktop")),
    responses((status = 101, description = "Connected to the active desktop"),
        (status = 409, description = "Stale generation or unavailable sandbox state", body = ApiError),
        (status = 422, description = "Desktop gateway is not available", body = ApiError),
        (status = "default", description = "Request rejected or backend unavailable", body = ApiError))
)]
pub(super) async fn socket(
    State(app): State<AppState>,
    Extension(principal): Extension<crate::security::Principal>,
    Extension(desktop): Extension<WorkspaceDesktop>,
    ApiPath((_, generation)): ApiPath<(Uuid, NonZeroU64)>,
    upgrade: Result<
        axum::extract::ws::WebSocketUpgrade,
        axum::extract::ws::rejection::WebSocketUpgradeRejection,
    >,
) -> Result<Response, HttpError> {
    require_generation(&desktop, generation)?;
    super::desktop_socket::connect(app, principal, desktop, upgrade).await
}

fn require_generation(binding: &WorkspaceDesktop, generation: NonZeroU64) -> Result<(), ApiError> {
    if binding.generation != generation {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "desktop generation is no longer current",
        ));
    }
    Ok(())
}

pub(super) fn unavailable() -> ApiError {
    ApiError::new(
        ErrorCode::UnsupportedCapability,
        "desktop gateway is not available",
    )
}

#[utoipa::path(
    post, path = "/v1/workspaces/{id}/desktop/{generation}/tickets", operation_id = "issueDesktopTicket",
    summary = "Issue a one-time ticket for a browser to connect to this desktop",
    description = "Requires a bearer with Execute on the workspace and its current sandbox, a matching generation, and a configured desktop origin. A ticket is short-lived and can be exchanged once. Ticket issuance does not establish a desktop connection.",
    params(("id" = Uuid, Path, description = "Stable workspace ID"),
        ("generation" = u64, Path, minimum = 1, description = "Current desktop generation")),
    responses((status = 200, description = "One-time secret", body = DesktopTicket),
        (status = "default", description = "Request rejected or gateway unavailable", body = ApiError))
)]
pub(super) async fn ticket(
    State(app): State<AppState>,
    Extension(principal): Extension<crate::security::Principal>,
    Extension(binding): Extension<WorkspaceDesktop>,
    ApiPath((_, generation)): ApiPath<(Uuid, NonZeroU64)>,
) -> Result<Json<DesktopTicket>, HttpError> {
    require_generation(&binding, generation)?;
    let auth = app.desktop_browser.as_ref().ok_or_else(unavailable)?;
    Ok(Json(DesktopTicket {
        ticket: auth.issue_ticket(binding, principal)?,
    }))
}

#[utoipa::path(
    post, path = "/v1/workspaces/{id}/desktop/{generation}/exchange", operation_id = "exchangeDesktopTicket",
    summary = "Exchange a one-time ticket for a desktop socket cookie",
    description = "For the browser viewer. The configured HTTPS Origin, original key grant, current sandbox and generation are checked. Submit only the ticket as JSON, without Authorization. The single-use cookie is scoped to the exact socket path.",
    security(()),
    params(("id" = Uuid, Path, description = "Stable workspace ID"),
        ("generation" = u64, Path, minimum = 1, description = "Current desktop generation")),
    request_body = DesktopTicket,
    responses((status = 204, description = "HttpOnly desktop socket cookie issued"),
        (status = "default", description = "Ticket rejected or gateway unavailable", body = ApiError))
)]
pub(super) async fn exchange(
    State(app): State<AppState>,
    Extension(principal): Extension<crate::security::Principal>,
    Extension(binding): Extension<WorkspaceDesktop>,
    ApiPath((_, generation)): ApiPath<(Uuid, NonZeroU64)>,
) -> Result<(StatusCode, HeaderMap), HttpError> {
    require_generation(&binding, generation)?;
    let auth = app.desktop_browser.as_ref().ok_or_else(unavailable)?;
    let mut headers = HeaderMap::new();
    headers.insert(
        header::SET_COOKIE,
        auth.mint_cookie(crate::desktop_grants::DesktopGrant { binding, principal })?,
    );
    Ok((StatusCode::NO_CONTENT, headers))
}
