//! Gateway-owned development sessions. Computation always goes through the
//! authenticated environment scheduler. No workspace code runs on the gateway.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use goldenhoop_protocol::{
    CommandSpec, KeyPermission, KeyResources, PreviewRequest, PreviewResponse, SandboxCreated,
};
use sha2::{Digest, Sha256};
mod catalog;
mod checkpoint;
mod network;
mod policy;
mod resize;
pub(in crate::gateway) use catalog::Hub;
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
            StatusCode::PAYLOAD_TOO_LARGE => ErrorCode::QuotaExceeded,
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
#[derive(Copy, Clone, Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Network {
    #[default]
    Offline,
    Allowlist,
    Public,
}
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
            || !(256..=16384).contains(&self.memory_mib)
            || !(250..=8000).contains(&self.cpu_millis)
            || self.variables.len() > 32
            || self.variables.iter().any(|(name, v)| {
                name.is_empty()
                    || name.len() > 64
                    || v.len() > 2048
                    || v.contains('\0')
                    || name.starts_with(|c: char| c.is_ascii_digit())
                    || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                    || name.to_uppercase().contains("PROXY")
                    || name.starts_with("GOLDENHOOP_")
                    || ["TOKEN", "SECRET", "PASSWORD", "PRIVATE_KEY", "API_KEY"]
                        .iter()
                        .any(|p| name.to_uppercase().contains(p))
            })
        {
            return Err(invalid());
        }
        Ok(())
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct Workspace {
    id: Uuid,
    owner: Uuid,
    settings: Settings,
    version: i64,
    saved_at: Option<String>,
    #[serde(default)]
    extra_hosts: std::collections::BTreeSet<String>,
    #[serde(default)]
    network_revision: u64,
    sandbox: Option<Uuid>,
    lease: Uuid,
    ready: bool,
    #[serde(default)]
    workspace_mib: Option<u64>,
    #[serde(default)]
    retained_workspace_mib: Option<u32>,
    #[serde(default)]
    retiring: Option<Uuid>,
    expires_at: Option<String>,
}
impl Workspace {
    fn new(owner: Uuid, settings: Settings) -> Self {
        Self {
            id: Uuid::new_v4(),
            owner,
            settings,
            version: 0,
            saved_at: None,
            extra_hosts: Default::default(),
            network_revision: 0,
            sandbox: None,
            lease: Uuid::new_v4(),
            ready: false,
            workspace_mib: None,
            retained_workspace_mib: None,
            retiring: None,
            expires_at: None,
        }
    }
    fn released(&mut self) {
        self.sandbox = None;
        self.workspace_mib = None;
        self.ready = false;
        self.expires_at = None;
        self.lease = Uuid::new_v4();
    }
}
impl Unified {
    fn dev_actor(&self) -> Uuid {
        self.caller.as_ref().map_or(self.id, |k| k.id)
    }
    pub(super) fn dev_permit(&self, edit: bool, net: Network) -> Result<(), Fault> {
        if self.caller.as_ref().is_some_and(|k| {
            k.resources != KeyResources::All
                || !k.permissions.contains(&KeyPermission::Read)
                || (edit
                    && (!k.permissions.contains(&KeyPermission::Write)
                        || !k.permissions.contains(&KeyPermission::Execute)))
                || (net != Network::Offline && !k.permissions.contains(&KeyPermission::Network))
        }) {
            return Err(Fault(
                FORBIDDEN,
                "Insufficient workspace or network permissions",
            ));
        }
        Ok(())
    }
    fn dev_member(&self) -> Result<&Member, Fault> {
        self.member(self.pick(self.catalog_profile())?)
            .ok_or_else(missing)
    }
    fn dev_envs(&self) -> Result<Vec<String>, Fault> {
        Ok(self
            .dev_member()?
            .catalog
            .keys()
            .filter(|n| n.as_str() != "base")
            .cloned()
            .collect())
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
                    Ok(Json(json!({"items":items,"environments":envs,"can_edit":self.dev_permit(true,Network::Offline).is_ok(),
 "can_network":self.dev_permit(true,Network::Public).is_ok(),"allowlist":&*policy::DEFAULTS,"source_groups":&*policy::GROUPS,
 "max_archive_bytes":MAX_ARCHIVE,"history":3})).into_response())
                }
                Method::POST => {
                    let settings: Settings = serde_json::from_value(body).map_err(|_| invalid())?;
                    settings.check(&envs)?;
                    self.dev_permit(true, settings.network)?;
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
        let _lock = hub.locks[id.as_bytes()[0] as usize % hub.locks.len()]
            .try_lock()
            .map_err(|_| Fault::conflict("Workspace busy. Wait for the pending operation"))?;
        let mut w = hub.read(owner, id).await?;
        if rest[1..] == ["allowlist"] {
            self.dev_permit(true, Network::Allowlist)?;
            return hub.hosts(&mut w, method, body).await;
        }
        if method == Method::GET && rest.len() == 1 {
            return Ok(
                Json(json!({"workspace":w,"versions":hub.revisions(id).await?})).into_response(),
            );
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
                self.dev_permit(true, w.settings.network)?;
                self.open_dev(config, limit, hub, &mut w, true).await?;
            }
            (Method::POST, ["resize"]) => {
                return resize::change(member, hub, &mut w, body).await;
            }
            (Method::POST, ["expand"]) => {
                self.dev_permit(true, w.settings.network)?;
                let old = w.sandbox.filter(|_| w.ready).ok_or_else(invalid)?;
                let next = body["memory_mib"].as_u64().ok_or_else(invalid)?;
                if body["sandbox_id"] != old.to_string()
                    || body["confirm_restart"] != true
                    || ![2048, 4096, 8192].contains(&next)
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
                settings.check(&envs)?;
                self.dev_permit(true, settings.network)?;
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
                w.settings = settings;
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
                let Some(sid) = w.sandbox else {
                    return Err(Fault::conflict("Workspace is not running"));
                };
                if body["sandbox_id"] != sid.to_string() {
                    return Err(Fault::conflict("Workspace session changed"));
                }
                if *action != "abandon" {
                    if !w.ready {
                        return Err(Fault::conflict("Workspace is still being prepared"));
                    }
                    let _slot = timeout(Duration::from_secs(25), hub.copies.acquire())
                        .await
                        .map_err(|_| Fault::conflict("Archive transfer busy"))?
                        .map_err(|_| internal())?;
                    let bytes = checkpoint::save(member, sid).await?;
                    hub.commit(&mut w, bytes).await?;
                } else if body["discard_unsaved"] != true {
                    return Err(invalid());
                }
                if *action != "save" {
                    hub.disconnect(sid);
                    checkpoint::close(member, sid).await?;
                    w.released();
                    hub.update(&w).await?;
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

    async fn open_dev(
        &self,
        config: &Config,
        limit: Arc<Semaphore>,
        hub: &Hub,
        w: &mut Workspace,
        publish: bool,
    ) -> Result<(), Fault> {
        if w.ready && w.sandbox.is_some() {
            return Ok(());
        }
        let member = self.dev_member()?;
        let _permit = timeout(Duration::from_secs(25), hub.copies.acquire())
            .await
            .map_err(|_| Fault::conflict("Archive transfer busy"))?
            .map_err(|_| internal())?;
        let sid = if let Some(id) = w.sandbox {
            id
        } else {
            let spec = &w.settings;
            let request=Request::builder().method(Method::POST)
 .header("idempotency-key",format!("dev-{}-{}",w.id,w.lease))
 .header(header::CONTENT_TYPE,"application/json")
 .body(Body::from(json!({"ttl_seconds":spec.ttl_seconds,"cpu_millis":spec.cpu_millis,"memory_bytes":spec.memory_mib<<20}).to_string())).map_err(|_|invalid())?;
            let result = self
                .environment(&spec.environment, "sandboxes", request)
                .await?;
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
            w.expires_at = Some(made.sandbox.expires_at.to_rfc3339());
            if publish {
                hub.update(w).await?;
            }
            made.sandbox.id
        };
        checkpoint::running(member, sid).await?;
        w.provision_workspace(member, sid).await?;
        let archive = if w.version == 0 {
            None
        } else {
            Some(hub.archive(w).await?)
        };
        w.workspace_mib = Some(checkpoint::prepare(member, sid, archive, w.lease).await?);
        w.ready = true;
        if publish {
            hub.update(w).await?;
        }
        Ok(())
    }
}
