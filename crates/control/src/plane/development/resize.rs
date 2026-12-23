//! Capacity reporting refers to the original sandbox, even while a write is pending.
use super::*;
use goldenhoop_protocol::WorkspaceCapacity;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    sandbox_id: Uuid,
    #[serde(default)]
    workspace_mib: Option<u32>,
}

async fn capacity(m: &Member, sid: Uuid, limit: Option<u32>) -> Result<WorkspaceCapacity, Fault> {
    let body = serde_json::to_vec(&goldenhoop_protocol::WorkspaceResize {
        workspace_mib: limit,
    })
    .map_err(|_| invalid())?;
    let state: WorkspaceCapacity = m
        .exchange(
            Method::POST,
            &format!("/v1/sandboxes/{sid}/workspace-capacity"),
            Some(body),
        )
        .await?;
    if state.sandbox_id != sid
        || state.workspace_mib == 0
        || state.workspace_mib > state.requested_mib
        || state.requested_mib > state.maximum_mib
        || u64::from(state.maximum_mib) > goldenhoop_protocol::capacity::MAX_MEMORY_MIB
        || limit.is_some_and(|n| n != state.requested_mib)
    {
        return Err(Fault::conflict("Workspace resize receipt mismatch"));
    }
    Ok(state)
}

pub(super) async fn change(
    m: &Member,
    hub: &Hub,
    w: &mut Workspace,
    body: Value,
) -> Result<Response, Fault> {
    let requested: Change = serde_json::from_value(body).map_err(|_| invalid())?;
    let sid = w
        .sandbox
        .filter(|sid| w.ready && *sid == requested.sandbox_id)
        .ok_or_else(|| Fault::conflict("Workspace session changed"))?;
    if requested
        .workspace_mib
        .is_some_and(|n| n == 0 || u64::from(n) > w.settings.memory_mib)
    {
        return Err(invalid());
    }
    let state = capacity(m, sid, requested.workspace_mib).await?;
    let observed = u64::from(state.workspace_mib);
    let previous = w.retained_workspace_mib;
    // Only a measured limit may become a prerequisite for the next session.
    // A rejected /resize or a disabled kubelet feature must not strand a saved project.
    if observed > w.default_workspace_mib() {
        w.retained_workspace_mib = Some(state.workspace_mib);
    }
    if w.workspace_mib != Some(observed) || previous != w.retained_workspace_mib {
        w.workspace_mib = Some(observed);
        hub.update(w).await?;
    }
    Ok(Json(state).into_response())
}

impl Workspace {
    fn default_workspace_mib(&self) -> u64 {
        (self.settings.memory_mib / 2).clamp(64, 4096)
    }
    /// Recreate the saved tmpfs limit before unpacking files. Setting a larger
    /// memory budget may already provide the requested mount capacity.
    pub(super) async fn provision_workspace(&self, m: &Member, sid: Uuid) -> Result<(), Fault> {
        let Some(target) = self
            .retained_workspace_mib
            .filter(|n| u64::from(*n) > self.default_workspace_mib())
        else {
            return Ok(());
        };
        let mut state = capacity(m, sid, Some(target)).await?;
        for _ in 0..45 {
            if state.workspace_mib == target && state.requested_mib == target {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(800)).await;
            state = capacity(m, sid, None).await?;
        }
        Err(Fault::conflict(
            "Workspace size not yet confirmed, retry opening the same session",
        ))
    }
}
