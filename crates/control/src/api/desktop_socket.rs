use super::*;
use crate::desktop_relay::{
    BANNER, Endpoint, Hop, OPEN_TIMEOUT, PRIVATE_PROTOCOL, Reason, RelayEnd, bounded, bridge,
    client_limits, send_banner,
};
use crate::security::Principal;
use axum::extract::ws::{WebSocketUpgrade, rejection::WebSocketUpgradeRejection};
use futures_util::StreamExt;
use goldenhoop_store::WorkerRegistration;
use tokio::{net::TcpStream, time::timeout};
use tokio_tungstenite::{
    WebSocketStream, client_async_with_config,
    tungstenite::{Error as WsError, Message as PeerMessage, client::IntoClientRequest},
};

fn offline() -> ApiError {
    ApiError::new(
        ErrorCode::BackendUnavailable,
        "private desktop worker is unavailable",
    )
}

async fn current(
    app: &App,
    principal: &Principal,
    binding: WorkspaceDesktop,
    worker_id: Uuid,
) -> bool {
    if principal.key.is_some()
        && !app
            .store
            .handoff(binding.sandbox_id)
            .await
            .is_ok_and(|h| !h.active)
    {
        return false;
    }
    if principal.check_desktop(&app.store, binding).await.is_err() {
        return false;
    }
    let resources = principal
        .key
        .as_ref()
        .map_or(&KeyResources::All, |k| &k.resources);
    app.store
        .scoped_desktop_binding(binding.workspace_id, resources)
        .await
        .is_ok_and(|b| b == binding)
        && app
            .store
            .worker_for_sandbox(binding.sandbox_id)
            .await
            .is_ok_and(|w| w.id == worker_id)
}

async fn dial(
    worker: &WorkerRegistration,
    binding: WorkspaceDesktop,
) -> Result<WebSocketStream<TcpStream>, ApiError> {
    let ep = private_endpoint(&worker.endpoint)?;
    let port = ep.port().ok_or_else(offline)?;
    let path = format!(
        "ws://127.0.0.1:{port}/internal/desktops/{}/{}/{}/{}",
        binding.workspace_id, binding.generation, binding.sandbox_id, worker.id
    );
    let mut request = path.into_client_request().map_err(|_| offline())?;
    let mut token =
        HeaderValue::from_str(&format!("Bearer {}", worker.token)).map_err(|_| offline())?;
    token.set_sensitive(true);
    request.headers_mut().insert(header::AUTHORIZATION, token);
    request.headers_mut().insert(
        header::SEC_WEBSOCKET_PROTOCOL,
        HeaderValue::from_static(PRIVATE_PROTOCOL),
    );
    let stream = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
        .await
        .map_err(|_| offline())?;
    let (mut upstream, response) = client_async_with_config(request, stream, Some(client_limits()))
        .await
        .map_err(|err| match err {
            WsError::Http(r) if r.status() == StatusCode::UNPROCESSABLE_ENTITY => {
                super::desktop::unavailable()
            }
            WsError::Http(r) if r.status() == StatusCode::CONFLICT => {
                ApiError::new(ErrorCode::Conflict, "desktop incarnation is not available")
            }
            WsError::Http(r) if r.status() == StatusCode::TOO_MANY_REQUESTS => {
                ApiError::new(ErrorCode::QuotaExceeded, "desktop connection limit reached")
            }
            _ => offline(),
        })?;
    if response
        .headers()
        .get(header::SEC_WEBSOCKET_PROTOCOL)
        .and_then(|v| v.to_str().ok())
        != Some(PRIVATE_PROTOCOL)
        || !matches!(upstream.next().await,Some(Ok(PeerMessage::Binary(ref data))) if data.as_ref()==BANNER)
    {
        return Err(offline());
    }
    Ok(upstream)
}

pub(super) async fn connect(
    app: AppState,
    principal: Principal,
    binding: WorkspaceDesktop,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Result<Response, HttpError> {
    app.desktop_browser
        .as_ref()
        .ok_or_else(super::desktop::unavailable)?;
    let worker = app.store.worker_for_sandbox(binding.sandbox_id).await?;
    let actual = app.store.sandbox(binding.sandbox_id).await?.sandbox.profile;
    if !worker.profiles.iter().filter(|p| p.id == actual).any(|p| {
        (goldenhoop_protocol::qemu::profile(&p.id)
            && p.placement == Placement::Kubernetes
            && p.isolation == Isolation::Qemu
            && require_capability(p, Capability::NetworkIsolation).is_ok())
            || (p.id == "local-firecracker"
                && p.placement == Placement::Local
                && p.isolation == Isolation::Firecracker
                && require_capability(p, Capability::MemorySnapshot).is_ok())
            || (p.id == "kubernetes-gvisor"
                && p.placement == Placement::Kubernetes
                && p.isolation == Isolation::Gvisor
                && require_capability(p, Capability::ShellSessions).is_ok())
    }) {
        return Err(super::desktop::unavailable().into());
    }
    let upgrade = upgrade.map_err(|_| {
        ApiError::new(
            ErrorCode::InvalidRequest,
            "a binary WebSocket upgrade is required",
        )
    })?;
    let permit = app
        .desktop_sockets
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::new(ErrorCode::QuotaExceeded, "desktop connection limit reached"))?;
    let upstream = timeout(OPEN_TIMEOUT, dial(&worker, binding))
        .await
        .map_err(|_| offline())??;
    let id = worker.id;
    if !current(&app, &principal, binding, id).await {
        return Err(ApiError::new(
            ErrorCode::Forbidden,
            "desktop access changed during admission",
        )
        .into());
    }
    Ok(bounded(upgrade)
        .protocols(["binary"])
        .on_upgrade(move |mut socket| async move {
            let _permit = permit;
            if !current(&app, &principal, binding, id).await {
                RelayEnd::session(Reason::AuthorizationRejected).record(Hop::ApiWorker, binding);
                return;
            }
            if let Err(end) = send_banner(&mut socket).await {
                end.record(Hop::ApiWorker, binding);
                return;
            }
            let end = bridge(Endpoint::Socket(socket), Endpoint::Peer(upstream), || {
                current(&app, &principal, binding, id)
            })
            .await;
            end.record(Hop::ApiWorker, binding);
            if end.revoked() {
                let event = principal.event(
                    AuditAction::Execute,
                    AuditPhase::StreamRevoked,
                    Some(binding.workspace_id),
                    Some(binding.sandbox_id),
                );
                let _ = timeout(Duration::from_millis(500), app.store.append_audit(&event)).await;
            }
        }))
}
