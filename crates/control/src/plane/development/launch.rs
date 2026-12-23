//! Admission for the unified sandbox workbench.
use super::*;
use goldenhoop_protocol::{
    Availability, LaunchSandbox, SandboxBinding, SandboxPersistence as Keep,
};

use goldenhoop_protocol::SandboxAction as Action;

fn image_defaults(req: &mut LaunchSandbox, defaults: goldenhoop_control::qemu::BootDefaults) {
    req.cpu_millis.get_or_insert(defaults.cpu_millis);
    req.memory_mib.get_or_insert(defaults.memory_mib);
}

fn completed_stop(w: &Workspace, current: &SandboxBinding, action: &Action) -> bool {
    w.settings.vm()
        && w.generation == action.generation
        && current.generation == action.generation
        && current.sandbox_id.is_none()
        && w.sandbox.is_some()
        && w.sandbox == action.sandbox_id
        && ((w.settings.machine || w.settings.project_mib.is_some())
            && current.state == "stopped"
            && action.action == "close"
            || w.settings.memory && current.state == "hibernated" && action.action == "hibernate"
            || w.settings.temporary
                && current.state == "terminated"
                && action.action == "terminate"
                && action.discard_unsaved)
}

impl Workspace {
    pub(super) fn binding(&self, state: &str) -> SandboxBinding {
        SandboxBinding {
            id: self.id,
            sandbox_id: self.sandbox,
            generation: self.generation,
            desktop_workspace_id: if self.settings.display.is_some() {
                self.sandbox
            } else {
                None
            },
            name: self.settings.name.clone(),
            environment: self.settings.environment.clone(),
            desktop: self.settings.display.is_some(),
            persistence: if self.settings.machine {
                Keep::Machine
            } else if self.settings.memory {
                Keep::Memory
            } else if self.settings.temporary {
                Keep::Temporary
            } else {
                Keep::Files
            },
            state: state.into(),
            startup_execution: self.startup_execution,
            vm_status: None,
        }
    }
    pub(super) fn from_launch(owner: Uuid, req: LaunchSandbox) -> Result<Self, Fault> {
        let memory = req.persistence == Keep::Memory;
        let machine = req.persistence == Keep::Machine;
        let qemu = goldenhoop_protocol::qemu::version(&req.environment).is_some();
        if (machine && !qemu)
            || (qemu
                && (req.workspace_mib.is_some() && req.persistence != Keep::Files
                    || memory
                        && (req.idle_seconds.unwrap_or(0) != 0
                            || req.retention_seconds.unwrap_or(0) != 0)
                    || !req.connections.is_empty()
                    || !req.cpu_millis.unwrap_or(2000).is_multiple_of(1000)))
        {
            return Err(Fault(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Select an available QEMU disk, whole CPU cores and a supported storage policy",
            ));
        }
        let id = Uuid::new_v4();
        let name = if req.name.is_empty() {
            format!("{}-{}", req.environment, &id.simple().to_string()[..8])
        } else {
            req.name
        };
        let display = if req.desktop {
            Some(req.resolution.unwrap_or_else(|| "1280x720".into()))
        } else {
            if req.resolution.is_some() || memory {
                return Err(invalid());
            }
            None
        };
        if (!memory && (req.idle_seconds.is_some() || req.retention_seconds.is_some()))
            || (req.network != Network::Allowlist && !req.allow_hosts.is_empty())
            || req.allow_hosts.len() > 128
        {
            return Err(invalid());
        }
        let settings = Settings {
            name,
            environment: req.environment,
            network: req.network,
            cpu_millis: req
                .cpu_millis
                .unwrap_or(if memory && !qemu { 1000 } else { 2000 }),
            memory_mib: req
                .memory_mib
                .unwrap_or(if memory && !qemu { 512 } else { 2048 }),
            ttl_seconds: req
                .ttl_seconds
                .unwrap_or(if memory && !qemu { 1200 } else { lifetime() }),
            variables: req.variables,
            connections: req.connections,
            template_variables: req.template_variables,
            startup: req.startup,
            working_directory: req.working_directory.unwrap_or_else(|| {
                if memory {
                    "/workspace".into()
                } else {
                    settings::project_dir()
                }
            }),
            labels: req.labels,
            temporary: req.persistence == Keep::Temporary,
            prefer_warm: req.prefer_warm,
            project_mib: if qemu { req.workspace_mib } else { None },
            memory,
            machine,
            display,
            idle_seconds: req.idle_seconds.unwrap_or(0),
            retention_seconds: req.retention_seconds.unwrap_or(0),
        };
        if memory
            && !qemu
            && (settings.environment != "base"
                || settings.network != Network::Offline
                || !settings.cpu_millis.is_multiple_of(1000)
                || settings.memory_mib < 512
                || settings.working_directory != "/workspace"
                || req.workspace_mib.is_some()
                || settings.idle_seconds != 0
                    && !(30..=settings.ttl_seconds.saturating_sub(120))
                        .contains(&u64::from(settings.idle_seconds))
                || (settings.retention_seconds > 0
                    && settings.retention_seconds
                        < goldenhoop_protocol::DESKTOP_MIN_RETENTION_SECONDS))
        {
            return Err(Fault(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Hibernation requires a compatible offline desktop with at least 512 MiB",
            ));
        }
        if !qemu
            && req
                .workspace_mib
                .is_some_and(|size| size == 0 || u64::from(size) > settings.memory_mib)
        {
            return Err(invalid());
        }
        let mut w = Self::new(owner, settings);
        w.id = id;
        w.retained_workspace_mib = req.workspace_mib;
        w.original_lease = Some(w.lease);
        for name in req.allow_hosts {
            let name = policy::domain(&name)?;
            w.extra_hosts.insert(name);
        }
        Ok(w)
    }
}

impl Unified {
    /// The catalog lists verified operator choices. Clients never choose a
    /// node, fabricate a profile, or infer graphical support from a name.
    async fn sandbox_catalog(
        &self,
        config: &Config,
        space: Option<Uuid>,
    ) -> Result<Response, Fault> {
        self.dev_permit(false, Network::Offline)?;
        let hub = config.dev.as_ref().ok_or_else(missing)?;
        let member = self.dev_member()?;
        let profiles = self
            .store()?
            .runtime_profiles()
            .await
            .map_err(|_| internal())?;
        let ready = |id: &str| {
            profiles
                .iter()
                .find(|p| p.id == id && p.availability == Availability::Available)
        };
        let desktop = ready("local-firecracker").filter(|p| {
            p.capabilities
                .contains(&goldenhoop_protocol::Capability::MemorySnapshot)
        });
        if let Some(s) = space {
            workflow::require_space(self, hub, s, false).await?;
        }
        let command = ready(self.catalog_profile());
        let defaults = hub.defaults.borrow().clone();
        let owner = self.dev_actor();
        let store = self.store()?;
        let plan = store.budget().await.map_err(|_| internal())?;
        let mut totals = store.capacity_usage().await.map_err(|_| internal())?;
        if let Ok(pool) = store.development_catalog() {
            totals.include_project_usage(
                goldenhoop_store::capacity::projects(&mut *pool.acquire().await?)
                    .await
                    .map_err(|_| internal())?,
            );
        }
        let offer = |name: &str, profile: Option<&goldenhoop_protocol::RuntimeProfile>| {
            super::super::resource::resource_view(&plan, &totals, owner, name, profile)
        };
        let history = goldenhoop_protocol::capacity::limit(
            &plan.effective(owner, ""),
            goldenhoop_protocol::capacity::Metric::Versions,
            3,
        );
        let mut options=self.dev_envs()?.into_iter().map(|name|{
            let paired=hub.displays.contains(&name) && command.is_some();
            json!({"name":name,"ready":command.is_some(),"desktop":paired,"capacity":offer(&name,command),
                "hibernate":name=="base" && desktop.is_some(),"online_resize": name!="base" && member.scheduled && command.is_some()})
        }).collect::<Vec<_>>();
        if let Some(registry) = &hub.qemu {
            let web =
                self.dev_permit(true, Network::Allowlist).is_ok() && hub.guest_web_ready().await;
            let defaults_by_version = workflow::boot_map(hub, space).await?;
            for choice in registry
                .launch_choices()
                .map_err(vm::fault)?
                .into_iter()
                .filter(|item| item.image.selectable(true))
            {
                let image = choice.image;
                let boot_defaults = defaults_by_version.get(&image.id).copied().or(choice.boot);
                let rights = if image.admin_only {
                    self.disk_permissions(&image, space).await?
                } else {
                    None
                };
                if image.admin_only && rights.is_none() {
                    continue;
                }
                let managed = image.spec.managed;
                let env = goldenhoop_protocol::qemu::environment(image.id);
                let disk = if image.admin_only && registry.copies_enabled() {
                    Some(registry.copy_capacity(owner, &image).map_err(vm::fault)?)
                } else {
                    None
                };
                let project_disk = registry.windows_layers()
                    && !managed
                    && image.spec.os == goldenhoop_protocol::qemu::Guest::Windows;
                let hibernate = project_disk
                    && registry.native_enabled()
                    && (!image.admin_only || rights.as_ref().is_some_and(|r| r.can_snapshot));
                options.push(json!({"name":env,"boot_defaults":boot_defaults,"capacity":offer(&env,ready(image.profile())),"disk_capacity":disk,"title":image.spec.name,"os":image.spec.os,
                    "profile":image.profile(),"version_id":image.id,"image_version":image.image_version,"image":image.reference().map_err(vm::fault)?,"qemu":true,"managed":managed,
                    "desktop_web":web && !managed,
                    "network_default":if web && !managed && self.browser_web.is_none() {choice.network}else{Network::Offline},
                    "ready":ready(image.profile()).is_some(),"desktop":true,"hibernate":hibernate,"project_disk":project_disk,"online_resize":false,
                    "admin_only":image.admin_only && self.caller.is_none(),"assigned":image.admin_only && self.caller.is_some(),"disk_tasks":image.admin_only && registry.copies_enabled() && image.spec.os==goldenhoop_protocol::qemu::Guest::Windows,"can_snapshot":rights.is_some_and(|g|g.can_snapshot),"machine":!image.admin_only && registry.clones_enabled(),"virtual_bytes":image.virtual_bytes,"temporary_disk":"copy_on_write","commands":managed,"files":managed,"network":managed||web}));
            }
        }
        Ok(Json(json!({"space":space.unwrap_or(owner),"environments":options,"can_create":self.dev_permit(true,Network::Offline).is_ok(),
            "service_connections":hub.vault.is_some() && self.dev_permit(true,Network::Allowlist).is_ok(),
            "can_network":self.dev_permit(true,Network::Allowlist).is_ok(),"can_public":self.dev_permit(true,Network::Public).is_ok(),"history":history,"desktop_capacity":offer("desktop",desktop),
            "max_archive_bytes":MAX_ARCHIVE,"allowlist":defaults.domains,"source_groups":defaults.groups(),
            "prewarm":profiles.iter().any(|p|p.capabilities.contains(&goldenhoop_protocol::Capability::WarmPool)),
            "command_limits":command.map(|p|p.max_resources.clone()),"desktop_limits":desktop.map(|p|p.max_resources.clone())})).into_response())
    }

    pub(super) async fn launch_space(
        &self,
        config: &Config,
        req: Request<Body>,
        limit: Arc<Semaphore>,
    ) -> Result<Response, Fault> {
        if req.headers().get_all("idempotency-key").iter().count() != 1
            || req
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_none_or(|s| s.split(';').next() != Some("application/json"))
        {
            return Err(invalid());
        }
        let key = goldenhoop_control::http::idempotency_key(req.headers())
            .map_err(|_| invalid())?
            .to_owned();
        let hub = config.dev.as_ref().ok_or_else(missing)?;
        let payload = axum::body::to_bytes(req.into_body(), 128 * 1024)
            .await
            .map_err(|_| too_large())?;
        let mut raw: Value = serde_json::from_slice(&payload).map_err(|_| invalid())?;
        let storage = raw
            .as_object_mut()
            .ok_or_else(invalid)?
            .remove("storage")
            .map(serde_json::from_value::<goldenhoop_protocol::workflow::LaunchFiles>)
            .transpose()
            .map_err(|_| invalid())?;
        let mut launch: LaunchSandbox = serde_json::from_value(raw).map_err(|_| invalid())?;
        self.dev_permit(true, launch.network)?;
        // Keep the original request's idempotency key stable if the administrator
        // later changes an image's defaults. Existing workspaces retain their settings.
        let fingerprint = match &storage {
            Some(files) => goldenhoop_store::fingerprint(&(&launch, files)),
            None => goldenhoop_store::fingerprint(&launch),
        }
        .map_err(|_| invalid())?;
        if (launch.cpu_millis.is_none() || launch.memory_mib.is_none())
            && goldenhoop_protocol::qemu::version(&launch.environment).is_some()
        {
            let (image, defaults) = hub
                .qemu
                .as_ref()
                .ok_or_else(missing)?
                .selected_with_boot_defaults(&launch.environment, true)
                .map_err(vm::fault)?;
            if let Some(defaults) = workflow::boot_map(hub, storage.as_ref().map(|f| f.space))
                .await?
                .get(&image.id)
                .copied()
                .or(defaults)
            {
                image_defaults(&mut launch, defaults);
            }
        }
        let owner = self.dev_actor();
        if launch.persistence == Keep::Files
            && launch.workspace_mib.is_none()
            && goldenhoop_protocol::qemu::version(&launch.environment).is_some()
            && let Some(r) = &hub.qemu
            && r.windows_layers()
            && let Ok(image) = r.selected(&launch.environment, true)
            && image.spec.os == goldenhoop_protocol::qemu::Guest::Windows
            && !image.spec.managed
        {
            launch.workspace_mib = Some(16 * 1024);
        }
        let mut proposal = Workspace::from_launch(owner, launch)?;
        proposal
            .extra_hosts
            .retain(|h| !hub.defaults.borrow().domains.contains(h));
        proposal.space = storage.as_ref().map(|f| f.space).filter(|id| *id != owner);
        self.check_environment(hub, &proposal.settings, proposal.space)
            .await?;
        self.check_display(config, &proposal.settings)?;
        hub.check_connections(owner, &proposal.settings).await?;
        if let Some(files) = &storage {
            workflow::validate_launch(self, hub, &proposal, files).await?
        }
        let id = self
            .store()?
            .claim_workspace(
                owner,
                proposal.id,
                &proposal.settings.name,
                &catalog::encode(&proposal)?,
                &key,
                &fingerprint,
            )
            .await
            .map_err(|e| match e.code {
                goldenhoop_protocol::ErrorCode::Conflict => {
                    Fault::conflict("Sandbox name or launch key already in use")
                }
                goldenhoop_protocol::ErrorCode::QuotaExceeded => {
                    Fault::conflict("Workspace limit reached")
                }
                _ => internal(),
            })?;
        let _lock = hub.workspace_lock(id)?.try_lock_owned().map_err(|_| {
            Fault::conflict("Sandbox launch in progress. Use the same request to retry")
        })?;
        let mut w = hub.read(owner, id).await?;
        if w.original_lease == Some(w.lease)
            && (!w.ready || (!w.settings.startup.is_empty() && w.startup_execution.is_none()))
        {
            self.open_workspace(config, limit, hub, &mut w).await?;
        }
        let resolved = self.resolve_binding(hub, &w).await?;
        if let Some(files) = storage
            && w.ready
            && w.original_lease == Some(w.lease)
        {
            workflow::attach_launch(self, hub, &w, files).await?;
        }
        Ok((
            if id == proposal.id {
                StatusCode::CREATED
            } else {
                StatusCode::OK
            },
            Json(resolved),
        )
            .into_response())
    }

    pub(super) async fn open_workspace(
        &self,
        config: &Config,
        limit: Arc<Semaphore>,
        hub: &Hub,
        w: &mut Workspace,
    ) -> Result<(), Fault> {
        self.dev_permit(true, w.settings.network)?;
        if w.settings.memory && !w.settings.vm() {
            return self.provision_memory(hub, w).await;
        }
        if w.settings.temporary && w.generation > 0 && w.sandbox.is_none() {
            return Err(Fault::conflict("Temporary sandbox was collected"));
        }
        self.open_dev(config, limit, hub, w, true).await
    }

    pub(super) async fn resolve_binding(
        &self,
        hub: &Hub,
        w: &Workspace,
    ) -> Result<SandboxBinding, Fault> {
        let mut b = self.current_binding(w).await?;
        if w.settings.vm()
            && let Some(images) = hub.qemu.as_ref()
        {
            if w.settings.memory
                && b.sandbox_id.is_none()
                && images.suspended(w.id, w.owner).map_err(vm::fault)?
            {
                b.state = "hibernated".to_owned();
                b.desktop_workspace_id = None;
            }
            b.vm_status = Some(images.vm_status(&b, w.ready));
        }
        Ok(b)
    }

    // Only account identity, environment and lifecycle fields leave the
    // server. A member's workspace settings may include private variables.
    async fn member_inventory(&self, hub: &Hub) -> Result<Vec<Value>, Fault> {
        if self.caller.is_some() || self.principal.is_some() {
            return Err(Fault(FORBIDDEN, "Administrator required"));
        }
        let labels = accounts::recipients(self.store()?)
            .await
            .map_err(vm::fault)?
            .into_iter()
            .filter_map(|a| {
                Some((
                    a["id"].as_str()?.to_owned(),
                    a["email"].as_str()?.to_owned(),
                ))
            })
            .collect::<BTreeMap<_, _>>();
        let raw:Vec<(String,String,String)>=sqlx::query_as("SELECT w.owner,w.id,w.record FROM workspaces w
            LEFT JOIN sandboxes b ON b.id=w.sandbox
            WHERE w.owner<>$1 AND NOT (coalesce(b.cleanup,'')='complete' AND w.record::jsonb#>>'{settings,temporary}'='true')")
            .bind(self.id.to_string()).fetch_all(&hub.db).await?;
        let pending = hub
            .qemu
            .as_ref()
            .map(|q| q.pending_disk_projects())
            .transpose()
            .map_err(vm::fault)?
            .unwrap_or_default();
        let mut rows = vec![];
        for (owner, id, value) in raw {
            let w: Workspace = serde_json::from_str(&value).map_err(|_| internal())?;
            if w.id.to_string() != id || w.owner.to_string() != owner {
                return Err(internal());
            }
            let mut binding = w.binding(if w.sandbox.is_some() {
                "unavailable"
            } else {
                "stopped"
            });
            binding.startup_execution = None;
            let mut machine = None;
            if w.settings.vm()
                && let Some(vm) = &hub.qemu
            {
                if w.settings.memory
                    && w.sandbox.is_none()
                    && vm.suspended(w.id, w.owner).map_err(vm::fault)?
                {
                    binding.state = "hibernated".into();
                }
                if let Ok(image) = vm.version_info(&w.settings.environment) {
                    machine = Some(
                        json!({"title":image.spec.name,"os":image.spec.os,"image_version":image.image_version,
                         "project_mib":w.settings.project_mib,"managed":image.spec.managed}),
                    );
                }
            }
            let preparing = pending.contains(&(w.owner, w.id));
            rows.push(json!({"owner":owner,"space":w.space,"label":labels.get(&owner),"binding":binding,"vm":machine,
                "network":w.settings.network,"preparing":preparing,"ready":w.ready,"expires_at":w.expires_at}));
        }
        Ok(rows)
    }

    async fn current_binding(&self, w: &Workspace) -> Result<SandboxBinding, Fault> {
        let Some(sid) = w.sandbox else {
            return Ok(w.binding("stopped"));
        };
        let member = self.dev_member()?;
        if w.settings.memory && !w.settings.vm() {
            let current = member
                .get(&format!("/v1/workspaces/{sid}/desktop-state"))
                .await;
            match current {
                Ok(state) => {
                    if state["workspace_id"] != sid.to_string() {
                        return Err(internal());
                    }
                    let mut r = w.binding(state["phase"].as_str().ok_or_else(internal)?);
                    r.generation = state["generation"].as_u64().ok_or_else(internal)?;
                    r.sandbox_id = Some(
                        serde_json::from_value(state["sandbox_id"].clone())
                            .map_err(|_| internal())?,
                    );
                    if r.state == "active" {
                        r.state = if w.ready { "running" } else { "preparing" }.to_owned();
                    }
                    return Ok(r);
                }
                Err(StatusCode::NOT_FOUND) if !w.ready => (),
                Err(status) => return Err(status.into()),
            }
        }
        let raw = member.get(&format!("/v1/sandboxes/{sid}")).await?;
        if raw["id"] != sid.to_string() {
            return Err(internal());
        }
        if raw["cleanup"] == "complete" {
            let mut result = w.binding(if w.settings.temporary || w.settings.memory {
                "terminated"
            } else {
                "stopped"
            });
            result.sandbox_id = None;
            result.desktop_workspace_id = None;
            return Ok(result);
        }
        let current = raw["state"].as_str().ok_or_else(internal)?;
        Ok(w.binding(if current == "running" && !w.ready {
            "preparing"
        } else {
            current
        }))
    }

    pub(super) async fn apply_workspace_action(
        &self,
        config: &Config,
        limit: Arc<Semaphore>,
        hub: &Hub,
        mut w: Workspace,
        change: Action,
    ) -> Result<Response, Fault> {
        let cleaning = matches!(
            change.action.as_str(),
            "terminate" | "delete" | "discard" | "abandon" | "close"
        );
        self.dev_permit(
            true,
            if cleaning {
                Network::Offline
            } else {
                w.settings.network
            },
        )?;
        let current = self.resolve_binding(hub, &w).await?;
        // A lost HTTP response can outlive the physical VM. Accept the original
        // stop request only for the exact just-collected incarnation. File saves
        // and later generations must never be inferred from runtime cleanup.
        let ended = completed_stop(&w, &current, &change);
        if current.generation != change.generation
            || (current.sandbox_id != change.sandbox_id && !ended)
        {
            return Err(Fault::conflict(
                "Sandbox generation changed. Refresh before acting",
            ));
        }
        let member = self.dev_member()?;
        let action = change.action.as_str();
        if matches!(action, "terminate" | "abandon" | "close" | "hibernate")
            && w.ready
            && current.state == "running"
            && let Some(sid) = current.sandbox_id
        {
            workflow::before_close(self, hub, &w, sid).await?;
        }
        // A confirmed cleanup can arrive after a failed open/close or while the
        // user is away. Reconcile the durable pointer before editing or deleting.
        if (!w.settings.memory || w.settings.vm())
            && current.sandbox_id.is_none()
            && let Some(expired) = w.sandbox
        {
            hub.disconnect(expired);
            w.released();
            hub.update(&w).await?;
        }
        if ended {
            if w.settings.temporary {
                hub.remove(&w).await?;
                return Ok(StatusCode::NO_CONTENT.into_response());
            }
            return Ok(Json(self.resolve_binding(hub, &w).await?).into_response());
        }
        if w.settings.vm()
            && matches!(
                action,
                "restart" | "display" | "open" | "resume" | "hibernate"
            )
        {
            self.workspace_image(hub, &w.settings, w.space).await?;
        }
        if action == "restart" && w.settings.vm() {
            let sid = current.sandbox_id.ok_or_else(invalid)?;
            if !w.ready || current.state != "running" {
                return Err(Fault::conflict("VM must be running before a restart"));
            }
            let stored = self.store()?.sandbox(sid).await.map_err(vm::fault)?;
            let h = stored
                .handle
                .as_ref()
                .filter(|h| h.sandbox_id == sid)
                .ok_or_else(invalid)?;
            hub.qemu
                .as_ref()
                .ok_or_else(missing)?
                .reboot(h)
                .await
                .map_err(vm::fault)?;
            let mut binding = w.binding("restarting");
            binding.vm_status = hub.qemu.as_ref().map(|r| r.vm_status(&binding, false));
            return Ok((StatusCode::ACCEPTED, Json(binding)).into_response());
        }
        if w.settings.vm() && w.settings.memory && action != "delete" {
            let registry = hub.qemu.as_ref().ok_or_else(missing)?;
            match action {
                "hibernate" if current.state == "running" && w.ready => {
                    let sid = w.sandbox.ok_or_else(invalid)?;
                    let row = self.store()?.sandbox(sid).await.map_err(vm::fault)?;
                    let h = row
                        .handle
                        .as_ref()
                        .filter(|v| v.sandbox_id == sid)
                        .ok_or_else(missing)?;
                    registry
                        .suspend_windows(w.owner, w.id, w.lease, h)
                        .await
                        .map_err(vm::fault)?;
                    hub.disconnect(sid);
                    checkpoint::close(member, sid).await?;
                    w.released();
                    w.saved_at = Some(chrono::Utc::now().to_rfc3339());
                    hub.update(&w).await?;
                }
                "resume" if current.state == "hibernated" => self.open_vm(hub, &mut w).await?,
                "open"
                    if !w.ready
                        && current.state != "hibernated"
                        && (w.generation == 0 || w.sandbox.is_some()) =>
                {
                    self.open_vm(hub, &mut w).await?
                }
                "terminate" if change.discard_unsaved && w.sandbox.is_some() => {
                    let sid = w.sandbox.ok_or_else(invalid)?;
                    hub.disconnect(sid);
                    checkpoint::close(member, sid).await?;
                    w.released();
                    hub.update(&w).await?;
                    hub.remove(&w).await?;
                    return Ok(StatusCode::NO_CONTENT.into_response());
                }
                "discard"
                    if change.discard_unsaved
                        && current.state == "hibernated"
                        && w.sandbox.is_none() =>
                {
                    hub.remove(&w).await?;
                    return Ok(StatusCode::NO_CONTENT.into_response());
                }
                _ => return Err(invalid()),
            }
        } else if action == "display" {
            if w.settings.memory || !w.ready || current.state != "running" {
                return Err(Fault::conflict(
                    "Start this sandbox before enabling the desktop",
                ));
            }
            let sid = current.sandbox_id.ok_or_else(invalid)?;
            if w.settings.display.is_none() {
                w.settings.display = Some("1280x720".into());
            }
            self.check_display(config, &w.settings)?;
            // Adding a viewer starts a supervised session in the current Pod.
            // Do not advertise a display until a live handshake succeeds.
            self.ensure_display(hub, &mut w, sid).await?;
            hub.update(&w).await?;
        } else if action == "open" && !w.settings.memory {
            if current.state == "terminated" {
                return Err(Fault::conflict("Temporary sandbox was collected"));
            }
            self.open_workspace(config, limit, hub, &mut w).await?;
        } else if action == "delete"
            && (w.sandbox.is_none()
                || w.settings.memory
                    && matches!(
                        current.state.as_str(),
                        "discarded" | "terminated" | "unavailable"
                    )
                    && member
                        .get(&format!(
                            "/v1/sandboxes/{}",
                            current.sandbox_id.or(w.sandbox).ok_or_else(invalid)?
                        ))
                        .await?["cleanup"]
                        == "complete")
        {
            if !change.discard_unsaved {
                return Err(invalid());
            }
            if w.sandbox.is_some() {
                w.released();
                hub.update(&w).await?;
            }
            hub.remove(&w).await?;
            return Ok(StatusCode::NO_CONTENT.into_response());
        } else if w.settings.memory {
            match action {
                "open" if !w.ready => self.provision_memory(hub, &mut w).await?,
                "terminate"
                    if change.discard_unsaved
                        && matches!(
                            current.state.as_str(),
                            "running" | "preparing" | "starting" | "failed"
                        ) =>
                {
                    checkpoint::close(member, current.sandbox_id.ok_or_else(invalid)?).await?;
                    w.released();
                    hub.update(&w).await?;
                    hub.remove(&w).await?;
                    return Ok(StatusCode::NO_CONTENT.into_response());
                }
                "hibernate" | "resume" | "discard" => {
                    let anchor = w.sandbox.ok_or_else(invalid)?;
                    if action == "discard" && !change.discard_unsaved {
                        return Err(invalid());
                    }
                    let _: Value = member
                        .exchange(
                            Method::POST,
                            &format!(
                                "/v1/workspaces/{anchor}/desktop/{}/{action}",
                                current.generation
                            ),
                            None,
                        )
                        .await?;
                }
                _ => return Err(invalid()),
            }
        } else {
            // Reuse the same archive and replacement fences as existing clients.
            if !matches!(action, "save" | "close" | "abandon" | "terminate") {
                return Err(invalid());
            }
            let verb = if action == "terminate" {
                "abandon"
            } else {
                action
            };
            let sid = w.sandbox.ok_or_else(invalid)?;
            if verb == "abandon" && !change.discard_unsaved {
                return Err(invalid());
            }
            if w.settings.temporary && verb != "abandon" {
                return Err(Fault::conflict("Temporary sandboxes have no saved state"));
            }
            self.finish_session(hub, &mut w, sid, verb, change.discard_unsaved)
                .await?;
            if w.settings.temporary {
                hub.remove(&w).await?;
                return Ok(StatusCode::NO_CONTENT.into_response());
            }
        }
        Ok(Json(self.resolve_binding(hub, &w).await?).into_response())
    }

    pub(in crate::plane) async fn workbench(
        &self,
        config: &Config,
        req: Request<Body>,
        limit: Arc<Semaphore>,
        parts: &[&str],
    ) -> Result<Response, Fault> {
        let hub = config.dev.as_ref().ok_or_else(missing)?;
        let owner = self.dev_actor();
        let current_only = req.method() == Method::GET
            && parts == ["v1", "sandbox-inventory"]
            && req.uri().query() == Some("view=current");
        // The physical inventory includes other principals' runs. Browser
        // accounts and scoped keys keep the original owner-scoped paths.
        if current_only && (self.caller.is_some() || self.principal.is_some() || owner != self.id) {
            return Err(Fault(
                FORBIDDEN,
                "Current installation inventory requires an administrator",
            ));
        }
        if req.method() == Method::GET
            && parts == ["v1", "sandbox-inventory"]
            && self.principal.is_none()
            && let Some(key) = &self.caller
            && key.permissions.contains(&KeyPermission::Read)
            && let KeyResources::Sandboxes(ids) = &key.resources
        {
            // The key can enumerate only its own grant, never any owner's
            // project settings or a replacement generation.
            return Ok(Json(json!({"items":[],"permitted_sandbox_ids":ids})).into_response());
        }
        if req.method() == Method::GET
            && let ["v1", "sandboxes", id, "binding"] = parts
            && self.principal.is_none()
            && let Some(k) = self.caller.as_ref()
            && let KeyResources::Sandboxes(ids) = &k.resources
        {
            if !k.permissions.contains(&KeyPermission::Read) {
                return Err(Fault(FORBIDDEN, "Read permission required"));
            }
            let logical = Uuid::parse_str(id).map_err(|_| invalid())?;
            for &sid in ids {
                if let Some(w) = hub.attached(sid).await?
                    && w.id == logical
                {
                    let mut b = self.resolve_binding(hub, &w).await?;
                    if b.sandbox_id == Some(sid) {
                        b.startup_execution = None;
                        return Ok(Json(b).into_response());
                    }
                }
            }
            return Err(Fault(FORBIDDEN, "Binding is outside this run"));
        }
        self.dev_permit(false, Network::Offline)?;
        match (req.method(), parts) {
            (_, ["v1", "disk-tasks", rest @ ..]) => self.disk_route(config, hub, req, rest).await,
            (_, ["v1", "desktop-tools", rest @ ..]) => self.desktop_tools(hub, req, rest).await,
            (_, ["v1", "sandbox-connections", rest @ ..]) => self.connections(hub, req, rest).await,
            (_, ["v1", "sandbox-network"]) => self.software_sources(hub, req).await,
            (_, ["v1", "sandbox-presets", rest @ ..]) => self.presets(config, req, rest).await,
            (&Method::POST, ["v1", "sandboxes", id, "source"]) => {
                self.source_changes(hub, id, req).await
            }
            (&Method::GET, ["v1", "sandboxes", id, "versions", rest @ ..]) => {
                self.versions(hub, id, rest).await
            }
            (&Method::POST, ["v1", "sandboxes", id, "clone"]) => {
                self.copy_project(hub, id, req).await
            }
            (&Method::GET, ["v1", "sandboxes", "catalog"]) => {
                let space = req
                    .uri()
                    .query()
                    .map(|q| {
                        q.strip_prefix("space=")
                            .and_then(|s| Uuid::parse_str(s).ok())
                            .ok_or_else(invalid)
                    })
                    .transpose()?;
                self.sandbox_catalog(config, space.filter(|s| *s != owner))
                    .await
            }
            (&Method::POST, ["v1", "sandboxes", "launch"]) => {
                self.launch_space(config, req, limit).await
            }
            (&Method::GET, ["v1", "sandbox-inventory"]) => {
                use futures_util::{StreamExt, TryStreamExt, stream};
                let items=stream::iter(hub.list(owner).await?)
                    .map(|w|async move{
                        let binding=self.resolve_binding(hub,&w).await?;
                        let vm=if let Some(image)=goldenhoop_protocol::qemu::version(&w.settings.environment).and_then(|_|hub.qemu.as_ref()?.version_info(&w.settings.environment).ok()){
                            let rights=if image.admin_only {self.disk_permissions(&image,w.space).await?}else{None};
                            let can_maintain=if image.admin_only && rights.as_ref().is_some_and(|r|r.can_snapshot){
                               self.store()?.can_prepare_version(w.space,image.id,image.sha256.as_deref().ok_or_else(missing)?,owner).await.map_err(vm::fault)?
                            }else{false};
                            let (native_count,native_mib)=if rights.as_ref().is_some_and(|r|r.can_snapshot)
                                && let (Some(sid),Some(registry))=(binding.sandbox_id,hub.qemu.as_ref()){
                                registry.native_reservation(sid,owner).map_err(vm::fault)?
                            }else{(0,0)};
                            Some(json!({"title":image.spec.name,"os":image.spec.os,"managed":image.spec.managed,"restricted":image.admin_only,
                                "desktop_web":!image.spec.managed && hub.guest_web.get().is_some() && self.dev_permit(true,Network::Allowlist).is_ok(),
                                "desktop_tools":!image.spec.managed && hub.qemu.as_ref().is_some_and(|r|r.desktop_enabled()),
                                "native_count":native_count,"native_reserved_mib":native_mib,
                                "project_mib":w.settings.project_mib,"windows_memory":w.settings.memory,
                                "can_use":image.selectable(rights.is_some()),"can_maintain":can_maintain,"can_snapshot":rights.is_some_and(|r|r.can_snapshot),
                                "version_id":image.id,"image_version":image.image_version}))
                        }else{None};
                        Ok::<_,Fault>(json!({"binding":binding,"space":w.space,"vm":vm,"settings":w.settings,"settings_revision":w.settings_revision,"extra_hosts":w.extra_hosts,
                            "ready":w.ready,"warm_pool":w.warm_pool,"saved_at":w.saved_at,"version":w.version,"expires_at":w.expires_at,
                            "workspace_mib":w.workspace_mib,"retained_workspace_mib":w.retained_workspace_mib}))
                    }).buffered(4).try_collect::<Vec<_>>().await?;
                let used = hub.archive_usage(owner).await?;
                use goldenhoop_protocol::capacity::{MIB, Metric, limit};
                let store = self.store()?;
                let b = store.budget().await.map_err(|_| internal())?;
                let c = b.effective(owner, "");
                let projects = goldenhoop_store::capacity::projects(
                    &mut *store
                        .development_catalog()
                        .map_err(|_| internal())?
                        .acquire()
                        .await?,
                )
                .await
                .map_err(|_| internal())?;
                let left = projects.left(&b, owner, "");
                let legacy = goldenhoop_store::WORKSPACE_ARCHIVE_BUDGET as u64;
                let mut view = json!({"items":items,"server_now":chrono::Utc::now(),"archive_bytes":used,"max_archive_bytes":MAX_ARCHIVE,"history":limit(&c,Metric::Versions,3),
                    "archive_remaining_bytes":left.get(&Metric::ArchiveMib).map(|v|v*MIB),
                    "archive_limit_bytes":limit(&c,Metric::ArchiveMib,legacy/MIB)*MIB});
                if current_only {
                    let (boxes, desktops) =
                        store.current_workbench().await.map_err(|_| internal())?;
                    let members = self.member_inventory(hub).await?;
                    view["current"] =
                        json!({"sandboxes":boxes,"desktops":desktops,"members":members});
                }
                Ok(Json(view).into_response())
            }
            (&Method::GET, ["v1", "sandboxes", id, "binding"]) => {
                let w = hub
                    .read(owner, Uuid::parse_str(id).map_err(|_| invalid())?)
                    .await?;
                Ok(Json(self.resolve_binding(hub, &w).await?).into_response())
            }
            (&Method::PUT, ["v1", "sandboxes", id, "variables"]) => {
                let id = Uuid::parse_str(id).map_err(|_| invalid())?;
                let change: goldenhoop_protocol::SandboxVariables =
                    presets::json_body(req, 128 * 1024).await?;
                let _lock = hub
                    .workspace_lock(id)?
                    .try_lock_owned()
                    .map_err(|_| Fault::conflict("Sandbox busy. Wait for the pending operation"))?;
                let mut w = hub.read(owner, id).await?;
                self.dev_permit(true, w.settings.network)?;
                let target = self.resolve_binding(hub, &w).await?;
                if change.generation != target.generation || change.sandbox_id != target.sandbox_id
                {
                    return Err(Fault::conflict(
                        "Sandbox generation changed. Refresh before acting",
                    ));
                }
                let update = json!({"variables":change.variables,"expected_revision":change.expected_revision,
                    "sandbox_id":w.sandbox,"connections":change.connections});
                let _ = hub.change_variables(&mut w, update).await?;
                Ok(Json(json!({"id":id,"settings_revision":w.settings_revision,"variables":w.settings.variables,
                    "connections":w.settings.connections,"generation":target.generation,"sandbox_id":target.sandbox_id})).into_response())
            }
            (&Method::POST, ["v1", "sandboxes", id, "renew"]) => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Renewal {
                    sandbox_id: Uuid,
                    generation: u64,
                    expires_at: chrono::DateTime<chrono::Utc>,
                    seconds: u64,
                }
                self.dev_permit(true, Network::Offline)?;
                if req.uri().query().is_some() || self.caller.is_some() && self.principal.is_none()
                {
                    return Err(Fault(FORBIDDEN, "Use your own browser account for renewal"));
                }
                let project = Uuid::parse_str(id).map_err(|_| invalid())?;
                let data: Renewal = presets::json_body(req, 1024).await?;
                let _guard = hub
                    .workspace_lock(project)?
                    .try_lock_owned()
                    .map_err(|_| Fault::conflict("Sandbox busy"))?;
                let w = hub.read(owner, project).await?;
                self.dev_permit(true, w.settings.network)?;
                if w.sandbox != Some(data.sandbox_id)
                    || w.generation != data.generation
                    || !w.settings.vm()
                    || !w.ready
                {
                    return Err(Fault::conflict("Running desktop or deadline changed"));
                }
                let image = self.workspace_image(hub, &w.settings, w.space).await?;
                let store = self.store()?;
                let runtime = store
                    .runtime_profiles()
                    .await
                    .map_err(|_| internal())?
                    .into_iter()
                    .find(|p| p.id == image.profile() && p.availability == Availability::Available)
                    .ok_or(Fault(UNAVAILABLE, "Runtime is not ready"))?;
                let expires = store
                    .renew_vm(
                        &w.charge_scope(),
                        data.sandbox_id,
                        w.generation,
                        data.expires_at,
                        data.seconds,
                        runtime.max_ttl_seconds,
                    )
                    .await
                    .map_err(|e| match e.code {
                        goldenhoop_protocol::ErrorCode::Conflict => {
                            Fault::conflict("Running desktop or deadline changed")
                        }
                        goldenhoop_protocol::ErrorCode::QuotaExceeded => Fault(
                            StatusCode::TOO_MANY_REQUESTS,
                            "Maximum run lifetime reached",
                        ),
                        _ => vm::fault(e),
                    })?;
                Ok(Json(json!({"id":w.id,"generation":w.generation,"sandbox_id":w.sandbox,"expires_at":expires})).into_response())
            }
            (&Method::POST, ["v1", "sandboxes", id, "lifecycle"]) => {
                let id = Uuid::parse_str(id).map_err(|_| invalid())?;
                if req
                    .headers()
                    .get(header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .is_none_or(|s| s.split(';').next() != Some("application/json"))
                {
                    return Err(invalid());
                }
                let data = axum::body::to_bytes(req.into_body(), 8192)
                    .await
                    .map_err(|_| invalid())?;
                let change: Action = serde_json::from_slice(&data).map_err(|_| invalid())?;
                let _lock = hub
                    .workspace_lock(id)?
                    .try_lock_owned()
                    .map_err(|_| Fault::conflict("Sandbox busy. Wait for the pending operation"))?;
                let w = hub.read(owner, id).await?;
                self.apply_workspace_action(config, limit, hub, w, change)
                    .await
            }
            _ => Err(missing()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_an_exact_stopped_vm_can_complete_an_interrupted_close() {
        let mut w = Workspace::from_launch(
            Uuid::new_v4(),
            LaunchSandbox {
                name: "disk".into(),
                environment: goldenhoop_protocol::qemu::environment(Uuid::new_v4()),
                persistence: Keep::Machine,
                desktop: true,
                ..Default::default()
            },
        )
        .unwrap();
        w.generation = 1;
        w.sandbox = Some(Uuid::new_v4());
        let mut b = w.binding("stopped");
        b.sandbox_id = None;
        let mut action: Action =
            serde_json::from_value(json!({"action":"close","generation":1,"sandbox_id":w.sandbox}))
                .unwrap();
        assert!(completed_stop(&w, &b, &action));
        action.generation = 2;
        assert!(!completed_stop(&w, &b, &action));
        action.generation = 1;
        action.sandbox_id = Some(Uuid::new_v4());
        assert!(!completed_stop(&w, &b, &action));
        action.sandbox_id = w.sandbox;
        action.action = "save".into();
        assert!(!completed_stop(&w, &b, &action));
        w.settings.machine = false;
        w.settings.temporary = true;
        b.state = "terminated".into();
        action.action = "terminate".into();
        assert!(!completed_stop(&w, &b, &action));
        action.discard_unsaved = true;
        assert!(completed_stop(&w, &b, &action));
    }

    #[test]
    fn image_settings_only_fill_missing_resources() {
        let mut req = LaunchSandbox {
            cpu_millis: Some(3000),
            ..Default::default()
        };
        let defaults = goldenhoop_control::qemu::BootDefaults {
            cpu_millis: 2000,
            memory_mib: 2048,
        };
        image_defaults(&mut req, defaults);
        assert_eq!((req.cpu_millis, req.memory_mib), (Some(3000), Some(2048)));
        req.cpu_millis = None;
        req.memory_mib = Some(1024);
        image_defaults(&mut req, defaults);
        assert_eq!((req.cpu_millis, req.memory_mib), (Some(2000), Some(1024)));
    }

    #[test]
    fn reject_unapproved_combinations_before_allocating() {
        let owner = Uuid::new_v4();
        for raw in [
            json!({"environment":"python","persistence":"memory","desktop":true}),
            json!({"environment":"base","persistence":"memory","desktop":true,"network":"public"}),
            json!({"environment":"python","resolution":"1280x720"}),
            json!({"environment":"python","allow_hosts":["example.org"]}),
            json!({"environment":"python","network":"allowlist","allow_hosts":["localhost"]}),
            json!({"environment":"rust","workspace_mib":99999}),
        ] {
            let req: LaunchSandbox = serde_json::from_value(raw).unwrap();
            assert!(Workspace::from_launch(owner, req).is_err());
        }
        let input: LaunchSandbox = serde_json::from_value(
            json!({"environment":"base","persistence":"memory","desktop":true}),
        )
        .unwrap();
        let w = Workspace::from_launch(owner, input).unwrap();
        w.settings.check(&["base".into()]).unwrap();
        assert!(w.settings.memory);
        assert_eq!(w.settings.ttl_seconds, 1200);
        assert_eq!(w.settings.memory_mib, 512);
    }

    #[tokio::test]
    async fn defaults_apply_to_future_jobs_and_never_replace_explicit_values() {
        let owner = Uuid::new_v4();
        let group = Unified {
            id: owner,
            auth: BearerAuth::new(&owner.to_string()).unwrap(),
            members: Vec::new(),
            kubernetes_only: true,
            routing: None,
            caller: None,
            principal: None,
            browser_web: None,
        };
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("test.db");
        std::fs::write(&path, []).unwrap();
        let hub = Hub::start(&path, owner, Ipv4Addr::LOCALHOST).await.unwrap();
        let input: LaunchSandbox = serde_json::from_value(json!({
            "environment":"python","persistence":"files",
            "variables":{"RUST_LOG":"debug","NODE_ENV":"test"},
            "template_variables":{"RUST_LOG":"info","REGION":"east"}
        }))
        .unwrap();
        let mut w = Workspace::from_launch(owner, input).unwrap();
        w.settings.check(&["python".into()]).unwrap();
        w.sandbox = Some(Uuid::new_v4());
        hub.insert(&w).await.unwrap();
        hub.update(&w).await.unwrap();
        let sid = w.sandbox.unwrap();
        for kind in ["sessions", "commands", "jobs"] {
            let mut cmd = CommandSpec::new(["true"]);
            cmd.env.insert("NODE_ENV".into(), "development".into());
            group
                .configure_command(&hub, &w, sid, &mut cmd, kind)
                .unwrap();
            assert_eq!(cmd.cwd, "/workspace/project");
            assert_eq!(cmd.env["REGION"], "east");
            assert_eq!(cmd.env["RUST_LOG"], "debug");
            assert_eq!(cmd.env["NODE_ENV"], "development");
        }
        let change =
            json!({"sandbox_id":sid,"expected_revision":0,"variables":{"RUST_LOG":"warn"}});
        let _ = hub.change_variables(&mut w, change.clone()).await.unwrap();
        assert!(hub.change_variables(&mut w, change).await.is_err());
        assert!(
            hub.change_variables(
                &mut w,
                json!({"sandbox_id":sid,"expected_revision":1,"variables":{"API_KEY":"private"}})
            )
            .await
            .is_err()
        );
        let stored = hub.attached(sid).await.unwrap().unwrap();
        assert_eq!(stored.settings_revision, 1);
        assert_eq!(stored.settings.variables["RUST_LOG"], "warn");
        assert!(!stored.settings.variables.contains_key("API_KEY"));
        hub.db.close().await;
    }
}
