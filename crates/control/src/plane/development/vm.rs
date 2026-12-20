//! Map a published QEMU version into the normal sandbox lifecycle. A logical
//! project remains stable when its VMI and physical sandbox change.
use super::*;
use goldenhoop_protocol::{ApiError, CreateSandbox, ErrorCode, qemu as model};

pub(super) fn fault(e: ApiError) -> Fault {
    match e.code {
        ErrorCode::NotFound => missing(),
        ErrorCode::InvalidRequest => invalid(),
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
    fn approved_vm(&self, s: &Settings, admin: bool) -> Result<model::Image, Fault> {
        let provider = self.qemu.as_ref().ok_or_else(missing)?;
        let image = provider.selected(&s.environment, admin).map_err(fault)?;
        if image.admin_only && (s.prefer_warm || s.machine || !s.temporary || !admin) {
            return Err(Fault(
                FORBIDDEN,
                "Private reviews require a new temporary desktop",
            ));
        }
        if s.memory
            || !s.cpu_millis.is_multiple_of(1000)
            || !s.connections.is_empty()
            || (s.machine && (!provider.clones_enabled() || s.temporary || s.prefer_warm))
            || (!image.spec.managed
                && (!s.temporary && !s.machine
                    || s.display.is_none()
                    || !s.startup.is_empty()
                    || s.network != Network::Offline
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
    pub(super) fn check_environment(&self, hub: &Hub, s: &Settings) -> Result<(), Fault> {
        if s.vm() {
            hub.approved_vm(s, self.caller.is_none())?;
            return s.check(std::slice::from_ref(&s.environment));
        }
        if s.machine {
            return Err(invalid());
        }
        s.check(&self.dev_envs()?)
    }
    pub(super) async fn open_vm(&self, hub: &Hub, w: &mut Workspace) -> Result<(), Fault> {
        let image = hub.approved_vm(&w.settings, self.caller.is_none() && w.owner == self.id)?;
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
            spec.resources.cpu_millis = w.settings.cpu_millis;
            spec.resources.memory_bytes = w.settings.memory_mib << 20;
            spec.ttl_seconds = w.settings.ttl_seconds;
            if w.settings.machine {
                hub.qemu
                    .as_ref()
                    .ok_or_else(missing)?
                    .reserve_system(w.id, w.lease, image.id, &mut spec)
                    .map_err(fault)?;
            }
            let created: SandboxCreated = member
                .submit("/v1/sandboxes", &format!("dev-{}-{}", w.id, w.lease), &spec)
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
