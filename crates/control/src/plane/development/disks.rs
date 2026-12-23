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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    space: Option<Uuid>,
    action: CopyAction,
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    image_version: Option<String>,
    image: Uuid,
    project: Option<Uuid>,
    generation: Option<u64>,
    point: Option<Uuid>,
    cpu_millis: Option<u32>,
    memory_mib: Option<u64>,
    ttl_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    network: Option<Network>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    allow_hosts: std::collections::BTreeSet<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cancel {
    project: Uuid,
    retries: u32,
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
            let ids = tasks.iter().map(|v| v.id).collect::<Vec<_>>();
            return Ok(
                Json(json!({"enabled":registry.copies_enabled(),"items":tasks,
                  "observations":self.store()?.disk_observations(owner,&ids).await.map_err(vm::fault)?.iter().map(|e|json!({"id":e.id,"worker":e.worker,"observed":e.observed,"phase":e.phase})).collect::<Vec<_>>() })).into_response(),
            );
        }
        self.dev_permit(true, Network::Offline)?;
        let raw = match rest {
            [raw, "retry" | "cancel"] if req.method() == Method::POST => raw,
            [raw] => raw,
            _ => return Err(invalid()),
        };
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
        let cancelling = matches!(rest, [_, "cancel"]);
        let result = match *req.method() {
            Method::POST if cancelling => self
                .cancel_disk(hub, registry, owner, id, req)
                .await
                .map(|v| (StatusCode::ACCEPTED, Json(v)).into_response()),
            Method::POST if matches!(rest, [_, "retry"]) => self
                .resume_disk(hub, registry, owner, id)
                .await
                .map(|v| (StatusCode::ACCEPTED, Json(v)).into_response()),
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
        let result = match result {
            Ok(r) if !cancelling => registry
                .enqueue_disk(id)
                .await
                .map(|_| r)
                .map_err(vm::fault),
            other => other,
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

    async fn cancel_disk(
        &self,
        hub: &Hub,
        registry: &Registry,
        owner: Uuid,
        id: Uuid,
        req: Request<Body>,
    ) -> Result<CopyView, Fault> {
        let expected: Cancel = presets::json_body(req, 512).await?;
        let task = registry
            .task(owner, id)
            .map_err(vm::fault)?
            .ok_or_else(missing)?;
        if task.project != expected.project || task.retries != expected.retries {
            return Err(Fault::conflict("Disk attempt changed"));
        }
        let _guard = hub.workspace_lock(task.project)?.lock_owned().await;
        registry
            .cancel_copy(owner, id, expected.project, expected.retries)
            .await
            .map_err(vm::fault)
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
        let network = p.network.unwrap_or_default();
        self.dev_permit(true, network)?;
        if !p.action.creates_workspace() && (p.network.is_some() || !p.allow_hosts.is_empty()) {
            return Err(invalid());
        }
        if !registry.copies_enabled() {
            return Err(Fault(UNAVAILABLE, "Offline disk copies are not configured"));
        }
        let env = qemu::environment(p.image);
        let (image, defaults) = registry
            .selected_with_boot_defaults(&env, true)
            .map_err(vm::fault)?;
        if !image.admin_only
            || image.spec.os != qemu::Guest::Windows
            || p.image_version.as_deref().is_some_and(|label| {
                p.action != CopyAction::SaveVersion || !qemu::valid_image_version(label)
            })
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
        let space = if let Some(id) = p.project {
            let source = hub.read(owner, id).await?;
            if p.space.is_some() && p.space != source.space {
                return Err(invalid());
            }
            source.space
        } else if let Some(id) = p.point {
            let prior = registry
                .task(owner, id)
                .map_err(vm::fault)?
                .ok_or_else(missing)?;
            if p.space.is_some() && p.space != prior.space {
                return Err(invalid());
            }
            prior.space
        } else {
            p.space.filter(|s| *s != owner)
        };
        if let Some(id) = space {
            workflow::require_space(self, hub, id, true).await?;
        }
        let rights = self
            .disk_permissions(&image, space)
            .await?
            .ok_or_else(missing)?;
        if !rights.can_snapshot {
            return Err(Fault(
                FORBIDDEN,
                "Snapshot permission required for a saved working disk",
            ));
        }
        if p.action == CopyAction::SaveVersion
            && !self
                .store()?
                .can_prepare_version(
                    space,
                    image.id,
                    image.sha256.as_deref().ok_or_else(missing)?,
                    owner,
                )
                .await
                .map_err(vm::fault)?
        {
            return Err(Fault(FORBIDDEN, "Image maintenance permission required"));
        }
        let defaults = workflow::boot_map(hub, space)
            .await?
            .get(&image.id)
            .copied()
            .or(defaults);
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
                            && j.complete()
                    })
            {
                return Err(missing());
            }
            let mut w = Workspace::from_launch(
                owner,
                LaunchSandbox {
                    name: p.name.clone(),
                    environment: env.clone(),
                    desktop: true,
                    persistence: SandboxPersistence::Machine,
                    network,
                    allow_hosts: p.allow_hosts.clone(),
                    cpu_millis: p.cpu_millis.or_else(|| defaults.map(|d| d.cpu_millis)),
                    memory_mib: p
                        .memory_mib
                        .or_else(|| defaults.map(|d| d.memory_mib))
                        .or(Some(4096)),
                    ttl_seconds: p.ttl_seconds,
                    ..Default::default()
                },
            )?;
            w.space = space;
            self.workspace_image(hub, &w.settings, w.space).await?;
            w.extra_hosts
                .retain(|h| !hub.defaults.borrow().domains.contains(h));
            self.check_display(config, &w.settings)?;
            w.settings.check(std::slice::from_ref(&env))?;
            // The initial record *is* the durable enqueue intent. The runtime
            // cannot mount it until the registry has acknowledged that same ID.
            w.pending_disk = Some(CopyOrder {
                space,
                image_version: None,
                request: id,
                actor: owner,
                action: p.action,
                name: p.name.clone(),
                image: p.image,
                project: w.id,
                generation: 0,
                point: p.point,
            });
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
            space,
            image_version: p.image_version,
            request: id,
            actor: owner,
            action: p.action,
            name: p.name,
            image: p.image,
            project,
            generation,
            point: p.point,
        };
        let _guard = hub.workspace_lock(project)?.lock_owned().await;
        let mut w = hub.read(owner, project).await?;
        if w.space != space
            || !w.settings.machine
            || w.settings.environment != env
            || w.retiring.is_some()
        {
            return Err(invalid());
        }
        // The same request can safely be repeated after the workspace reopened.
        if registry
            .disk_tasks(owner)
            .map_err(vm::fault)?
            .iter()
            .any(|j| j.id == id)
        {
            let receipt = registry.queue_copy(order).map_err(vm::fault)?;
            if w.pending_disk.as_ref().is_some_and(|o| o.request == id) {
                w.pending_disk = None;
                hub.update(&w).await?;
            }
            return Ok(receipt);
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
            Ok(receipt) => {
                if w.pending_disk.take().is_some() {
                    hub.update(&w).await?;
                }
                Ok(receipt)
            }
            Err(error) => {
                // Remove only our newly reserved, never-started workspace. A
                // conflict with another owner or a replay cannot delete it.
                if let Some(new) = proposed
                    && registry.task(owner, id).is_ok_and(|t| t.is_none())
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

impl Unified {
    async fn resume_disk(
        &self,
        hub: &Hub,
        registry: &Registry,
        owner: Uuid,
        id: Uuid,
    ) -> Result<CopyView, Fault> {
        let task = registry
            .task(owner, id)
            .map_err(vm::fault)?
            .ok_or_else(missing)?;
        let _guard = hub.workspace_lock(task.project)?.lock_owned().await;
        // Resuming cancellation can only finish cleanup. It must still
        // work if the original template has since been unassigned.
        if task.cancelling() {
            return registry.retry_copy(owner, id).map_err(vm::fault);
        }
        let image = registry
            .version_info(&qemu::environment(task.image))
            .map_err(vm::fault)?;
        if !self
            .disk_permissions(&image, task.space)
            .await?
            .is_some_and(|r| r.can_snapshot)
        {
            return Err(Fault(FORBIDDEN, "Snapshot permission required"));
        }
        if task.action == CopyAction::SaveVersion
            && !self
                .store()?
                .can_prepare_version(
                    task.space,
                    image.id,
                    image.sha256.as_deref().ok_or_else(missing)?,
                    owner,
                )
                .await
                .map_err(vm::fault)?
        {
            return Err(Fault(FORBIDDEN, "Image maintenance permission required"));
        }
        if task.failed() {
            let w = hub.read(owner, task.project).await?;
            if !w.settings.machine
                || w.generation != task.generation
                || w.sandbox.is_some()
                || w.retiring.is_some()
                || w.settings.environment != qemu::environment(task.image)
            {
                return Err(Fault::conflict("Restore source or generation changed"));
            }
            return registry.restart_failed(owner, id).map_err(vm::fault);
        }
        registry.retry_copy(owner, id).map_err(vm::fault)
    }
}

/// Replay only a never-started, owner-bound placeholder. No inference from
/// names or old data. A duplicate registry submission returns its old receipt.
async fn pending(hub: &Hub) -> Result<(), Fault> {
    let Some(registry) = &hub.qemu else {
        return Ok(());
    };
    let raw: Vec<String> = sqlx::query_scalar(
        "SELECT record FROM workspaces WHERE sandbox IS NULL AND record::jsonb ? 'pending_disk'",
    )
    .fetch_all(&hub.db)
    .await?;
    for v in raw {
        let row: Workspace = serde_json::from_str(&v).map_err(|_| internal())?;
        let _lock = hub.workspace_lock(row.id)?.lock_owned().await;
        let mut w = match hub.read(row.owner, row.id).await {
            Ok(w) => w,
            Err(e) if e.0 == StatusCode::NOT_FOUND => continue,
            Err(e) => return Err(e),
        };
        let Some(order) = w.pending_disk.take() else {
            continue;
        };
        if order.actor != w.owner
            || order.project != w.id
            || order.generation != 0
            || w.generation != 0
            || !w.settings.machine
            || !order.action.creates_workspace()
            || w.sandbox.is_some()
            || w.retiring.is_some()
            || w.settings.environment != qemu::environment(order.image)
        {
            return Err(Fault::conflict("Disk intent and workspace identity differ"));
        }
        match registry.queue_copy(order.clone()) {
            Ok(_) => hub.update(&w).await?,
            Err(e) if e.code == goldenhoop_protocol::ErrorCode::BackendUnavailable => {
                return Err(vm::fault(e));
            }
            Err(e) => {
                if registry
                    .task(w.owner, order.request)
                    .is_ok_and(|t| t.is_none())
                {
                    hub.remove(&w).await?;
                } else {
                    return Err(vm::fault(e));
                }
            }
        }
    }
    Ok(())
}
pub(in crate::plane) async fn reconcile_disks(config: &Arc<Config>) -> Result<(), Error> {
    let Some(hub) = &config.dev else {
        return Ok(());
    };
    let Some(registry) = &hub.qemu else {
        return Ok(());
    };
    let mut pending_intents = pending(hub).await.is_err();
    registry.replay_disks().await?;
    let weak = Arc::downgrade(config);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let Some(c) = weak.upgrade() else { break };
            let Some(h) = &c.dev else { break };
            if pending_intents {
                pending_intents = pending(h).await.is_err();
            }
            if let Some(r) = &h.qemu
                && let Err(e) = r.replay_disks().await
            {
                eprintln!(
                    "An offline disk task still needs reconciliation ({:?})",
                    e.code
                );
            }
        }
    });
    Ok(())
}
