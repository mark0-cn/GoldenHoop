//! Private worker attachment to the existing, verified desktop runtime handle.
use super::*;
mod container;
use crate::desktop_relay::{
    BANNER, Endpoint, Hop, OPEN_TIMEOUT, PRIVATE_PROTOCOL, Reason, RelayEnd, bounded, bridge,
    send_banner,
};
use axum::{
    extract::ws::WebSocketUpgrade,
    http::{HeaderMap, Uri, header},
};
use std::num::NonZeroU64;
use tokio::io::AsyncReadExt;

pub(super) const PATH: &str = "/internal/desktops/{workspace}/{generation}/{sandbox}/{worker}";

/// Per-worker rather than process-global: a worker cannot open or drain another owner's sessions.
#[derive(Clone, Default)]
pub(super) struct DesktopStreams(
    Arc<std::sync::Mutex<HashMap<Uuid, Vec<watch::Sender<bool>>>>>,
    Arc<std::sync::Mutex<HashMap<Uuid, Instant>>>,
);

struct Lease {
    active: DesktopStreams,
    id: Uuid,
    cancel: watch::Receiver<bool>,
    signal: watch::Sender<bool>,
}
impl Drop for Lease {
    fn drop(&mut self) {
        let mut streams = self.active.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(group) = streams.get_mut(&self.id) {
            group.retain(|item| !item.same_channel(&self.signal));
            if !group.is_empty() {
                return;
            }
        }
        let now = Instant::now();
        let mut closed = self.active.1.lock().unwrap_or_else(|e| e.into_inner());
        closed.retain(|_, at| now.duration_since(*at) < Duration::from_secs(86400));
        closed.insert(self.id, now);
        streams.remove(&self.id);
    }
}
impl DesktopStreams {
    pub(super) fn idle(&self, id: Uuid, window: Duration) -> bool {
        let active = self.0.lock().unwrap_or_else(|e| e.into_inner());
        !active.contains_key(&id)
            && self
                .1
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&id)
                .is_none_or(|closed| closed.elapsed() >= window)
    }

    #[cfg(test)]
    fn reserve(&self, id: Uuid) -> Result<Lease, ApiError> {
        self.reserve_local(id, false)
    }
    fn reserve_local(&self, id: Uuid, shared: bool) -> Result<Lease, ApiError> {
        let mut active = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(group) = active.get(&id) {
            if group.iter().any(|signal| *signal.borrow()) {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "desktop streams are draining",
                ));
            }
            if !shared && group.len() >= 4 {
                return Err(ApiError::new(
                    ErrorCode::QuotaExceeded,
                    "desktop viewer limit reached",
                ));
            }
        }
        if !shared && active.values().map(Vec::len).sum::<usize>() >= 16 {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "worker desktop connection limit reached",
            ));
        }
        let (tx, rx) = watch::channel(false);
        active.entry(id).or_default().push(tx.clone());
        Ok(Lease {
            active: self.clone(),
            id,
            cancel: rx,
            signal: tx,
        })
    }
    pub(super) async fn drain(&self, id: Uuid) -> Result<(), ApiError> {
        let current = self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&id)
            .cloned();
        if let Some(group) = current {
            for signal in &group {
                signal.send_replace(true);
            }
            tokio::time::timeout(OPEN_TIMEOUT, async {
                for signal in group {
                    signal.closed().await;
                }
            })
            .await
            .map_err(|_| {
                ApiError::new(
                    ErrorCode::BackendUnavailable,
                    "desktop relay has not closed",
                )
            })?;
        }
        Ok(())
    }
}
async fn owned(worker: &Worker) -> bool {
    worker.store.check_worker_ownership().await.is_ok()
        && worker
            .store
            .worker()
            .await
            .is_ok_and(|w| w.id == worker.registration.id)
}
pub(super) async fn current(
    worker: &Worker,
    original: WorkspaceDesktop,
    handle: &RuntimeHandle,
) -> bool {
    owned(worker).await
        && worker
            .store
            .desktop_binding(original.workspace_id)
            .await
            .is_ok_and(|b| b == original)
        && worker
            .store
            .sandbox(original.sandbox_id)
            .await
            .is_ok_and(|s| s.handle.as_ref() == Some(handle))
}

async fn verified_guest(
    worker: &Arc<Worker>,
    handle: &RuntimeHandle,
) -> Result<Box<dyn crate::desktop_relay::DesktopIo>, ApiError> {
    tokio::time::timeout(OPEN_TIMEOUT, async {
        let mut guest: Box<dyn crate::desktop_relay::DesktopIo> = match handle.profile.as_str() {
            "kubernetes-gvisor" => {
                Box::new(container::connect(worker.clone(), handle.clone()).await?)
            }
            "local-firecracker"
            | goldenhoop_protocol::qemu::MANAGED
            | goldenhoop_protocol::qemu::CONSOLE => {
                worker
                    .drivers
                    .get(&handle.profile)
                    .and_then(|d| d.desktop_backend())
                    .ok_or_else(|| {
                        ApiError::new(
                            ErrorCode::UnsupportedCapability,
                            "worker has no verified desktop backend",
                        )
                    })?
                    .connect_desktop(handle)
                    .await?
            }
            _ => {
                return Err(ApiError::new(
                    ErrorCode::UnsupportedCapability,
                    "unsupported desktop runtime",
                ));
            }
        };
        let mut banner = [0; BANNER.len()];
        if guest.read_exact(&mut banner).await.is_err() || &banner != BANNER {
            return Err(ApiError::new(
                ErrorCode::BackendUnavailable,
                "guest did not supply the expected desktop protocol",
            ));
        }
        Ok(guest)
    })
    .await
    .map_err(|_| {
        ApiError::new(
            ErrorCode::BackendUnavailable,
            "desktop connection timed out",
        )
    })?
}

pub(super) async fn enroll(
    State(worker): State<Arc<Worker>>,
    ApiPath((id, owner)): ApiPath<(Uuid, Uuid)>,
    uri: Uri,
    ApiJson(()): ApiJson<()>,
) -> Result<Json<WorkspaceDesktop>, HttpError> {
    if uri.query().is_some() {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "invalid private enrollment request",
        )
        .into());
    }
    if worker.registration.id != owner || !owned(&worker).await {
        return Err(
            ApiError::new(ErrorCode::Conflict, "private worker incarnation changed").into(),
        );
    }
    let _guard = tokio::time::timeout(OPEN_TIMEOUT, worker.lock(id).await.lock_owned())
        .await
        .map_err(|_| ApiError::new(ErrorCode::BackendUnavailable, "desktop admission is busy"))?;
    let stored = worker.store.sandbox(id).await?;
    let handle = stored
        .handle
        .as_ref()
        .filter(|h| h.sandbox_id == id)
        .ok_or_else(|| {
            ApiError::new(
                ErrorCode::InvalidState,
                "desktop has no running runtime handle",
            )
        })?;
    worker
        .store
        .authorize_work(
            id,
            if goldenhoop_protocol::qemu::profile(&handle.profile) {
                Capability::NetworkIsolation
            } else if handle.profile == "kubernetes-gvisor" {
                Capability::ShellSessions
            } else {
                Capability::MemorySnapshot
            },
        )
        .await?;
    let _lease = worker.desktop_streams.reserve_local(id, true)?;
    let guest = verified_guest(&worker, handle).await?;
    if !owned(&worker).await {
        return Err(
            ApiError::new(ErrorCode::Conflict, "private worker incarnation changed").into(),
        );
    }
    let result = worker
        .store
        .register_verified_desktop_binding(id, handle)
        .await?;
    drop(guest);
    Ok(Json(result))
}

pub(super) async fn connect(
    State(worker): State<Arc<Worker>>,
    ApiPath((id, generation, sandbox, owner)): ApiPath<(Uuid, NonZeroU64, Uuid, Uuid)>,
    uri: Uri,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, HttpError> {
    let mut protocol = headers.get_all(header::SEC_WEBSOCKET_PROTOCOL).iter();
    if uri.query().is_some()
        || protocol.next().map(|v| v.as_bytes()) != Some(PRIVATE_PROTOCOL.as_bytes())
        || protocol.next().is_some()
    {
        return Err(
            ApiError::new(ErrorCode::InvalidRequest, "invalid private desktop request").into(),
        );
    }
    if worker.registration.id != owner {
        return Err(
            ApiError::new(ErrorCode::Conflict, "private worker incarnation changed").into(),
        );
    }
    let _guard = tokio::time::timeout(OPEN_TIMEOUT, worker.lock(sandbox).await.lock_owned())
        .await
        .map_err(|_| ApiError::new(ErrorCode::BackendUnavailable, "desktop admission is busy"))?;
    let expected = WorkspaceDesktop {
        workspace_id: id,
        sandbox_id: sandbox,
        generation,
        transport: DesktopTransport::Novnc,
    };
    if !owned(&worker).await || worker.store.desktop_binding(id).await? != expected {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "desktop binding or worker is no longer current",
        )
        .into());
    }
    let stored = worker.store.sandbox(sandbox).await?;
    let handle = stored
        .handle
        .filter(|h| {
            h.sandbox_id == sandbox
                && h.profile == stored.sandbox.profile
                && worker.store.worker_role().accepts(&h.profile)
        })
        .ok_or_else(|| {
            ApiError::new(
                ErrorCode::InvalidState,
                "desktop has no matching runtime handle",
            )
        })?;
    let shared = worker.store.budget().await?.document.revision > 0;
    let mut lease = worker.desktop_streams.reserve_local(sandbox, shared)?;
    let guest = verified_guest(&worker, &handle).await?;
    if !current(&worker, expected, &handle).await {
        return Err(ApiError::new(ErrorCode::Conflict, "desktop changed during admission").into());
    }
    let reservation = worker.store.reserve_viewer(sandbox).await?;
    Ok(bounded(ws).protocols([PRIVATE_PROTOCOL]).on_upgrade(move |mut socket| async move {
        // The selected future must drop both transports before the receiver confirms drain.
        let end = tokio::select! {
            biased;
            _ = lease.cancel.changed() => RelayEnd::session(Reason::SnapshotDrain),
            _ = async {
                let Some(ticket)=reservation else{return std::future::pending::<()>().await};
                loop {
                    tokio::time::sleep(Duration::from_secs(15)).await;
                    if !matches!(tokio::time::timeout(Duration::from_secs(15),worker.store.renew_viewer(ticket)).await,Ok(Ok(()))) {break;}
                }
            } => RelayEnd::session(Reason::AuthorizationRejected),
            end = async {
                if !current(&worker, expected, &handle).await {
                    return RelayEnd::session(Reason::AuthorizationRejected);
                }
                if let Err(end) = send_banner(&mut socket).await {
                    return end;
                }
                bridge(Endpoint::Socket(socket), Endpoint::guest(guest), || current(&worker, expected, &handle)).await
            } => end,
        };
        drop(lease);
        if let Some(ticket)=reservation{let _=worker.store.release_viewer(ticket).await;}
        end.record(Hop::WorkerGuest, expected);
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn snapshot_waits_for_all_desktop_viewers_to_release() {
        let streams = DesktopStreams::default();
        let id = Uuid::new_v4();
        let mut lease = streams.reserve(id).unwrap();
        assert!(!streams.idle(id, Duration::ZERO));
        let mut second = streams.reserve(id).unwrap();
        let third = streams.reserve(id).unwrap();
        let fourth = streams.reserve(id).unwrap();
        assert!(streams.reserve(id).is_err());
        drop(third);
        drop(fourth);
        let other = streams.clone();
        let drain = tokio::spawn(async move { other.drain(id).await });
        lease.cancel.changed().await.unwrap();
        assert!(!drain.is_finished());
        drop(lease);
        second.cancel.changed().await.unwrap();
        assert!(!drain.is_finished());
        assert!(!streams.idle(id, Duration::ZERO));
        assert!(streams.reserve(id).is_err());
        drop(second);
        drain.await.unwrap().unwrap();
        assert!(!streams.idle(id, Duration::from_secs(30)));
        assert!(streams.reserve(id).is_ok());
    }
}
