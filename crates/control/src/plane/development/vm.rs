//! Map a published QEMU version into the normal sandbox lifecycle. A logical
//! project remains stable when its VMI and physical sandbox change.
use super::*;
use goldenhoop_protocol::{ApiError, CreateSandbox, ErrorCode, qemu as model};

pub(super) fn fault(e: ApiError) -> Fault {
    match e.code {
        ErrorCode::NotFound => missing(),
        ErrorCode::InvalidRequest => invalid(),
        ErrorCode::Forbidden => Fault(
            FORBIDDEN,
            "This version is no longer assigned to your account",
        ),
        ErrorCode::QuotaExceeded => {
            let msg = if e.message.contains("Native snapshot storage") {
                "Native snapshot storage budget reached"
            } else if e.message.contains("working_disks") {
                "Working disk limit reached"
            } else if e.message.contains("snapshots") {
                "Disk snapshot limit reached"
            } else if e.message.contains("copies") || e.message.contains("disabled by policy") {
                "Disk copies disabled by policy"
            } else if e.message.contains("disk_mib") {
                "Disk storage budget reached"
            } else if e.message.contains("free space") {
                "Insufficient free space for an independent disk"
            } else {
                "Resource limit reached"
            };
            Fault(StatusCode::TOO_MANY_REQUESTS, msg)
        }
        ErrorCode::Conflict if e.message.contains("Restore point is busy") => {
            Fault::conflict("Wait for the restore to finish")
        }
        ErrorCode::Conflict if e.message.contains("offline disk task") => {
            Fault::conflict("Disk task in progress")
        }
        ErrorCode::Conflict
            if e.message.contains("attached") || e.message.contains("release the working disk") =>
        {
            Fault::conflict("Wait for the disk to detach")
        }
        ErrorCode::Conflict => {
            Fault::conflict("VM or image identity changed. Refresh before continuing")
        }
        _ => Fault(
            UNAVAILABLE,
            "QEMU provider unavailable. Check the KVM worker and disk storage",
        ),
    }
}
impl Settings {
    pub(super) fn vm(&self) -> bool {
        model::version(&self.environment).is_some()
    }
}
impl Hub {
    pub(super) fn vm_image(&self, s: &Settings) -> Result<model::Image, Fault> {
        self.approved_vm(s, false)
    }
    pub(super) fn approved_vm(&self, s: &Settings, admin: bool) -> Result<model::Image, Fault> {
        let provider = self.qemu.as_ref().ok_or_else(missing)?;
        let image = provider.selected(&s.environment, admin).map_err(fault)?;
        let extra = s.memory || s.project_mib.is_some();
        if image.admin_only && (s.prefer_warm || !extra && s.machine == s.temporary || !admin) {
            return Err(Fault(
                FORBIDDEN,
                "Assigned disks cannot join a prewarm pool",
            ));
        }
        if extra
            && (!provider.windows_layers()
                || image.spec.managed
                || image.spec.os != model::Guest::Windows
                || s.machine
                || s.temporary
                || s.prefer_warm
                || s.memory
                    && (!provider.native_enabled()
                        || s.project_mib.is_some()
                        || s.idle_seconds != 0
                        || s.retention_seconds != 0)
                || s.project_mib.is_some_and(|m| !(256..2097152).contains(&m)))
            || !s.cpu_millis.is_multiple_of(1000)
            || !s.connections.is_empty()
            || (s.machine
                && (!(if image.admin_only {
                    provider.copies_enabled()
                } else {
                    provider.clones_enabled()
                }) || s.temporary
                    || s.prefer_warm))
            || (!image.spec.managed
                && (!s.temporary && !s.machine && !extra
                    || s.display.is_none()
                    || !s.startup.is_empty()
                    || (s.network != Network::Offline
                        && (!provider.web_configured() || s.prefer_warm))
                    || !s.variables.is_empty()
                    || !s.template_variables.is_empty()))
        {
            return Err(Fault(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Check disk retention, console mode, network and guest capabilities",
            ));
        }
        Ok(image)
    }
}
impl Unified {
    pub(super) async fn disk_permissions(
        &self,
        image: &model::Image,
        space: Option<Uuid>,
    ) -> Result<Option<goldenhoop_store::DiskGrant>, Fault> {
        if self.caller.is_none() && space.is_none() {
            return Ok(Some(goldenhoop_store::DiskGrant {
                user_id: self.id,
                can_use: true,
                can_snapshot: true,
            }));
        }
        // Only the browser login path binds a stable principal to an enumerated
        // resource scope. A service API key cannot impersonate a recipient.
        if let Some(team) = space
            && self.caller.is_none()
        {
            let db = self.store()?.development_catalog().map_err(fault)?;
            let mask = goldenhoop_store::team::image_rights(
                &mut *db.acquire().await?,
                team,
                self.id,
                image.id,
                image.sha256.as_deref().ok_or_else(missing)?,
            )
            .await
            .map_err(fault)?;
            return Ok((mask & goldenhoop_store::team::USE != 0).then_some(
                goldenhoop_store::DiskGrant {
                    user_id: self.id,
                    can_use: true,
                    can_snapshot: mask & goldenhoop_store::team::SNAPSHOT != 0,
                },
            ));
        }
        let Some(owner) = self.principal.filter(|_| {
            self.caller
                .as_ref()
                .is_some_and(|k| matches!(k.resources, KeyResources::Sandboxes(_)))
        }) else {
            return Ok(None);
        };
        self.store()?
            .project_disk_grant(
                space,
                image.id,
                image.sha256.as_deref().ok_or_else(missing)?,
                owner,
            )
            .await
            .map_err(fault)
    }
    pub(super) async fn workspace_image(
        &self,
        hub: &Hub,
        s: &Settings,
        space: Option<Uuid>,
    ) -> Result<model::Image, Fault> {
        let image = hub.approved_vm(s, true)?;
        if image.admin_only {
            let grant = self
                .disk_permissions(&image, space)
                .await?
                .ok_or_else(missing)?;
            if !grant.can_use || s.memory && !grant.can_snapshot {
                return Err(missing());
            }
        }
        if !image.spec.managed && s.network != Network::Offline {
            self.dev_permit(true, s.network)?;
            if !hub.guest_web_ready().await {
                return Err(Fault(
                    UNAVAILABLE,
                    "Desktop web gateway or isolation policy unavailable",
                ));
            }
        }
        Ok(image)
    }
    pub(super) async fn check_environment(
        &self,
        hub: &Hub,
        s: &Settings,
        space: Option<Uuid>,
    ) -> Result<(), Fault> {
        if s.vm() {
            let image = self.workspace_image(hub, s, space).await?;
            if image.admin_only && s.machine {
                return Err(Fault(
                    FORBIDDEN,
                    "Create a private working disk from the selected version first",
                ));
            }
            return s.check(std::slice::from_ref(&s.environment));
        }
        if s.machine || s.project_mib.is_some() {
            return Err(invalid());
        }
        s.check(&self.dev_envs()?)
    }
    pub(super) async fn open_vm(&self, hub: &Hub, w: &mut Workspace) -> Result<(), Fault> {
        if w.owner != self.dev_actor() {
            return Err(missing());
        }
        if w.pending_disk.is_some() {
            return Err(Fault::conflict("Disk request awaiting reconciliation"));
        }
        let image = self.workspace_image(hub, &w.settings, w.space).await?;
        let member = self.dev_member()?;
        if w.sandbox.is_none() && w.settings.prefer_warm {
            self.try_warm(hub, w).await?
        }
        let sid = if let Some(id) = w.sandbox {
            id
        } else {
            let mut spec = CreateSandbox::new(image.profile(), image.reference().map_err(fault)?);
            if image.admin_only {
                spec.metadata
                    .insert(model::ADMIN_TRIAL.into(), w.id.to_string());
            }
            if !image.spec.managed
                && (w.settings.network != Network::Offline
                    || w.settings.memory && w.retained_nic && w.generation > 0)
            {
                spec.metadata
                    .insert(model::WEB_WORKSPACE.into(), w.id.to_string());
            }
            spec.resources.cpu_millis = w.settings.cpu_millis;
            spec.resources.memory_bytes = w.settings.memory_mib << 20;
            spec.ttl_seconds = w.settings.ttl_seconds;
            if w.settings.memory || w.settings.project_mib.is_some() {
                use goldenhoop_control::qemu::{WindowsReservation, WindowsRetention};
                let registry = hub.qemu.as_ref().ok_or_else(missing)?;
                registry
                    .set_copy_budget(self.store()?.budget().await.map_err(fault)?)
                    .map_err(fault)?;
                registry
                    .reserve_windows(
                        WindowsReservation {
                            project: w.id,
                            actor: w.owner,
                            lease: w.lease,
                            mode: if w.settings.memory {
                                WindowsRetention::Memory
                            } else {
                                WindowsRetention::Project
                            },
                            size_mib: w.settings.project_mib,
                        },
                        &image,
                        &mut spec,
                    )
                    .map_err(fault)?;
            }
            if w.settings.machine {
                hub.qemu
                    .as_ref()
                    .ok_or_else(missing)?
                    .reserve_system(w.id, w.lease, image.id, &mut spec)
                    .map_err(fault)?;
            }
            let created: SandboxCreated = member
                .submit_scoped(
                    Some(w),
                    "/v1/sandboxes",
                    &format!("dev-{}-{}", w.id, w.lease),
                    &spec,
                )
                .await?;
            let b = created.sandbox;
            if b.profile != spec.profile
                || b.image != spec.image
                || b.resources != spec.resources
                || created.operation.resource_id != b.id
            {
                return Err(Fault::conflict(
                    "QEMU admission did not match the selected template",
                ));
            }
            w.sandbox = Some(b.id);
            w.generation = w.generation.checked_add(1).ok_or_else(invalid)?;
            w.expires_at = Some(b.expires_at.to_rfc3339());
            hub.update(w).await?;
            b.id
        };
        checkpoint::running(member, sid).await?;
        if image.spec.managed && !w.ready {
            let saved = if w.version > 0 && !w.settings.machine {
                Some(hub.archive(w).await?)
            } else {
                None
            };
            checkpoint::prepare_vm(member, sid, saved, w.lease).await?;
        }
        if w.settings.display.is_some() {
            // VMI Running can precede a usable RFB socket. Retry only
            // the idempotent enrollment on this same physical sandbox.
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(45);
            loop {
                match self.ensure_display(hub, w, sid).await {
                    Ok(()) => break,
                    Err(Fault(UNAVAILABLE | CONFLICT, _))
                        if tokio::time::Instant::now() < deadline =>
                    {
                        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                    }
                    Err(e) => return Err(e),
                }
            }
        }
        w.ready = true;
        hub.update(w).await?;
        if !w.settings.startup.is_empty() && w.startup_execution.is_none() {
            w.startup_execution = Some(self.start_user_command(hub, w, sid).await?);
            hub.update(w).await?;
        }
        Ok(())
    }
}
