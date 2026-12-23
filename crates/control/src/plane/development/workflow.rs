//! Project storage and test orchestration on the shared controller. Task
//! records never persist a bearer token. A queued step must revalidate its
//! original principal, file membership, live sandbox and runtime permission.
use super::*;
use chrono::Utc;
use goldenhoop_artifacts::{BlobRef, BlobStore};
use goldenhoop_protocol::{
    AuditAction, AuditActor, AuditEvent, AuditPhase, LaunchSandbox, SandboxState,
    capacity::{MIB, Metric, limit as cap},
    workflow::{
        CHUNK_BYTES, Command as Cmd, Decision, Entry, FileKind, Mode, Plan, Role, Target,
        UploadSpec,
    },
};
use serde::de::DeserializeOwned;
use sqlx::{Any, AnyPool, Row, Transaction};
use std::collections::BTreeSet;
mod integration;
mod large;
mod library;
mod shares;
mod team;
pub(in crate::plane) use integration::is_integration;
mod projects;
mod transfers;
pub(super) use transfers::before_close;
mod runs;
mod runtime;
mod scheduler;

type Tx<'a> = Transaction<'a, Any>;
type R<T> = Result<T, Fault>;
// The shared metadata pool defaults to repeatable read. Like the scheduler,
// workflow writers take row locks under READ COMMITTED. After waiting for a
// competing writer, re-read admission totals and conditional insert results.
async fn writer(db: &AnyPool) -> R<Tx<'static>> {
    Ok(db
        .begin_with("BEGIN ISOLATION LEVEL READ COMMITTED")
        .await?)
}
fn now() -> i64 {
    Utc::now().timestamp_millis()
}
fn encode<T: Serialize + ?Sized>(value: &T) -> R<String> {
    serde_json::to_string(value).map_err(|_| invalid())
}
fn decode<T: DeserializeOwned>(s: &str) -> R<T> {
    serde_json::from_str(s).map_err(|_| internal())
}
fn uuid(s: &str) -> R<Uuid> {
    let id = Uuid::parse_str(s).map_err(|_| invalid())?;
    if id.is_nil() || id.to_string() != s {
        return Err(invalid());
    }
    Ok(id)
}
fn denied() -> Fault {
    Fault(FORBIDDEN, "Project permission required")
}
fn gone() -> Fault {
    Fault(StatusCode::NOT_FOUND, "Project, file or test not found")
}
fn bad(message: &'static str) -> Fault {
    Fault(StatusCode::UNPROCESSABLE_ENTITY, message)
}
fn busy() -> Fault {
    Fault::conflict("The project changed or is busy. Refresh and retry")
}
fn quota() -> Fault {
    Fault(
        StatusCode::TOO_MANY_REQUESTS,
        "Project storage or task quota reached",
    )
}
fn mismatch() -> Fault {
    Fault::conflict("File digest or length mismatch")
}
fn offline() -> Fault {
    Fault(UNAVAILABLE, "Project file service unavailable")
}
fn required_name(s: &str) -> bool {
    !s.is_empty()
        && s.chars().count() <= 96
        && s.trim() == s
        && !s.chars().any(|c| {
            c.is_control() || matches!(c,'/'|'\\'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
}
fn valid_path(s: &str) -> bool {
    s.len() <= 768
        && s.split('/')
            .all(|p| p != "." && p != ".." && required_name(p) && !p.contains(':'))
}
fn leaf(s: &str) -> &str {
    s.rsplit('/').next().unwrap_or_default()
}
fn fingerprint_id(domain: &str, id: Uuid, name: &str) -> Uuid {
    let hash = Sha256::digest(format!("{domain}/{id}/{name}").as_bytes());
    let mut data = [0; 16];
    data.copy_from_slice(&hash[..16]);
    uuid::Builder::from_sha1_bytes(data).into_uuid()
}

pub(super) struct Engine {
    blobs: BlobStore,
    notify: tokio::sync::Notify,
    inbound: Semaphore,
}
impl Hub {
    pub(in crate::plane) fn has_workflow(&self) -> bool {
        self.workflow.get().is_some()
    }
    fn engine(&self) -> R<&Engine> {
        self.workflow.get().ok_or_else(offline)
    }
}
pub(in crate::plane) async fn start(
    config: &Arc<Config>,
    controller: &Unified,
    limit: &Arc<Semaphore>,
    local: Option<&std::path::Path>,
) -> Result<(), Error> {
    let hub = config.dev.as_ref().ok_or("No development hub")?;
    let blobs = if let Some(path) = local {
        if !path.is_absolute()
            || path.parent().is_none()
            || std::env::var_os("GOLDENHOOP_WORKFLOW_STORAGE").is_some()
        {
            return Err("ambiguous project storage configuration".into());
        }
        BlobStore::local(
            path,
            fingerprint_id("workflow-library", controller.id, "local"),
        )?
    } else {
        let Some(store) =
            goldenhoop_control::qemu::Registry::workflow_store(controller.id, hub.qemu.as_ref())?
        else {
            return Ok(());
        };
        store
    };
    let key = "workflow-object-binding-v1";
    let binding = format!("{}:{}", blobs.installation_id(), blobs.binding());
    sqlx::query("INSERT INTO meta(key,value) VALUES($1,$2) ON CONFLICT DO NOTHING")
        .bind(key)
        .bind(&binding)
        .execute(&hub.db)
        .await?;
    let installed: String = sqlx::query_scalar("SELECT value FROM meta WHERE key=$1")
        .bind(key)
        .fetch_one(&hub.db)
        .await?;
    if installed != binding {
        return Err("project file backend identity changed".into());
    }
    let slots = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 16));
    hub.workflow
        .set(Engine {
            blobs,
            notify: Default::default(),
            inbound: Semaphore::new(slots),
        })
        .map_err(|_| "Duplicate workflow service")?;
    scheduler::start(Arc::downgrade(config), controller.clone(), limit.clone());
    Ok(())
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Identity {
    actor: Uuid,
    key: Option<Uuid>,
    browser: bool,
}
impl Identity {
    fn of(c: &Unified) -> Self {
        let browser = c.principal.is_some()
            && c.caller
                .as_ref()
                .is_some_and(|k| matches!(k.resources, KeyResources::Sandboxes(_)));
        Self {
            actor: c.dev_actor(),
            key: c.caller.as_ref().map(|k| k.id),
            browser,
        }
    }
    async fn resolve(self, root: &Unified) -> R<Unified> {
        let mut user = root.clone();
        if let Some(id) = self.key {
            let store = root.store()?;
            let key = store.api_key(id).await.map_err(|_| denied())?;
            if key.revoked_at.is_some() || key.expires_at <= Utc::now() || key.id != id {
                return Err(denied());
            }
            let owner = if self.browser {
                let owner = accounts::owner(store, id).await.map_err(|_| denied())?;
                user.browser_web = Some(accounts::web_limit(store, owner).await?);
                owner
            } else if key.resources == KeyResources::All {
                store.workspace_principal(id).await.map_err(|_| denied())?
            } else {
                id
            };
            if owner != self.actor {
                return Err(denied());
            }
            if self.browser || key.resources == KeyResources::All {
                user.principal = Some(owner)
            }
            user.caller = Some(key);
        } else if self.actor != root.id {
            return Err(denied());
        }
        Ok(user)
    }
}

struct Context<'a> {
    user: &'a Unified,
    root: &'a Unified,
    hub: &'a Hub,
    actor: Uuid,
    space: Uuid,
}
impl<'a> Context<'a> {
    fn new(user: &'a Unified, root: &'a Unified, hub: &'a Hub, space: Uuid) -> Self {
        Self {
            user,
            root,
            hub,
            space,
            actor: user.dev_actor(),
        }
    }
    fn db(&self) -> &AnyPool {
        &self.hub.db
    }
    fn bound(&self) -> bool {
        self.user.principal.is_none()
            && self
                .user
                .caller
                .as_ref()
                .is_some_and(|k| matches!(k.resources, KeyResources::Sandboxes(_)))
    }
    fn rights(&self, write: bool, execute: bool) -> R<()> {
        if let Some(key) = &self.user.caller
            && (!key.permissions.contains(&KeyPermission::Read)
                || write && !key.permissions.contains(&KeyPermission::Write)
                || execute && !key.permissions.contains(&KeyPermission::Execute)
                || key.revoked_at.is_some()
                || key.expires_at <= Utc::now())
        {
            return Err(denied());
        }
        Ok(())
    }
    async fn event(&self, verb: &str, target: Option<Uuid>, detail: &str) -> R<()> {
        sqlx::query("INSERT INTO flow_events(id,space,actor,at_ms,action,target,detail) VALUES($1,$2,$3,$4,$5,$6,$7)")
         .bind(Uuid::new_v4().to_string()).bind(self.space.to_string()).bind(self.actor.to_string())
         .bind(now()).bind(verb).bind(target.map(|i|i.to_string())).bind(detail)
         .execute(self.db()).await?;
        Ok(())
    }
    async fn claim(&self, key: &str, cmd: &impl Serialize) -> R<Uuid> {
        let fp = goldenhoop_store::fingerprint(cmd).map_err(|_| invalid())?;
        let mut tx = writer(self.db()).await?;
        let id = Uuid::new_v4();
        sqlx::query("INSERT INTO flow_actions(actor,space,request_key,fingerprint,target,created) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING")
          .bind(self.actor.to_string()).bind(self.space.to_string()).bind(key).bind(&fp).bind(id.to_string()).bind(now())
          .execute(&mut *tx).await?;
        tx.commit().await?;
        let (digest,target):(String,String)=sqlx::query_as("SELECT fingerprint,target FROM flow_actions WHERE actor=$1 AND space=$2 AND request_key=$3")
          .bind(self.actor.to_string()).bind(self.space.to_string()).bind(key).fetch_one(self.db()).await?;
        if digest != fp {
            return Err(Fault::conflict(
                "Request key already used for another action",
            ));
        }
        uuid(&target)
    }
    async fn dispatch(&self, id: Uuid, cmd: Cmd) -> R<Value> {
        use Cmd::*;
        match cmd {
            IntegrationIssue {
                plan_id,
                name,
                hours,
            } => self.issue_integration(id, plan_id, name, hours).await,
            IntegrationRevoke { integration } => self.revoke_integration(integration).await,
            StorageList { after } => self.inventory(after).await,
            ProjectCreate { name } => self.create_space(id, &name).await,
            ProjectUpdate {
                quota_mib,
                retention_days,
            } => self.update_space(quota_mib, retention_days).await,
            ProjectShare {
                email,
                key_id,
                member,
                role,
            } => self.share(email, key_id, member, role).await,
            ProjectLink {
                workspace,
                sandbox_id,
                collect,
                detach,
            } => self.link(workspace, sandbox_id, collect, detach).await,
            FolderCreate { path } => self.folder(id, path).await,
            UploadStart { spec } => self.begin_upload(id, spec).await,
            UploadFinish { upload } => self.finish_upload(upload).await,
            FileDelete { file } => self.delete_file(file).await,
            FileShare { files, recipient } => self.share_versions(id, files, recipient, None).await,
            ShareVersions {
                files,
                recipient,
                hours,
            } => self.share_versions(id, files, recipient, Some(hours)).await,
            ShareRevoke { share } => self.revoke_version(share).await,
            ShareSave { share, path } => self.save_version(id, share, path).await,
            FileMove { file, path } => self.move_file(file, path).await,
            ArtifactPublish {
                file,
                path,
                version,
                commit,
            } => self.publish(id, file, path, version, commit).await,
            ArtifactImport {
                artifact,
                path,
                version,
                commit,
            } => {
                self.import_artifact(id, artifact, path, version, commit)
                    .await
            }
            DriveImport {
                sandbox_id,
                path,
                stamp,
                save_as,
            } => {
                self.import_drive(id, sandbox_id, path, stamp, save_as)
                    .await
            }
            StorageImport {
                sandbox_id,
                path,
                save_as,
                version,
                commit,
            } => {
                self.import_file(id, sandbox_id, &path, save_as, version, commit)
                    .await
            }
            TestPlanCreate { plan } => self.create_plan(id, plan).await,
            TestRun { plan_id, inputs } => self.run_plan(id, plan_id, inputs, None).await,
            TestSubmit {
                plan_id,
                assignee,
                inputs,
            } => self.run_plan(id, plan_id, inputs, Some(assignee)).await,
            TestRetryFailed { run } => self.retry(id, run).await,
            TestResults { run, compare } => self.report(run, compare).await,
            StorageDistribute { mut plan } => {
                plan.mode = Mode::Deliver;
                plan.release_success = false;
                self.queue(id, plan, None, None).await
            }
            TestDecide {
                run,
                step,
                decision,
                note,
            } => self.decide(id, run, step, decision, note).await,
            History { before } => self.history(before).await,
        }
    }
}

fn canonical(raw: &str) -> R<Uuid> {
    uuid(raw)
}
pub(in crate::plane) async fn handle(
    user: &Unified,
    root: &Unified,
    config: &Config,
    req: Request<Body>,
    rest: &[&str],
) -> R<Response> {
    if req.uri().query().is_some() {
        return Err(invalid());
    }
    let hub = config.dev.as_ref().ok_or_else(offline)?;
    let engine = hub.engine()?;
    let integration = integration::authenticate(hub, req.headers()).await?;
    let actor = user.dev_actor();
    let personal = Context::new(user, root, hub, actor);
    personal.rights(false, false)?;
    personal.ensure_private().await?;
    if req.method() == Method::GET && rest.is_empty() {
        if let Some(ticket) = integration {
            return Ok(Json(ticket.home(&personal).await?).into_response());
        }
        return Ok(Json(personal.home().await?).into_response());
    }
    if integration.is_none() && req.method() == Method::GET && rest == ["teams"] {
        return Ok(Json(personal.team_index().await?).into_response());
    }
    let (space, path) = rest.split_first().ok_or_else(invalid)?;
    let c = Context::new(user, root, hub, canonical(space)?);
    if integration.as_ref().is_some_and(|t| t.space != c.space) {
        return Err(denied());
    }
    if integration.is_none() && path.first() == Some(&"team") {
        return c.team_route(req, &path[1..]).await;
    }
    let role = c.role().await?;
    match (req.method(), path) {
        (&Method::GET, ["received", grant]) if integration.is_none() => {
            c.received(canonical(grant)?).await
        }
        (&Method::GET, ["shares"]) if integration.is_none() => {
            Ok(Json(c.shares(role).await?).into_response())
        }
        (&Method::GET, ["share-recipients"]) if integration.is_none() => {
            c.write(role)?;
            Ok(Json(c.share_recipients().await?).into_response())
        }
        (&Method::GET, ["shares", raw]) if integration.is_none() => {
            c.shared_download(canonical(raw)?).await
        }
        (&Method::POST, ["copies"]) if integration.is_none() => {
            c.write(role)?;
            let _slot = engine.inbound.try_acquire().map_err(|_| busy())?;
            Ok(Json(c.copy_version(req).await?).into_response())
        }
        (&Method::GET, ["files", raw]) => {
            let file = canonical(raw)?;
            if let Some(t) = integration {
                t.file(&c, file).await?
            }
            c.download(file).await
        }
        (&Method::PUT, ["uploads", upload, index]) => {
            c.write(role)?;
            let _slot = engine.inbound.try_acquire().map_err(|_| busy())?;
            let n = index.parse::<usize>().map_err(|_| invalid())?;
            if let Some(t) = integration {
                t.require(&c, canonical(upload)?, "upload").await?
            }
            c.chunk(canonical(upload)?, n, req.into_body()).await?;
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        (&Method::POST, []) => {
            if req
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|h| h.to_str().ok())
                .and_then(|s| s.split(';').next())
                != Some("application/json")
            {
                return Err(invalid());
            }
            let key = goldenhoop_control::http::idempotency_key(req.headers())
                .ok()
                .map(str::to_owned);
            let bytes = axum::body::to_bytes(req.into_body(), 256 * 1024)
                .await
                .map_err(|_| too_large())?;
            let mut cmd: Cmd = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
            if let Some(t) = &integration {
                t.validate(&c, &mut cmd).await?
            }
            if cmd.read_only() {
                return Ok(Json(c.dispatch(Uuid::nil(), cmd).await?).into_response());
            }
            c.write(role)?;
            let key = key.ok_or_else(invalid)?;
            let scoped_key = if let Some(t) = &integration {
                format!("\u{0001}ci:{}:{key}", t.id)
            } else {
                key
            };
            let id = c.claim(&scoped_key, &cmd).await?;
            let _lock = hub
                .workspace_lock(id)?
                .try_lock_owned()
                .map_err(|_| busy())?;
            if let Some(t) = &integration {
                t.reserve(&c, id, &cmd).await?
            }
            let replayable = !matches!(cmd, Cmd::UploadStart { .. } | Cmd::IntegrationIssue { .. });
            if replayable {
                let saved: Option<String> = sqlx::query_scalar(
                    "SELECT receipt FROM flow_actions WHERE actor=$1 AND space=$2 AND target=$3",
                )
                .bind(actor.to_string())
                .bind(*space)
                .bind(id.to_string())
                .fetch_one(&hub.db)
                .await?;
                if let Some(raw) = saved {
                    return Ok(Json(decode::<Value>(&raw)?).into_response());
                }
            }
            let action = serde_json::to_value(&cmd).map_err(|_| invalid())?["action"]
                .as_str()
                .ok_or_else(invalid)?
                .to_owned();
            let audit = AuditEvent {
                actor: if user.caller.is_none() {
                    AuditActor::Bootstrap
                } else {
                    AuditActor::ApiKey
                },
                key_id: user.caller.as_ref().map(|k| k.id),
                request_id: Some(Uuid::new_v4()),
                target_id: Some(id),
                sandbox_id: None,
                action: AuditAction::Write,
                phase: AuditPhase::RequestStarted,
                http_status: None,
            };
            let store = user.store()?;
            store.append_audit(&audit).await.map_err(vm::fault)?;
            c.event(&action, Some(id), "requested").await?;
            let r = c.dispatch(id, cmd).await;
            if replayable && let Ok(v) = &r {
                sqlx::query(
                    "UPDATE flow_actions SET receipt=$1 WHERE actor=$2 AND space=$3 AND target=$4",
                )
                .bind(encode(v)?)
                .bind(actor.to_string())
                .bind(*space)
                .bind(id.to_string())
                .execute(&hub.db)
                .await?;
            }
            let code = r.as_ref().map_or_else(|e| e.0, |_| StatusCode::OK);
            store
                .append_audit(&AuditEvent {
                    phase: AuditPhase::HttpReturned,
                    http_status: Some(code.as_u16()),
                    ..audit
                })
                .await
                .map_err(vm::fault)?;
            c.event(
                &action,
                Some(id),
                if r.is_ok() { "accepted" } else { "rejected" },
            )
            .await?;
            Ok(Json(r?).into_response())
        }
        _ => Err(invalid()),
    }
}
/// Team defaults are never persisted back to the shared registry. Launch,
/// testing and offline disk preparation resolve the same version-scoped map.
pub(super) async fn boot_map(
    hub: &Hub,
    space: Option<Uuid>,
) -> R<std::collections::BTreeMap<Uuid, goldenhoop_control::qemu::BootDefaults>> {
    let mut map = std::collections::BTreeMap::new();
    if let Some(project) = space {
        let rows:Vec<(String,String)>=sqlx::query_as("SELECT image,boot_defaults FROM flow_images WHERE space=$1 AND boot_defaults IS NOT NULL")
           .bind(project.to_string()).fetch_all(&hub.db).await?;
        for (id, spec) in rows {
            let value: goldenhoop_control::qemu::BootDefaults = decode(&spec)?;
            value.validate().map_err(vm::fault)?;
            map.insert(uuid(&id)?, value);
        }
    }
    Ok(map)
}
pub(super) async fn require_space(user: &Unified, hub: &Hub, id: Uuid, write: bool) -> R<()> {
    let c = Context::new(user, user, hub, id);
    let role = c.role().await?;
    if write {
        c.write(role)?
    }
    Ok(())
}

pub(super) async fn validate_launch(
    user: &Unified,
    hub: &Hub,
    w: &Workspace,
    files: &goldenhoop_protocol::workflow::LaunchFiles,
) -> R<()> {
    hub.engine()?;
    let ctx = Context::new(user, user, hub, files.space);
    if files.space == ctx.actor {
        ctx.ensure_private().await?
    }
    ctx.write(ctx.role().await?)?;
    if !w.settings.startup.is_empty() && (!files.inputs.is_empty() || files.snapshot) {
        return Err(bad("Run startup commands after staged files are ready"));
    }
    if files.collect.iter().any(|s| !valid_path(s))
        || files.collect.iter().collect::<BTreeSet<_>>().len() != files.collect.len()
    {
        return Err(invalid());
    }
    let viewer = w.settings.vm() && !hub.approved_vm(&w.settings, true)?.spec.managed;
    if files.snapshot
        && (!viewer
            || !w.settings.temporary
            || !hub.qemu.as_ref().is_some_and(|v| v.native_enabled())
            || !user
                .disk_permissions(&hub.approved_vm(&w.settings, true)?, w.space)
                .await?
                .is_some_and(|g| g.can_use && g.can_snapshot))
    {
        return Err(bad(
            "Native snapshot requires an authorized temporary desktop",
        ));
    }
    if viewer
        && files
            .collect
            .iter()
            .any(|name| !goldenhoop_control::qemu::desktop::export_name(name))
    {
        return Err(bad("Select one public Windows desktop file"));
    }
    let mut names = BTreeSet::new();
    for &id in &files.inputs {
        let f = ctx.entry(id).await?;
        if f.kind == FileKind::Folder || !names.insert(leaf(&f.path).to_lowercase()) {
            return Err(invalid());
        }
        if viewer {
            if !goldenhoop_control::qemu::desktop::valid_file(leaf(&f.path))
                || hub.qemu.as_ref().is_none_or(|r| r.upload_limit() < f.size)
            {
                return Err(too_large());
            }
        } else if f.size > goldenhoop_protocol::WORKSPACE_FILE_LIMIT
            && (w.settings.vm() || w.settings.memory)
        {
            return Err(bad("Selected agent cannot stream this file size"));
        }
    }
    Ok(())
}
pub(super) async fn attach_launch(
    user: &Unified,
    hub: &Hub,
    w: &Workspace,
    files: goldenhoop_protocol::workflow::LaunchFiles,
) -> R<()> {
    let sid = w.sandbox.ok_or_else(gone)?;
    let fresh = Identity::of(user).resolve(user).await?;
    let c = Context::new(&fresh, user, hub, files.space);
    c.write(c.role().await?)?;
    c.associate(w.id, &files.collect).await?;
    if !files.inputs.is_empty() || files.snapshot {
        let plan = Plan {
            name: format!("启动分发 · {}", &sid.simple().to_string()[..8]),
            targets: vec![Target::Sandbox { sandbox_id: sid }],
            inputs: files.inputs,
            snapshot: files.snapshot,
            release_success: false,
            ..Default::default()
        };
        c.queue(
            fingerprint_id("initial-delivery", w.id, &sid.to_string()),
            plan,
            None,
            None,
        )
        .await?;
    }
    Ok(())
}
