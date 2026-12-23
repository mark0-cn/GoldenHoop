//! Installation service. VM supervisors remain children of this persistent
//! process when a worker or short-lived operator client exits.
use super::recovery::{ManagerRecovery, PathIdentity};
use super::*;
use crate::{
    api::{PeerIdentity, authenticated_socket},
    volumes::{
        BoundVolumeRestoreOutcome,
        snapshot::{VolumeSnapshotPhase, VolumeSnapshotStatus},
    },
    vsock::read_frame,
};
use async_trait::async_trait;
use goldenhoop_runtime::volume_snapshots::{
    VolumeCaptureAction, VolumeCaptureArtifact, VolumeCaptureBinding, VolumeCaptureObservation,
    VolumeCaptureReady, VolumeCaptureRefusalReceipt, VolumeCaptureRequest, VolumeCaptureRuntime,
    VolumeCaptureState, VolumeRestoreAction, VolumeRestoreBinding, VolumeRestoreImported,
    VolumeRestoreObservation, VolumeRestoreRetired, VolumeRestoreSource, VolumeSnapshotReference,
};
use goldenhoop_runtime::*;
use std::{os::unix::fs::PermissionsExt, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    sync::{Notify, RwLock, Semaphore},
    task::JoinSet,
};

pub(super) const MANAGER_MEMORY: u64 = goldenhoop_protocol::capacity::MANAGER_BASE_MIB * MIB;
pub(super) fn memory_budget(cfg: &DriverConfig) -> u64 {
    MANAGER_MEMORY
        + if cfg.checkpoints.is_some() || cfg.rootfs.is_some() {
            goldenhoop_protocol::capacity::MANAGER_SNAPSHOT_MIB * MIB
        } else {
            0
        }
}
const FRAME_LIMIT: usize = crate::vsock::MAX_AGENT_FRAME;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManagerRecord {
    format: u32,
    installation_id: Uuid,
    epoch: Uuid,
    config_sha256: String,
    process: ProcessIdentity,
    cgroup: PathBuf,
    original_cgroup: PathBuf,
    ready: bool,
    #[serde(default)]
    socket_identity: Option<PathIdentity>,
    #[serde(default)]
    cgroup_identity: Option<PathIdentity>,
    #[serde(default)]
    recovery: Option<ManagerRecovery>,
    #[serde(default)]
    metadata_recovery: metadata::Recovery,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
enum Operation {
    Call { call: Box<DriverCall> },
    CreatePrepared { create: Box<PreparedCreate> },
    Shutdown,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PreparedCreate {
    sandbox: Sandbox,
    request: CreateSandbox,
    image: goldenhoop_images::ReadyImageInfo,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    attachments: Vec<goldenhoop_runtime::volumes::ManagedVolumeAttachment>,
}

/// Private wire data. Revalidate the original request at the receiver before
/// returning the non-deserializable publication evidence to the worker.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct VolumePublication {
    pub(super) store: Uuid,
    pub(super) request_sha256: String,
    pub(super) reference: VolumeSnapshotReference,
    pub(super) artifacts: Vec<VolumeCaptureArtifact>,
    pub(super) runtime: VolumeCaptureRuntime,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum VolumeDriveOutcome {
    Status(VolumeSnapshotStatus),
    Refused(VolumeCaptureRefusalReceipt),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct VolumeDrive {
    pub(super) store: Uuid,
    pub(super) request_sha256: String,
    pub(super) outcome: VolumeDriveOutcome,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct VolumeRestoreDrive {
    pub(super) binding_sha256: String,
    pub(super) outcome: BoundVolumeRestoreOutcome,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    installation_id: Uuid,
    epoch: Uuid,
    config_sha256: String,
    operation: Operation,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    installation_id: Uuid,
    epoch: Uuid,
    config_sha256: String,
    result: std::result::Result<serde_json::Value, ApiError>,
}

pub(super) fn config_sha(cfg: &DriverConfig) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(cfg)?)))
}
fn decode_reply(frame: &[u8], owner: &ManagerRecord, pidfd: &OwnedFd) -> Result<Reply> {
    let reply: Reply = serde_json::from_slice(frame)?;
    if reply.installation_id != owner.installation_id
        || reply.epoch != owner.epoch
        || reply.config_sha256 != owner.config_sha256
        || pidfd_exited(pidfd)?
    {
        return Err(invalid("native manager response ownership mismatch").into());
    }
    Ok(reply)
}
fn manager_group(cfg: &DriverConfig, epoch: Uuid) -> PathBuf {
    Path::new("/sys/fs/cgroup").join(format!(
        "ghm-{}-{}",
        cfg.installation_id.simple(),
        epoch.simple()
    ))
}
fn validate_manager_record(cfg: &DriverConfig, owner: &ManagerRecord) -> Result<()> {
    if owner.format != 1
        || owner.epoch.is_nil()
        || owner.installation_id != cfg.installation_id
        || owner.config_sha256 != config_sha(cfg)?
        || owner.process.pid <= 1
        || owner.process.pid > i32::MAX as u32
        || owner.process.start_ticks == 0
        || owner.process.uid != 0
        || Uuid::parse_str(&owner.process.boot_id)
            .ok()
            .is_none_or(|id| id.is_nil() || id.to_string() != owner.process.boot_id)
        || owner.process.executable_sha256 != cfg.supervisor.sha256
        || owner.cgroup != manager_group(cfg, owner.epoch)
        || !owner.original_cgroup.starts_with("/sys/fs/cgroup")
        || owner.original_cgroup.components().any(|part| {
            matches!(
                part,
                std::path::Component::ParentDir | std::path::Component::CurDir
            )
        })
    {
        return Err(invalid("native manager identity or configuration mismatch").into());
    }
    Ok(())
}
fn unavailable() -> ApiError {
    let mut error = ApiError::new(
        ErrorCode::BackendUnavailable,
        "native manager exchange is unconfirmed; reconcile the owned generation",
    );
    error.retryable = false;
    error
}
fn unconfirmed(stage: &'static str, error: impl std::fmt::Display) -> ApiError {
    let message: String = error.to_string().chars().take(1024).collect();
    eprintln!(
        "{}",
        serde_json::json!({"event":"native_manager_exchange_unconfirmed", "stage":stage, "message":message})
    );
    unavailable()
}
fn deadline(call: &DriverCall) -> Duration {
    Duration::from_secs(match call {
        DriverCall::Probe => 960,
        // Content checks may stream an entire memory image and disk. Leave
        // headroom above the supervisor wait for a verified restore.
        DriverCall::CheckpointRestore { .. }
        | DriverCall::CheckpointCapture { .. }
        | DriverCall::CheckpointCaptureObserved { .. }
        | DriverCall::CheckpointInspect { .. }
        | DriverCall::CheckpointInspectBound { .. }
        | DriverCall::CheckpointReconcileBound { .. } => 300,
        DriverCall::CheckpointCollect { .. } | DriverCall::CheckpointCollectBound { .. } => 90,
        DriverCall::Create { .. }
        | DriverCall::CreateWithVolumes { .. }
        | DriverCall::RootfsBoot { .. }
        | DriverCall::RootfsPin { .. } => 150,
        DriverCall::Remove { .. }
        | DriverCall::CollectFixedBoot { .. }
        | DriverCall::CheckpointRestoreCollect { .. }
        | DriverCall::RootfsBootCollect { .. }
        | DriverCall::RootfsPinClose { .. } => 45,
        DriverCall::Reap | DriverCall::ManagedVolume { .. } => 240,
        DriverCall::VolumeSnapshotRestore { .. }
        | DriverCall::VolumeSnapshotRestoreReconcile { .. }
        | DriverCall::VolumeRestoreDrive { .. } => 930,
        _ => 20,
    })
}

/// Root-only client of the independently supervised installation service.
#[derive(Clone)]
pub struct FirecrackerDriver {
    cfg: Arc<DriverConfig>,
    profile: Arc<RwLock<RuntimeProfile>>,
}
mod boot;
mod connection;
mod desktop;
mod runtime;
#[cfg(test)]
mod tests;
mod volume_operations;
use connection::serve;

impl FirecrackerDriver {
    /// Only a fresh boot of the administrator-pinned desktop image may
    /// enter standby. Prepared disks, previous workspaces and checkpoint
    /// continuations never become pool templates.
    pub fn validate_desktop_standby(
        &self,
        request: &CreateSandbox,
    ) -> std::result::Result<(), ApiError> {
        if self.cfg.desktop_rootfs_sha256.as_ref() != Some(&self.cfg.artifacts.rootfs.sha256)
            || request.image != self.cfg.image
            || !request
                .required_capabilities
                .contains(&Capability::MemorySnapshot)
            || request
                .metadata
                .keys()
                .any(|key| key.starts_with("desktop."))
        {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "a desktop standby requires the installed base image, memory snapshots and no workspace policy",
            ));
        }
        Ok(())
    }

    pub fn connect(cfg: DriverConfig) -> Result<Self> {
        cfg.validate()?;
        if unsafe { libc::geteuid() } != 0 {
            return Err(invalid("native manager client requires root").into());
        }
        let profile = Arc::new(RwLock::new(super::driver::profile(&cfg)));
        Ok(Self {
            cfg: Arc::new(cfg),
            profile,
        })
    }

    fn manager(&self) -> Result<(ManagerRecord, OwnedFd)> {
        let cfg = &self.cfg;
        let owner: ManagerRecord = read_json(&cfg.data_root.join("manager.json"))?;
        validate_manager_record(cfg, &owner)?;
        if !owner.ready
            || !PathIdentity::verify(
                &cfg.data_root.join("manager.sock"),
                owner.socket_identity.as_ref(),
                true,
            )?
            || !PathIdentity::verify(&owner.cgroup, owner.cgroup_identity.as_ref(), false)?
        {
            return Err(invalid("native manager identity or configuration mismatch").into());
        }
        let fd = track_process(&owner.process)?;
        if pidfd_exited(&fd)? {
            return Err(invalid("native manager is not live").into());
        }
        Ok((owner, fd))
    }

    async fn exchange(
        &self,
        operation: Operation,
        duration: Duration,
        input: Option<&File>,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        let exchange = async {
            let (owner, pidfd) = self.manager()?;
            if pidfd_exited(&pidfd)? {
                return Err(invalid("native manager exited").into());
            }
            let stream = authenticated_socket(
                &self.cfg.data_root.join("manager.sock"),
                PeerIdentity {
                    pid: owner.process.pid,
                    uid: 0,
                    instance: owner.epoch,
                },
            )
            .await?;
            let mut stream = BufReader::new(stream);
            let mut bytes = serde_json::to_vec(&Request {
                installation_id: owner.installation_id,
                epoch: owner.epoch,
                config_sha256: owner.config_sha256.clone(),
                operation,
            })?;
            if bytes.len() >= FRAME_LIMIT {
                return Err(invalid("native manager request exceeds frame limit").into());
            }
            bytes.push(b'\n');
            stream.get_mut().write_all(&bytes).await?;
            if let Some(file) = input {
                let frame = read_frame(&mut stream, FRAME_LIMIT).await?;
                let ready = decode_reply(&frame, &owner, &pidfd)?;
                match ready.result {
                    Err(error) => return Ok(Err(error)),
                    Ok(value) if value == serde_json::json!({"image_input":"ready"}) => (),
                    _ => return Err(invalid("native image input acknowledgement differs").into()),
                }
                if !stream.buffer().is_empty() {
                    return Err(invalid("unexpected buffered bytes before image handoff").into());
                }
                super::descriptor::send(stream.get_ref(), file).await?;
            }
            let frame = read_frame(&mut stream, FRAME_LIMIT).await?;
            let reply = decode_reply(&frame, &owner, &pidfd)?;
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(reply.result)
        };
        tokio::time::timeout(duration, exchange)
            .await
            .map_err(|error| unconfirmed("deadline", error))?
            .map_err(|error| unconfirmed("exchange", error))?
    }
    async fn call<T: serde::de::DeserializeOwned>(
        &self,
        call: DriverCall,
    ) -> std::result::Result<T, ApiError> {
        let duration = deadline(&call);
        let value = self
            .exchange(
                Operation::Call {
                    call: Box::new(call),
                },
                duration,
                None,
            )
            .await?;
        serde_json::from_value(value).map_err(|error| unconfirmed("reply_projection", error))
    }
    pub async fn profile_snapshot(&self) -> RuntimeProfile {
        self.profile.read().await.clone()
    }
    pub async fn reap_expired(&self) -> std::result::Result<Vec<Uuid>, ApiError> {
        self.call(DriverCall::Reap).await
    }
    /// Acknowledges the stop request only. The service parent must still wait
    /// and observe actual service/process/cgroup collection.
    pub async fn request_manager_shutdown(&self) -> std::result::Result<(), ApiError> {
        let value = self
            .exchange(Operation::Shutdown, Duration::from_secs(10), None)
            .await?;
        if value != serde_json::json!({"stop_requested":true,"cleanup":"pending"}) {
            return Err(unavailable());
        }
        Ok(())
    }
}

fn check_manager_group(record: &ManagerRecord) -> Result<bool> {
    if PathIdentity::verify(&record.cgroup, record.cgroup_identity.as_ref(), false)? {
        if record.process.boot_id != boot_id()? || !supervisor::cgroup_empty(&record.cgroup)? {
            return Err(invalid("native manager cgroup collection unconfirmed").into());
        }
        return Ok(true);
    }
    Ok(false)
}
fn remove_manager_group(record: &ManagerRecord) -> Result<()> {
    if check_manager_group(record)? {
        std::fs::remove_dir(&record.cgroup)?;
    }
    if !super::recovery::absent(&record.cgroup)? {
        return Err(invalid("native manager cgroup remains").into());
    }
    Ok(())
}
fn remove_socket(path: &Path, recorded: Option<&PathIdentity>) -> Result<()> {
    if PathIdentity::verify(path, recorded, true)? {
        std::fs::remove_file(path)?;
    }
    if !super::recovery::absent(path)? {
        return Err(invalid("native manager socket remains").into());
    }
    File::open(
        path.parent()
            .ok_or_else(|| invalid("native manager socket has no parent"))?,
    )?
    .sync_all()?;
    Ok(())
}

/// Foreground installation service. Its service supervisor owns this process;
/// it retains and reaps all per-VM supervisors across worker/client failures.
pub async fn run_manager(config: PathBuf) -> Result<()> {
    run_manager_inner(DriverConfig::read(&config)?, None).await
}

/// The synchronous installation entry must prove its reissued namespace
/// before creating the Tokio runtime. Consume its original native lock.
pub async fn run_installed_manager(
    cfg: DriverConfig,
    namespace: installation::InstalledMountNamespace,
) -> Result<()> {
    run_manager_inner(cfg, Some(namespace)).await
}

async fn run_manager_inner(
    cfg: DriverConfig,
    namespace: Option<installation::InstalledMountNamespace>,
) -> Result<()> {
    if unsafe { libc::geteuid() } != 0 {
        return Err(invalid("native manager requires root").into());
    }
    let process = process_identity(std::process::id())?;
    if process.executable_sha256 != cfg.supervisor.sha256 {
        return Err(invalid("native manager executable mismatch").into());
    }
    let (lease, installed) = if let Some(namespace) = namespace {
        let (lease, scope) = namespace.into_native_scope(&cfg)?;
        (lease, Some(scope))
    } else {
        let lock = metadata::claim_installation(&cfg.data_root, cfg.installation_id)?;
        installation::require_manual_scope(&cfg.data_root, cfg.installation_id)?;
        (lock, None)
    };
    let mut metadata_recovery = metadata::recover_entries(
        &cfg.data_root,
        &["config.json", "manager.json"],
        false,
        |name, bytes| {
            if name == "config.json" {
                let stored: DriverConfig = serde_json::from_slice(bytes)?;
                if config_sha(&stored)? != config_sha(&cfg)? {
                    return Err(invalid("pending native configuration differs").into());
                }
                stored.validate()
            } else {
                let stored: ManagerRecord = serde_json::from_slice(bytes)?;
                validate_manager_record(&cfg, &stored)
            }
        },
    )?;
    let marker = cfg.data_root.join("manager.json");
    let socket = cfg.data_root.join("manager.sock");
    let old = if !super::recovery::absent(&marker)? {
        let old: ManagerRecord = read_json(&marker)?;
        validate_manager_record(&cfg, &old)?;
        let persisted: DriverConfig = read_json(&cfg.data_root.join("config.json"))?;
        if config_sha(&persisted)? != old.config_sha256 {
            return Err(invalid("native persisted configuration differs before recovery").into());
        }
        if !super::reaper::process_absent(&old.process)? {
            return Err(invalid("previous native manager process absence is unconfirmed").into());
        }
        check_manager_group(&old)?;
        PathIdentity::verify(&socket, old.socket_identity.as_ref(), true)?;
        Some(old)
    } else {
        if !super::recovery::absent(&socket)? {
            return Err(invalid("unowned native manager socket exists").into());
        }
        None
    };
    let engine = super::driver::NativeEngine::connect(cfg.clone(), lease)?;
    let records = engine.metadata_recovery();
    metadata_recovery.completed.extend(
        records
            .completed
            .into_iter()
            .map(|name| format!("records/{name}")),
    );
    metadata_recovery.unconfirmed.extend(
        records
            .unconfirmed
            .into_iter()
            .map(|name| format!("records/{name}")),
    );
    if engine.recovered_count() > 0
        && old
            .as_ref()
            .is_none_or(|owner| owner.process.boot_id != process.boot_id)
    {
        return Err(invalid("native generations have no same-boot manager recovery fence").into());
    }
    let recovery = if let Some(previous) = &old {
        Some(ManagerRecovery {
            previous_epoch: previous.epoch,
            previous_process: previous.process.clone(),
            observed_at: Utc::now(),
            generations: engine.observe_recovery().await?,
        })
    } else {
        None
    };
    if let Some(previous) = &old {
        remove_manager_group(previous)?;
        remove_socket(&socket, previous.socket_identity.as_ref())?;
        let current: ManagerRecord = read_json(&marker)?;
        if serde_json::to_value(current)? != serde_json::to_value(previous)? {
            return Err(
                invalid("native manager marker changed before recovery publication").into(),
            );
        }
    }
    atomic_json(&cfg.data_root.join("config.json"), &cfg)?;
    let epoch = Uuid::new_v4();
    let mut owner = ManagerRecord {
        format: 1,
        installation_id: cfg.installation_id,
        epoch,
        config_sha256: config_sha(&cfg)?,
        process,
        cgroup: manager_group(&cfg, epoch),
        original_cgroup: supervisor::original_cgroup()?,
        ready: false,
        socket_identity: None,
        cgroup_identity: None,
        recovery,
        metadata_recovery,
    };
    // Retain the old epoch until its replacement is durable. A crash cannot
    // erase the only manager fence while live generation journals remain.
    if old.is_some() {
        atomic_json(&marker, &owner)?;
    } else {
        metadata::initial_json(&marker, &owner)?;
    }
    let mut owns_group = false;
    let mut owns_socket = false;
    let result=async {
        std::fs::create_dir(&owner.cgroup)?;owns_group=true;
        owner.cgroup_identity=Some(PathIdentity::capture(&owner.cgroup,false)?);
        atomic_json(&marker,&owner)?;
        for (name,value) in [("cpu.max","100000 100000".to_owned()),("memory.max",memory_budget(&cfg).to_string()),("memory.swap.max","0".into()),("pids.max","32".into())]{
            std::fs::write(owner.cgroup.join(name),&value)?;
            if std::fs::read_to_string(owner.cgroup.join(name))?.trim()!=value{return Err(invalid("native manager resource readback mismatch").into());}
        }
        std::fs::write(owner.cgroup.join("cgroup.procs"),b"0")?;
        if unsafe{libc::prctl(libc::PR_SET_NO_NEW_PRIVS,1,0,0,0)}!=0 || unsafe{libc::prctl(libc::PR_SET_CHILD_SUBREAPER,1,0,0,0)}!=0{return Err(io::Error::last_os_error().into());}
        let listener=UnixListener::bind(&socket)?;owns_socket=true;
        std::fs::set_permissions(&socket,std::fs::Permissions::from_mode(0o600))?;
        owner.socket_identity=Some(PathIdentity::capture(&socket,true)?);
        owner.ready=true;atomic_json(&marker,&owner)?;
        let shutdown=Arc::new(Notify::new());
        let permits=Arc::new(Semaphore::new(8));
        let rpc_permits=Arc::new(Semaphore::new(2));
        let reap_permits=Arc::new(Semaphore::new(1));
        let mut tasks=JoinSet::new();
        let mut term=tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        let mut interrupt=tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
        let mut tick=tokio::time::interval(Duration::from_secs(1));
        loop{
            tokio::select!{
                _=shutdown.notified()=>break,
                _=term.recv()=>break,
                _=interrupt.recv()=>break,
                _=tick.tick()=>{let _=engine.reap_children();engine.reap_capture_tasks();if let Ok(permit)=reap_permits.clone().try_acquire_owned(){let actor=engine.clone();tasks.spawn(async move{let _permit=permit;let _=actor.reap_expired().await;});}},
                Some(_)=tasks.join_next()=>(),
                incoming=listener.accept()=>{
                    let (stream,_)=match incoming{Ok(value)=>value,Err(_)=>{tokio::time::sleep(Duration::from_millis(100)).await;continue;}};
                    if let Ok(permit)=permits.clone().try_acquire_owned(){
                        let actor=engine.clone();let owner=owner.clone();let stop=shutdown.clone();let rpc=rpc_permits.clone();
                        tasks.spawn(async move{let _permit=permit;let _=serve(stream,owner,actor,stop,rpc).await;});
                    }
                }
            }
        }
        drop(listener);
        owner.ready=false;let _=atomic_json(&marker,&owner);
        // Installed cleanup needs all accepted operations to settle. Aborting
        // an RPC future can leave its blocking producer alive behind the drain.
        if installed.is_none() { tasks.abort_all(); }
        while let Some(task) = tasks.join_next().await {
            if installed.is_some() { task?; }
        }
        engine.drain_capture_tasks().await?;
        // Keep the reaping parent alive until every owned generation is
        // actually collected. An acknowledgement never substitutes for this.
        loop{
            let handles=match engine.discover().await{Ok(value)=>value,Err(_)=>{tokio::time::sleep(Duration::from_millis(100)).await;continue;}};
            if handles.is_empty() && engine.children_collected().unwrap_or(false){break;}
            for handle in handles{let _=engine.remove(&handle).await;}
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok::<_,Box<dyn std::error::Error+Send+Sync>>(())
    }.await;
    if owns_socket {
        remove_socket(&socket, owner.socket_identity.as_ref())?;
    }
    if owns_group {
        if std::fs::write(owner.original_cgroup.join("cgroup.procs"), b"0").is_err() {
            std::fs::write("/sys/fs/cgroup/cgroup.procs", b"0")?;
        }
        remove_manager_group(&owner)?;
    }
    let actual: ManagerRecord = read_json(&marker)?;
    if serde_json::to_value(actual)? != serde_json::to_value(&owner)? {
        return Err(invalid("native manager marker changed during collection").into());
    }
    std::fs::remove_file(&marker)?;
    File::open(&cfg.data_root)?.sync_all()?;
    if marker.try_exists()? || socket.try_exists()? {
        return Err(invalid("native manager metadata collection incomplete").into());
    }
    result?;
    if let Some(scope) = installed {
        if !owner.metadata_recovery.unconfirmed.is_empty() {
            return Err(
                invalid("native metadata writers remain unconfirmed at installed drain").into(),
            );
        }
        scope.record_drain(&cfg, engine.prove_namespace_drained()?)?;
    }
    Ok(())
}
