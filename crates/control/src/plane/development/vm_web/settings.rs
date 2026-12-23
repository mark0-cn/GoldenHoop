//! Mode changes are fenced to the exact workspace generation. A truly
//! offline run has no NIC. Only a stopped working disk can gain one later.
use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    generation: u64,
    sandbox_id: Option<Uuid>,
    expected_revision: u64,
    network: Network,
}
impl Unified {
    pub(in crate::plane::development) async fn change_desktop_network(
        &self,
        hub: &Hub,
        w: &mut Workspace,
        body: Value,
    ) -> Result<Response, Fault> {
        let change: Change = serde_json::from_value(body).map_err(|_| invalid())?;
        self.dev_permit(true, change.network)?;
        if w.owner != self.dev_actor() || !w.settings.vm() {
            return Err(missing());
        }
        if w.generation != change.generation
            || w.sandbox != change.sandbox_id
            || w.network_revision != change.expected_revision
            || w.pending_disk.is_some()
        {
            return Err(Fault::conflict(
                "Refresh the current desktop and network settings",
            ));
        }
        let mut next = w.settings.clone();
        next.network = change.network;
        let image = self.workspace_image(hub, &next, w.space).await?;
        if image.spec.managed || !hub.qemu.as_ref().is_some_and(|r| r.web_configured()) {
            return Err(invalid());
        }
        if let Some(sid) = w.sandbox {
            let stored = self.store()?.sandbox(sid).await.map_err(vm::fault)?;
            if !w.ready
                || stored.sandbox.state != SandboxState::Running
                || stored.sandbox.desired_state != DesiredState::Running
                || stored.sandbox.cleanup != CleanupState::Pending
                || stored.sandbox.profile != qemu::CONSOLE
                || stored.sandbox.expires_at <= chrono::Utc::now()
                || stored.sandbox.image != image.reference().map_err(vm::fault)?
                || stored.request.metadata.get(qemu::WEB_WORKSPACE) != Some(&w.id.to_string())
            {
                return Err(Fault::conflict(
                    "The current desktop has no active web interface",
                ));
            }
            if w.settings.memory {
                w.retained_nic = true;
            }
        } else if !w.settings.machine && w.settings.project_mib.is_none() {
            return Err(Fault::conflict(
                "Start a new temporary desktop to select networking",
            ));
        }
        let policy = hub.policy(w)?;
        if w.settings.network != change.network {
            w.network_revision = w.network_revision.checked_add(1).ok_or_else(invalid)?;
            w.settings = next;
            hub.update(w).await?;
            policy.set_mode(change.network);
        }
        Ok(Json(
            json!({"workspace_id":w.id,"network":w.settings.network,"revision":w.network_revision,
            "sandbox_id":w.sandbox,"generation":w.generation}),
        )
        .into_response())
    }
}
