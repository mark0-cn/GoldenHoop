//! Native desktops use the scheduled KVM backend and generation-bound RFB
//! tickets. Development images expose RFB only on the original Pod loopback.
//! Both paths require the same authenticated viewer and live grant.
use super::*;
use goldenhoop_protocol::{
    Capability, CreateSandbox, Execution, ExecutionState, Session, WorkspaceDesktop,
};
use tokio::time::{Instant, sleep};

pub(super) const DISPLAY_PORT: u16 = 5900;
const MEMORY: &str = "local-firecracker";
const HELPER: &str = "/usr/local/bin/goldenhoop-desktop";
// This pinned image starts a pristine probe editor. Touch it only during
// first enrollment, before an untrusted command or viewer has access.
const PROBE_IMAGE: &str = "sha256:8b08ed14c67b290f2dc83d4c1a24affa61feb9815cf3bb6269874cbb468cb6b3";
const FIRST_VIEW: &str = include_str!("../../api/desktop_first_view.sh");

impl Unified {
    pub(super) fn check_display(&self, config: &Config, s: &Settings) -> Result<(), Fault> {
        if s.memory && s.display.is_none() {
            return Err(invalid());
        }
        if let Some(display) = s.display.as_deref() {
            if !matches!(display, "1024x768" | "1280x720" | "1600x900") {
                return Err(invalid());
            }
            if !s.memory
                && !s.vm()
                && !config
                    .dev
                    .as_ref()
                    .is_some_and(|h| h.displays.contains(&s.environment))
            {
                return Err(Fault(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "This environment has no verified desktop image",
                ));
            }
        }
        Ok(())
    }

    /// A successful start also requires a live RFB handshake at the native worker.
    pub(super) async fn provision_memory(&self, hub: &Hub, w: &mut Workspace) -> Result<(), Fault> {
        if w.sandbox.is_none() && w.settings.prefer_warm {
            self.try_warm(hub, w).await?;
        }
        let member = self.dev_member()?;
        let s = &w.settings;
        let size = s.display.as_deref().ok_or_else(invalid)?;
        let image = member.images.get(MEMORY).ok_or_else(missing)?;
        let sid = if let Some(id) = w.sandbox {
            id
        } else {
            let mut request = CreateSandbox::new(MEMORY, image);
            request.ttl_seconds = s.ttl_seconds;
            request.resources.cpu_millis = s.cpu_millis;
            request.resources.memory_bytes = s.memory_mib << 20;
            request.resources.pids = 256;
            request.required_capabilities = [
                Capability::Commands,
                Capability::Files,
                Capability::MemorySnapshot,
                Capability::NetworkIsolation,
            ]
            .into();
            request.metadata.insert("desktop.size".into(), size.into());
            request
                .metadata
                .insert("display_name".into(), s.name.clone());
            if s.idle_seconds > 0 || s.retention_seconds > 0 {
                request
                    .metadata
                    .insert("desktop.policy".into(), "v1".into());
                for (key, v) in [
                    ("desktop.idle_seconds", s.idle_seconds),
                    ("desktop.retention_seconds", s.retention_seconds),
                ] {
                    if v > 0 {
                        request.metadata.insert(key.into(), v.to_string());
                    }
                }
            }
            let created: SandboxCreated = member
                .submit_scoped(
                    Some(w),
                    "/v1/sandboxes",
                    &format!("cloud-{}-{}", w.id, w.lease),
                    &request,
                )
                .await?;
            if created.sandbox.profile != MEMORY
                || &created.sandbox.image != image
                || created.operation.resource_id != created.sandbox.id
            {
                return Err(internal());
            }
            w.sandbox = Some(created.sandbox.id);
            w.generation = 1;
            w.expires_at = Some(created.sandbox.expires_at.to_rfc3339());
            hub.update(w).await?;
            created.sandbox.id
        };
        checkpoint::running(member, sid).await?;
        self.ensure_display(hub, w, sid).await?;
        if !w.settings.startup.is_empty() {
            w.startup_execution = Some(self.start_user_command(hub, w, sid).await?);
        }
        w.ready = true;
        hub.update(w).await
    }

    pub(super) async fn ensure_display(
        &self,
        hub: &Hub,
        w: &mut Workspace,
        sid: Uuid,
    ) -> Result<(), Fault> {
        let member = self.dev_member()?;
        let resolution = w.settings.display.as_deref().ok_or_else(invalid)?;
        if w.settings.vm() {
            let target: WorkspaceDesktop = member
                .exchange(Method::POST, &format!("/v1/sandboxes/{sid}/desktop"), None)
                .await?;
            if target.sandbox_id != sid
                || target.workspace_id != sid
                || target.generation.get() != 1
            {
                return Err(internal());
            }
            return Ok(());
        }
        let memory = w.settings.memory;
        let id = if let Some(id) = w.display_execution {
            id
        } else {
            let key = format!("display-{}-{}", w.id, w.lease);
            let mut spec = CommandSpec::new([HELPER, "serve", "--size", resolution]);
            spec.timeout_seconds = w
                .settings
                .ttl_seconds
                .saturating_sub(if memory { 60 } else { 30 })
                .max(1);
            self.configure_command(hub, w, sid, &mut spec, "commands")?;
            if !memory {
                // XFCE runs under an independent session UID with a private umask.
                // Its font and session state cannot be read by the project archiver.
                // Keep it in the lifetime of this display, away from dependency caches.
                spec.env.insert(
                    "XDG_CACHE_HOME".into(),
                    "/tmp/goldenhoop-desktop/.cache".into(),
                );
                spec.cwd = settings::project_dir();
            }
            let exec: Execution = if memory {
                member
                    .submit(&format!("/v1/sandboxes/{sid}/commands"), &key, &spec)
                    .await?
            } else {
                let session: Session = member
                    .submit(
                        &format!("/v1/sandboxes/{sid}/sessions"),
                        &key,
                        &json!({"command":spec}),
                    )
                    .await?;
                session.execution
            };
            if exec.sandbox_id != sid {
                return Err(internal());
            }
            w.display_execution = Some(exec.id);
            exec.id
        };
        let deadline = Instant::now() + Duration::from_secs(90);
        let mut first_view = memory
            && w.generation == 1
            && !w.ready
            && w.startup_execution.is_none()
            && member.images.get(MEMORY).is_some_and(|v| v == PROBE_IMAGE);
        loop {
            let execution: Execution = member
                .exchange(Method::GET, &format!("/v1/executions/{id}"), None)
                .await?;
            if execution.sandbox_id != sid || execution.id != id || execution.state.is_terminal() {
                return Err(Fault::conflict(
                    "Display service stopped. Inspect its output before retrying",
                ));
            }
            if execution.state == ExecutionState::Running {
                if first_view {
                    checkpoint::execute(member, sid, FIRST_VIEW, &[]).await?;
                    first_view = false;
                }
                if !memory {
                    let ports: Result<PreviewResponse, _> = member
                        .exchange(
                            Method::POST,
                            &format!("/v1/sandboxes/{sid}/preview"),
                            Some(
                                serde_json::to_vec(&PreviewRequest::Ports)
                                    .map_err(|_| invalid())?,
                            ),
                        )
                        .await;
                    if let Err(status) = ports.as_ref()
                        && !matches!(*status, UNAVAILABLE | CONFLICT)
                    {
                        return Err((*status).into());
                    }
                    if !matches!(ports,Ok(PreviewResponse::Ports{ports}) if ports.contains(&DISPLAY_PORT))
                    {
                        if Instant::now() >= deadline {
                            return Err(Fault::conflict(
                                "Graphical session has not opened its display",
                            ));
                        }
                        sleep(Duration::from_millis(650)).await;
                        continue;
                    }
                    let image = if w.settings.environment == "base" {
                        member.images.get("kubernetes-gvisor")
                    } else {
                        member.catalog.get(&w.settings.environment)
                    }
                    .ok_or_else(missing)?;
                    self.store()?
                        .bind_display_session(sid, id, image)
                        .await
                        .map_err(|_| {
                            Fault::conflict("Graphical session identity could not be verified")
                        })?;
                }
                {
                    let reply: Result<WorkspaceDesktop, _> = member
                        .exchange(Method::POST, &format!("/v1/sandboxes/{sid}/desktop"), None)
                        .await;
                    match reply {
                        Ok(link)
                            if link.workspace_id == sid
                                && link.sandbox_id == sid
                                && link.generation.get() == 1 =>
                        {
                            return Ok(());
                        }
                        Ok(_) => return Err(internal()),
                        Err(UNAVAILABLE | CONFLICT) => (),
                        Err(s) => return Err(s.into()),
                    }
                }
            }
            if Instant::now() >= deadline {
                return Err(Fault(
                    UNAVAILABLE,
                    "Waiting for the graphical session. Retry the same sandbox",
                ));
            }
            sleep(Duration::from_millis(700)).await;
        }
    }
}
impl Member {
    pub(super) async fn submit<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        key: &str,
        value: &impl Serialize,
    ) -> Result<T, Fault> {
        self.submit_scoped(None, path, key, value).await
    }
    pub(super) async fn submit_scoped<T: serde::de::DeserializeOwned>(
        &self,
        workspace: Option<&Workspace>,
        path: &str,
        key: &str,
        value: &impl Serialize,
    ) -> Result<T, Fault> {
        let mut req = self.request(Method::POST, path)?;
        if let Some(w) = workspace
            && self.direct.is_some()
        {
            req.extensions_mut().insert(w.charge_scope());
        }
        req.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        req.headers_mut().insert(
            "idempotency-key",
            HeaderValue::from_str(key).map_err(|_| invalid())?,
        );
        *req.body_mut() = Body::from(serde_json::to_vec(value).map_err(|_| invalid())?);
        let res = if self.direct.is_some() {
            self.direct_request(req).await?
        } else {
            let mut sender = open(self.port).await?;
            self.authorize(&mut sender, req.headers_mut()).await?;
            response(&mut sender, req).await?.map(Body::new)
        };
        if !res.status().is_success() {
            return Err(res.status().into());
        }
        let body = axum::body::to_bytes(res.into_body(), MAX_JSON)
            .await
            .map_err(|_| internal())?;
        serde_json::from_slice(&body).map_err(|_| internal())
    }
}
