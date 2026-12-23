//! Development sessions owned by the control API. Computation always goes through the
//! authenticated environment scheduler. No workspace code runs on the gateway.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use goldenhoop_protocol::{
    CommandSpec, KeyPermission, KeyResources, PreviewRequest, PreviewResponse, SandboxCreated,
};
use sha2::{Digest, Sha256};
mod agents;
mod catalog;
mod checkpoint;
mod connections;
mod desktop_tools;
mod disks;
pub(super) use disks::reconcile_disks;
mod display;
mod launch;
mod network;
mod policy;
mod presets;
mod resize;
mod settings;
mod versions;
mod vm;
mod vm_web;
pub(in crate::plane) use vm_web::start_vm_web;
mod warm;
pub(in crate::plane) mod workflow;
pub(crate) use catalog::Hub;
use catalog::MAX_ARCHIVE;
const CONFLICT: StatusCode = StatusCode::CONFLICT;
#[derive(Debug)]
pub(super) struct Fault(StatusCode, &'static str);
impl Fault {
    fn conflict(msg: &'static str) -> Self {
        Self(CONFLICT, msg)
    }
}
impl From<StatusCode> for Fault {
    fn from(v: StatusCode) -> Self {
        Self(v, "Workspace service rejected the operation")
    }
}
impl From<sqlx::Error> for Fault {
    fn from(_: sqlx::Error) -> Self {
        internal()
    }
}
impl IntoResponse for Fault {
    fn into_response(self) -> Response {
        use goldenhoop_protocol::{ApiError, ErrorCode};
        let code = match self.0 {
            StatusCode::CONFLICT => ErrorCode::Conflict,
            StatusCode::FORBIDDEN => ErrorCode::Forbidden,
            StatusCode::NOT_FOUND => ErrorCode::NotFound,
            StatusCode::PAYLOAD_TOO_LARGE | StatusCode::TOO_MANY_REQUESTS => {
                ErrorCode::QuotaExceeded
            }
            s if s.is_server_error() => ErrorCode::BackendUnavailable,
            _ => ErrorCode::InvalidRequest,
        };
        (self.0, Json(ApiError::new(code, self.1))).into_response()
    }
}
fn internal() -> Fault {
    Fault(UNAVAILABLE, "Workspace store unavailable")
}
fn invalid() -> Fault {
    Fault(StatusCode::BAD_REQUEST, "Invalid workspace request")
}
fn missing() -> Fault {
    Fault(StatusCode::NOT_FOUND, "Workspace or revision not found")
}
fn too_large() -> Fault {
    Fault(
        StatusCode::PAYLOAD_TOO_LARGE,
        "Workspace archive or storage budget exceeded",
    )
}
fn digest(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}
pub(super) use goldenhoop_protocol::WorkspaceNetwork as Network;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Settings {
    name: String,
    environment: String,
    #[serde(default)]
    network: Network,
    #[serde(default = "lifetime")]
    ttl_seconds: u64,
    #[serde(default = "cpu")]
    cpu_millis: u32,
    #[serde(default = "memory")]
    memory_mib: u64,
    #[serde(default)]
    variables: BTreeMap<String, String>,
    #[serde(default)]
    connections: BTreeMap<String, Uuid>,
    #[serde(default)]
    template_variables: BTreeMap<String, String>,
    #[serde(default = "settings::project_dir")]
    working_directory: String,
    #[serde(default)]
    startup: String,
    #[serde(default)]
    temporary: bool,
    #[serde(default)]
    prefer_warm: bool,
    #[serde(default)]
    labels: BTreeMap<String, String>,
    #[serde(default)]
    display: Option<String>,
    #[serde(default)]
    memory: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    machine: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project_mib: Option<u32>,
    #[serde(default)]
    idle_seconds: u32,
    #[serde(default)]
    retention_seconds: u32,
}
fn lifetime() -> u64 {
    28800
}
fn cpu() -> u32 {
    2000
}
fn memory() -> u64 {
    2048
}
impl Settings {
    fn check(&self, envs: &[String]) -> Result<(), Fault> {
        if self.name.is_empty()
            || self.name.trim() != self.name
            || self.name.chars().count() > 60
            || self.name.chars().any(char::is_control)
            || !envs.contains(&self.environment)
            || !(120..=86400).contains(&self.ttl_seconds)
            || !(256..=goldenhoop_protocol::capacity::MAX_MEMORY_MIB).contains(&self.memory_mib)
            || !(250..=goldenhoop_protocol::capacity::MAX_CPU_MILLIS).contains(&self.cpu_millis)
            || !self.valid_defaults()
        {
            return Err(invalid());
        }
        Ok(())
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct Workspace {
    id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    space: Option<Uuid>,
    owner: Uuid,
    settings: Settings,
    version: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent_save: Option<(Uuid, Uuid, u64, i64, String)>,
    #[serde(default)]
    settings_revision: u64,
    #[serde(default)]
    startup_execution: Option<Uuid>,
    #[serde(default)]
    display_execution: Option<Uuid>,
    #[serde(default)]
    warm_checked: bool,
    #[serde(default)]
    warm_pool: Option<Uuid>,
    #[serde(default)]
    original_lease: Option<Uuid>,
    #[serde(default)]
    generation: u64,
    saved_at: Option<String>,
    #[serde(default)]
    extra_hosts: std::collections::BTreeSet<String>,
    #[serde(default)]
    network_revision: u64,
    // A suspended VMI must restore its original PCI topology even if the
    // owner disabled web access on an already attached interface.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    retained_nic: bool,
    sandbox: Option<Uuid>,
    lease: Uuid,
    ready: bool,
    #[serde(default)]
    workspace_mib: Option<u64>,
    #[serde(default)]
    retained_workspace_mib: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_disk: Option<goldenhoop_control::qemu::CopyOrder>,
    #[serde(default)]
    retiring: Option<Uuid>,
    expires_at: Option<String>,
}
impl Workspace {
    fn charge_scope(&self) -> goldenhoop_store::capacity::Scope {
        goldenhoop_store::capacity::Scope {
            owner: self.owner,
            project: self.id,
            template: goldenhoop_store::capacity::template_scope(
                &self.settings.environment,
                self.settings.memory,
            )
            .to_string(),
        }
    }
    fn new(owner: Uuid, settings: Settings) -> Self {
        Self {
            id: Uuid::new_v4(),
            owner,
            space: None,
            settings,
            version: 0,
            agent_save: None,
            settings_revision: 0,
            startup_execution: None,
            display_execution: None,
            warm_checked: false,
            warm_pool: None,
            original_lease: None,
            generation: 0,
            saved_at: None,
            extra_hosts: Default::default(),
            network_revision: 0,
            retained_nic: false,
            sandbox: None,
            lease: Uuid::new_v4(),
            ready: false,
            workspace_mib: None,
            retained_workspace_mib: None,
            pending_disk: None,
            retiring: None,
            expires_at: None,
        }
    }
    fn released(&mut self) {
        self.sandbox = None;
        self.startup_execution = None;
        self.display_execution = None;
        self.warm_pool = None;
        self.warm_checked = false;
        self.workspace_mib = None;
        self.ready = false;
        self.expires_at = None;
        self.lease = Uuid::new_v4();
    }
}
impl Unified {
    pub(super) fn dev_actor(&self) -> Uuid {
        self.principal
            .unwrap_or_else(|| self.caller.as_ref().map_or(self.id, |k| k.id))
    }
    pub(super) fn dev_permit(&self, edit: bool, net: Network) -> Result<(), Fault> {
        if self.caller.as_ref().is_some_and(|k| {
            // A verified browser identity can use only its own logical catalog.
            // Its runtime key remains restricted to the owner's active runs.
            (k.resources != KeyResources::All && self.principal.is_none())
                || !k.permissions.contains(&KeyPermission::Read)
                || (edit
                    && (!k.permissions.contains(&KeyPermission::Write)
                        || !k.permissions.contains(&KeyPermission::Execute)))
                || if let Some(web) = self.browser_web {
                    !accounts::permits(web, net)
                } else {
                    net != Network::Offline && !k.permissions.contains(&KeyPermission::Network)
                }
        }) {
            return Err(Fault(
                FORBIDDEN,
                "Insufficient workspace or network permissions",
            ));
        }
        Ok(())
    }
    pub(super) fn dev_member(&self) -> Result<&Member, Fault> {
        self.member(self.pick(self.catalog_profile())?)
            .ok_or_else(missing)
    }
    fn dev_envs(&self) -> Result<Vec<String>, Fault> {
        let member = self.dev_member()?;
        let mut result: Vec<_> = member.catalog.keys().cloned().collect();
        if member.direct.is_some() && member.images.contains_key(self.catalog_profile()) {
            result.insert(0, "base".into());
        }
        Ok(result)
    }
    pub(super) async fn dev_route(
        &self,
        config: &Config,
        req: Request<Body>,
        limit: Arc<Semaphore>,
        rest: &[&str],
    ) -> Result<Response, Fault> {
        let hub = config.dev.as_ref().ok_or_else(missing)?;
        let owner = self.dev_actor();
        let method = req.method().clone();
        self.dev_permit(method != Method::GET, Network::Offline)?;
        let body = if method == Method::POST || method == Method::PUT {
            if req
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_none_or(|s| s.split(';').next() != Some("application/json"))
            {
                return Err(invalid());
            }
            let b = axum::body::to_bytes(req.into_body(), 65536)
                .await
                .map_err(|_| invalid())?;
            serde_json::from_slice(&b).map_err(|_| invalid())?
        } else {
            Value::Null
        };
        let envs = self.dev_envs()?;
        if rest.is_empty() {
            return match method {
                Method::GET => {
                    let mut items = hub.list(owner).await?;
                    let defaults = hub.defaults.borrow().clone();
                    items.retain(|w| !w.settings.memory);
                    for w in items.iter_mut().filter(|w| w.sandbox.is_some()) {
                        if let Some(sid) = w.sandbox
                            && let Ok(row) = self
                                .dev_member()?
                                .get(&format!("/v1/sandboxes/{sid}"))
                                .await
                            && row["cleanup"] == "complete"
                        {
                            w.released();
                        }
                    }
                    let history = if let Some(store) = &hub.registry {
                        let budget = store.budget().await.map_err(|_| internal())?;
                        goldenhoop_protocol::capacity::limit(
                            &budget.effective(owner, ""),
                            goldenhoop_protocol::capacity::Metric::Versions,
                            3,
                        )
                    } else {
                        3
                    };
                    Ok(Json(json!({"items":items,"environments":envs,"can_edit":self.dev_permit(true,Network::Offline).is_ok(),
 "can_network":self.dev_permit(true,Network::Allowlist).is_ok(),"can_public":self.dev_permit(true,Network::Public).is_ok(),"allowlist":defaults.domains,"source_groups":defaults.groups(),
 "max_archive_bytes":MAX_ARCHIVE,"history":history,"resource_policy":hub.registry.is_some()})).into_response())
                }
                Method::POST => {
                    let settings: Settings = serde_json::from_value(body).map_err(|_| invalid())?;
                    self.check_environment(hub, &settings, None).await?;
                    if settings.memory {
                        return Err(invalid());
                    }
                    self.check_display(config, &settings)?;
                    self.dev_permit(true, settings.network)?;
                    hub.check_connections(owner, &settings).await?;
                    Ok((
                        StatusCode::CREATED,
                        Json(hub.insert(&Workspace::new(owner, settings)).await?),
                    )
                        .into_response())
                }
                _ => Err(invalid()),
            };
        }
        let id = Uuid::parse_str(rest[0]).map_err(|_| invalid())?;
        let _lock = hub
            .workspace_lock(id)?
            .try_lock_owned()
            .map_err(|_| Fault::conflict("Workspace busy. Wait for the pending operation"))?;
        let mut w = hub.read(owner, id).await?;
        if w.settings.vm() && matches!(&rest[1..], ["resize"] | ["expand"] | ["source"]) {
            return Err(Fault(
                StatusCode::UNPROCESSABLE_ENTITY,
                "A QEMU disk cannot be expanded by a container workspace operation",
            ));
        }
        if w.settings.memory
            && !matches!(
                (method.as_str(), &rest[1..]),
                ("GET", []) | ("PUT", ["variables"])
            )
            && !(w.settings.vm() && matches!(&rest[1..], ["allowlist"] | ["desktop-network"]))
        {
            return Err(Fault::conflict(
                "Use the desktop lifecycle for a memory sandbox",
            ));
        }
        if rest[1..] == ["allowlist"] {
            self.dev_permit(true, Network::Allowlist)?;
            if w.settings.vm() {
                self.workspace_image(hub, &w.settings, w.space).await?;
            }
            return hub.hosts(&mut w, method, body).await;
        }
        if rest[1..] == ["desktop-network"] && method == Method::PUT {
            return self.change_desktop_network(hub, &mut w, body).await;
        }
        if method == Method::GET && rest.len() == 1 {
            return Ok(
                Json(json!({"workspace":w,"versions":hub.revisions(id).await?})).into_response(),
            );
        }
        if rest[1..] == ["variables"] && method == Method::PUT {
            self.dev_permit(true, w.settings.network)?;
            return hub.change_variables(&mut w, body).await;
        }
        let member = self.dev_member()?;
        if let Some(retiring) = w.retiring {
            if member.get(&format!("/v1/sandboxes/{retiring}")).await?["cleanup"] != "complete" {
                checkpoint::close(member, retiring).await?;
            }
            w.retiring = None;
            hub.update(&w).await?;
        }
        if let Some(sid) = w.sandbox {
            let current = member.get(&format!("/v1/sandboxes/{sid}")).await?;
            if current["cleanup"] == "complete" {
                hub.disconnect(sid);
                w.released();
                hub.update(&w).await?;
            }
        }
        match (method, &rest[1..]) {
            (Method::POST, ["open"]) => {
                if w.settings.temporary && w.generation > 0 && w.sandbox.is_none() {
                    return Err(Fault::conflict("Temporary sandbox was collected"));
                }
                self.dev_permit(true, w.settings.network)?;
                self.open_dev(config, limit, hub, &mut w, true).await?;
            }
            (Method::POST, ["resize"]) => {
                return resize::change(member, hub, &mut w, body).await;
            }
            (Method::POST, ["expand"]) => {
                self.dev_permit(true, w.settings.network)?;
                if w.settings.temporary {
                    return Err(Fault::conflict(
                        "A temporary sandbox cannot be moved using an archive",
                    ));
                }
                let old = w.sandbox.filter(|_| w.ready).ok_or_else(invalid)?;
                let next = body["memory_mib"].as_u64().ok_or_else(invalid)?;
                if body["sandbox_id"] != old.to_string()
                    || body["confirm_restart"] != true
                    || next > goldenhoop_protocol::capacity::MAX_MEMORY_MIB
                    || next <= w.settings.memory_mib
                    || next / 2 <= w.workspace_mib.unwrap_or(0)
                {
                    return Err(invalid());
                }
                {
                    let _slot = hub
                        .copies
                        .try_acquire()
                        .map_err(|_| Fault::conflict("Archive transfer busy"))?;
                    let snapshot = checkpoint::save(member, old).await?;
                    hub.commit(&mut w, snapshot).await?;
                }
                let mut replacement = w.clone();
                replacement.released();
                replacement.settings.memory_mib = next;
                replacement.retained_workspace_mib = Some((next / 2) as u32);
                let boot = self
                    .open_dev(config, limit, hub, &mut replacement, false)
                    .await;
                if boot.is_err() || replacement.workspace_mib.unwrap_or(0) < next / 2 {
                    if let Some(spare) = replacement.sandbox {
                        w.retiring = Some(spare);
                        hub.update(&w).await?;
                        checkpoint::close(member, spare).await?;
                        w.retiring = None;
                        hub.update(&w).await?;
                    }
                    return Err(Fault::conflict(
                        "Larger workspace unavailable. Original workspace retained",
                    ));
                }
                // Publish the verified replacement before releasing the original session.
                replacement.retiring = Some(old);
                hub.update(&replacement).await?;
                hub.disconnect(old);
                checkpoint::close(member, old).await?;
                replacement.retiring = None;
                hub.update(&replacement).await?;
                w = replacement;
            }
            (Method::PUT, []) => {
                let settings: Settings = serde_json::from_value(body).map_err(|_| invalid())?;
                self.check_environment(hub, &settings, w.space).await?;
                self.check_display(config, &settings)?;
                self.dev_permit(true, settings.network)?;
                hub.check_connections(owner, &settings).await?;
                if w.settings.name != settings.name || w.sandbox.is_some() {
                    return Err(Fault::conflict("Save and close before changing settings"));
                }
                if w.retained_workspace_mib
                    .is_some_and(|size| u64::from(size) > settings.memory_mib)
                {
                    return Err(Fault::conflict(
                        "The memory budget must cover the retained workspace capacity",
                    ));
                }
                if settings.memory
                    || ((settings.vm() || w.settings.vm())
                        && settings.environment != w.settings.environment)
                    || settings.temporary != w.settings.temporary
                    || settings.machine != w.settings.machine
                    || settings.template_variables != w.settings.template_variables
                {
                    return Err(Fault::conflict(
                        "Storage and template defaults belong to the original sandbox",
                    ));
                }
                w.settings = settings;
                w.settings_revision = w.settings_revision.checked_add(1).ok_or_else(invalid)?;
                hub.update(&w).await?;
            }
            (Method::POST, ["restore"]) if w.sandbox.is_none() => {
                let version = body["version"]
                    .as_i64()
                    .filter(|v| *v > 0)
                    .ok_or_else(invalid)?;
                if body["expected_version"].as_i64() != Some(w.version) {
                    return Err(Fault::conflict("Version changed"));
                }
                if !hub
                    .revisions(w.id)
                    .await?
                    .iter()
                    .any(|v| v["version"] == version)
                {
                    return Err(missing());
                }
                w.version = version;
                w.agent_save = None;
                w.saved_at = hub
                    .revisions(id)
                    .await?
                    .iter()
                    .find(|v| v["version"] == version)
                    .and_then(|v| v["created_at"].as_str())
                    .map(str::to_owned);
                hub.update(&w).await?;
            }
            (Method::POST, [action @ ("save" | "close" | "abandon")]) => {
                let sid = w
                    .sandbox
                    .ok_or_else(|| Fault::conflict("Workspace is not running"))?;
                if body["sandbox_id"] != sid.to_string() {
                    return Err(Fault::conflict("Workspace session changed"));
                }
                self.finish_session(hub, &mut w, sid, action, body["discard_unsaved"] == true)
                    .await?;
                if w.settings.temporary && w.sandbox.is_none() {
                    hub.remove(&w).await?;
                }
            }
            (Method::DELETE, []) => {
                hub.remove(&w).await?;
                hub.policies.lock().map_err(|_| internal())?.remove(&id);
                return Ok(StatusCode::NO_CONTENT.into_response());
            }
            _ => {
                return Err(Fault::conflict(
                    "Unsupported action or workspace is still open",
                ));
            }
        }
        Ok(Json(w).into_response())
    }

    async fn finish_session(
        &self,
        hub: &Hub,
        w: &mut Workspace,
        sid: Uuid,
        action: &str,
        discard: bool,
    ) -> Result<(), Fault> {
        if w.sandbox != Some(sid) || w.settings.memory {
            return Err(invalid());
        }
        if w.settings.temporary && action != "abandon" {
            return Err(Fault::conflict(
                "Export files before removing a temporary sandbox",
            ));
        }
        let member = self.dev_member()?;
        if (w.settings.machine || w.settings.project_mib.is_some()) && action == "save" {
            return Err(Fault::conflict(
                "A retained system persists on its private disk",
            ));
        }
        if action != "abandon" && !w.settings.machine && w.settings.project_mib.is_none() {
            if !w.ready {
                return Err(Fault::conflict("Workspace is still being prepared"));
            }
            let _slot = timeout(Duration::from_secs(25), hub.copies.acquire())
                .await
                .map_err(|_| Fault::conflict("Archive transfer busy"))?
                .map_err(|_| internal())?;
            let bytes = checkpoint::save(member, sid).await?;
            hub.commit(w, bytes).await?;
        } else if !discard && action == "abandon" {
            return Err(invalid());
        }
        if action != "save" {
            hub.disconnect(sid);
            checkpoint::close(member, sid).await?;
            w.released();
            hub.update(w).await?;
        }
        Ok(())
    }

    async fn open_dev(
        &self,
        config: &Config,
        limit: Arc<Semaphore>,
        hub: &Hub,
        w: &mut Workspace,
        publish: bool,
    ) -> Result<(), Fault> {
        if w.settings.vm() {
            self.workspace_image(hub, &w.settings, w.space).await?;
        }
        if let Some(sid) = w.sandbox.filter(|_| w.ready) {
            if !w.settings.startup.is_empty() && w.startup_execution.is_none() {
                w.startup_execution = Some(self.start_user_command(hub, w, sid).await?);
                if publish {
                    hub.update(w).await?;
                }
            }
            return Ok(());
        }
        let member = self.dev_member()?;
        self.check_display(config, &w.settings)?;
        if publish {
            hub.promote_selected(w).await?;
        }
        if w.settings.vm() {
            return self.open_vm(hub, w).await;
        }
        hub.check_connections(w.owner, &w.settings).await?;
        if publish && w.sandbox.is_none() && w.settings.prefer_warm {
            self.try_warm(hub, w).await?;
        }
        let sid = if let Some(id) = w.sandbox {
            id
        } else {
            let spec = &w.settings;
            let request=Request::builder().method(Method::POST)
 .header("idempotency-key",format!("dev-{}-{}",w.id,w.lease))
 .header(header::CONTENT_TYPE,"application/json")
 .body(Body::from(json!({"ttl_seconds":spec.ttl_seconds,"cpu_millis":spec.cpu_millis,"memory_bytes":spec.memory_mib<<20}).to_string())).map_err(|_|invalid())?;
            let mut result = self
                .environment(&spec.environment, "sandboxes", request)
                .await?;
            if member.direct.is_some() {
                result.extensions_mut().insert(w.charge_scope());
            }
            let response = self.create(config, result, limit).await?;
            if !response.status().is_success() {
                return Err(Fault(
                    response.status(),
                    "Unable to allocate the development sandbox",
                ));
            }
            let raw = axum::body::to_bytes(response.into_body(), MAX_JSON)
                .await
                .map_err(|_| internal())?;
            let made: SandboxCreated = serde_json::from_slice(&raw).map_err(|_| internal())?;
            w.sandbox = Some(made.sandbox.id);
            w.generation = w.generation.checked_add(1).ok_or_else(invalid)?;
            w.expires_at = Some(made.sandbox.expires_at.to_rfc3339());
            if publish {
                hub.update(w).await?;
            }
            made.sandbox.id
        };
        checkpoint::running(member, sid).await?;
        w.provision_workspace(member, sid).await?;
        let _transfer = if w.version > 0 {
            Some(
                timeout(Duration::from_secs(25), hub.copies.acquire())
                    .await
                    .map_err(|_| Fault::conflict("Archive transfer busy"))?
                    .map_err(|_| internal())?,
            )
        } else {
            None
        };
        let archive = if w.version == 0 {
            None
        } else {
            Some(hub.archive(w).await?)
        };
        w.workspace_mib = Some(checkpoint::prepare(member, sid, archive, w.lease).await?);
        drop(_transfer);
        w.ready = true;
        if w.settings.display.is_some() {
            self.ensure_display(hub, w, sid).await?;
        }
        if !w.settings.startup.is_empty() {
            // Make this incarnation visible to the credential broker before
            // starting a command which may use a protected service immediately.
            if publish && !w.settings.connections.is_empty() {
                hub.update(w).await?;
            }
            w.startup_execution = Some(self.start_user_command(hub, w, sid).await?);
        }
        if publish {
            hub.update(w).await?;
        }
        Ok(())
    }
}
