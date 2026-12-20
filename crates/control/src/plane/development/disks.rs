//! System volumes have a separate lifetime from file archives. Trust current
//! workspace records and immutable version IDs, never user supplied disk paths.
use super::*;
use goldenhoop_control::qemu::{CopyAction, CopyOrder, CopyView, Registry};
use goldenhoop_protocol::{
    AuditAction, AuditActor, AuditEvent, AuditPhase, LaunchSandbox, SandboxPersistence, qemu,
};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Input {
    action: CopyAction,
    name: String,
    image: Uuid,
    project: Option<Uuid>,
    generation: Option<u64>,
    point: Option<Uuid>,
    cpu_millis: Option<u32>,
    memory_mib: Option<u64>,
    ttl_seconds: Option<u64>,
}

impl Unified {
    pub(super) async fn disk_route(
        &self,
        config: &Config,
        hub: &Hub,
        req: Request<Body>,
        rest: &[&str],
    ) -> Result<Response, Fault> {
        if self.caller.as_ref().is_some_and(|k| {
            self.principal.is_none() || !matches!(k.resources, KeyResources::Sandboxes(_))
        }) {
            return Err(Fault(
                FORBIDDEN,
                "Use your own browser account for system disks",
            ));
        }
        let registry = hub.qemu.as_ref().ok_or_else(missing)?;
        let owner = self.dev_actor();
        if req.uri().query().is_some() {
            return Err(invalid());
        }
        if req.method() == Method::GET && rest.is_empty() {
            let tasks = registry.disk_tasks(owner).map_err(vm::fault)?;
            return Ok(
                Json(json!({"enabled":registry.copies_enabled(),"items":tasks})).into_response(),
            );
        }
        self.dev_permit(true, Network::Offline)?;
        let [raw] = rest else { return Err(invalid()) };
        let id: Uuid = raw.parse().map_err(|_| invalid())?;
        if id.is_nil() || id.to_string() != *raw {
            return Err(invalid());
        }
        let audit = AuditEvent {
            actor: if self.caller.is_none() {
                AuditActor::Bootstrap
            } else {
                AuditActor::ApiKey
            },
            key_id: self.caller.as_ref().map(|k| k.id),
            request_id: Some(Uuid::new_v4()),
            target_id: Some(id),
            sandbox_id: None,
            action: AuditAction::Template,
            phase: AuditPhase::RequestStarted,
            http_status: None,
        };
        let store = self.store()?;
        store.append_audit(&audit).await.map_err(vm::fault)?;
        let result = match *req.method() {
            Method::PUT => self
                .queue_disk(config, hub, registry, req, id)
                .await
                .map(|view| (StatusCode::ACCEPTED, Json(view)).into_response()),
            Method::DELETE => registry
                .delete_point(owner, id)
                .map_err(vm::fault)
                .map(|_| {
                    (StatusCode::ACCEPTED, Json(json!({"id":id,"deleting":true}))).into_response()
                }),
            _ => Err(invalid()),
        };
        store
            .append_audit(&AuditEvent {
                phase: AuditPhase::HttpReturned,
                http_status: Some(
                    result
                        .as_ref()
                        .map_or_else(|e| e.0.as_u16(), |r| r.status().as_u16()),
                ),
                ..audit
            })
            .await
            .map_err(vm::fault)?;
        result
    }

    async fn queue_disk(
        &self,
        config: &Config,
        hub: &Hub,
        registry: &Registry,
        req: Request<Body>,
        id: Uuid,
    ) -> Result<CopyView, Fault> {
        let p: Input = presets::json_body(req, 4096).await?;
        let owner = self.dev_actor();
        if !registry.copies_enabled() {
            return Err(Fault(UNAVAILABLE, "Offline disk copies are not configured"));
        }
        if p.action == CopyAction::SaveVersion && self.caller.is_some() {
            return Err(Fault(
                FORBIDDEN,
                "Only the administrator can create a version",
            ));
        }
        let env = qemu::environment(p.image);
        let image = registry.selected(&env, true).map_err(vm::fault)?;
        if !image.admin_only
            || image.spec.os != qemu::Guest::Windows
            || p.name.is_empty()
            || p.name.trim() != p.name
            || p.name.chars().count() > 60
            || p.name
                .chars()
                .any(|c| c.is_control() || matches!(c, '/' | '\\'))
            || (p.action == CopyAction::Restore) != p.point.is_some()
        {
            return Err(invalid());
        }
        let rights = self.disk_permissions(&image).await?.ok_or_else(missing)?;
        if !rights.can_snapshot {
            return Err(Fault(
                FORBIDDEN,
                "Snapshot permission required for a saved working disk",
            ));
        }
        let fingerprint = goldenhoop_store::fingerprint(&p).map_err(|_| invalid())?;
        let mut proposed = None;
        let (project, generation) = if p.action.creates_workspace() {
            if p.project.is_some() || p.generation.is_some() {
                return Err(invalid());
            }
            if let Some(point) = p.point
                && !registry
                    .disk_tasks(owner)
                    .map_err(vm::fault)?
                    .iter()
                    .any(|j| {
                        j.id == point
                            && j.image == p.image
                            && j.action == CopyAction::Snapshot
                            && !j.pending()
                    })
            {
                return Err(missing());
            }
            let w = Workspace::from_launch(
                owner,
                LaunchSandbox {
                    name: p.name.clone(),
                    environment: env.clone(),
                    desktop: true,
                    persistence: SandboxPersistence::Machine,
                    cpu_millis: p.cpu_millis,
                    memory_mib: p.memory_mib.or(Some(4096)),
                    ttl_seconds: p.ttl_seconds,
                    ..Default::default()
                },
            )?;
            self.workspace_image(hub, &w.settings).await?;
            self.check_display(config, &w.settings)?;
            w.settings.check(std::slice::from_ref(&env))?;
            let project = self
                .store()?
                .claim_workspace(
                    owner,
                    w.id,
                    &w.settings.name,
                    &catalog::encode(&w)?,
                    &format!("disk-{id}"),
                    &fingerprint,
                )
                .await
                .map_err(presets::store_fault)?;
            if w.id == project {
                proposed = Some(w)
            }
            (project, 0)
        } else {
            if p.cpu_millis.is_some() || p.memory_mib.is_some() || p.ttl_seconds.is_some() {
                return Err(invalid());
            }
            (
                p.project.ok_or_else(invalid)?,
                p.generation.filter(|n| *n > 0).ok_or_else(invalid)?,
            )
        };
        let order = CopyOrder {
            request: id,
            actor: owner,
            action: p.action,
            name: p.name,
            image: p.image,
            project,
            generation,
            point: p.point,
        };
        let _guard = hub.locks[project.as_bytes()[0] as usize % hub.locks.len()]
            .lock()
            .await;
        let mut w = hub.read(owner, project).await?;
        if !w.settings.machine || w.settings.environment != env || w.retiring.is_some() {
            return Err(invalid());
        }
        // The same request can safely be repeated after the workspace reopened.
        if registry
            .disk_tasks(owner)
            .map_err(vm::fault)?
            .iter()
            .any(|j| j.id == id)
        {
            return registry.queue_copy(order).map_err(vm::fault);
        }
        if w.generation != generation || self.resolve_binding(hub, &w).await?.sandbox_id.is_some() {
            return Err(Fault::conflict(
                "Shut down the current generation before saving a system disk",
            ));
        }
        if let Some(sid) = w.sandbox {
            hub.disconnect(sid);
            w.released();
            hub.update(&w).await?;
        }
        match registry.queue_copy(order) {
            Ok(receipt) => Ok(receipt),
            Err(error) => {
                // Remove only our newly reserved, never-started workspace. A
                // conflict with another owner or a replay cannot delete it.
                if let Some(new) = proposed
                    && w.generation == 0
                    && w.sandbox.is_none()
                {
                    hub.remove(&new).await?;
                }
                Err(vm::fault(error))
            }
        }
    }
}
