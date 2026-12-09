use super::*;
use crate::{
    machine::{GuestReport, Machine},
    models::InstanceState,
    vsock::read_frame,
};
use goldenhoop_runtime::ObservedState;
use std::{os::unix::fs::PermissionsExt, time::Duration};
use tokio::{
    io::{AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
};

pub(crate) fn original_cgroup() -> Result<PathBuf> {
    let text = std::fs::read_to_string("/proc/self/cgroup")?;
    let path = text
        .lines()
        .find_map(|line| line.strip_prefix("0::"))
        .ok_or_else(|| invalid("unified cgroup hierarchy is required"))?;
    let relative = path
        .strip_prefix('/')
        .ok_or_else(|| invalid("invalid current cgroup path"))?;
    let result = Path::new("/sys/fs/cgroup").join(relative);
    validate_original_cgroup(&result)?;
    Ok(result)
}

fn validate_original_cgroup(path: &Path) -> Result<()> {
    if !path.starts_with("/sys/fs/cgroup")
        || path.components().any(|part| {
            matches!(
                part,
                std::path::Component::ParentDir | std::path::Component::CurDir
            )
        })
    {
        return Err(invalid("original cgroup escapes unified hierarchy").into());
    }
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())?;
    if unsafe { libc::statfs(c.as_ptr(), &mut stat) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    if i128::from(stat.f_type) != i128::from(libc::CGROUP2_SUPER_MAGIC) {
        return Err(invalid("original cgroup is not cgroup v2").into());
    }
    Ok(())
}

pub(crate) fn cgroup_empty(path: &Path) -> Result<bool> {
    match std::fs::read_to_string(path.join("cgroup.events")) {
        Ok(value) => Ok(value.lines().any(|line| line == "populated 0")),
        Err(e) if e.kind() == io::ErrorKind::NotFound && !path.try_exists()? => Ok(true),
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn collect_supervisor_cgroup(cfg: &DriverConfig, record: &VmJournal) -> Result<()> {
    let group = cfg.paths(record.owner.generation)?.supervisor_cgroup;
    if let Some(group) = super::cgroup::recorded(
        &group,
        record.supervisor_cgroup_identity.as_ref(),
        &record.owner,
    )? {
        group.remove_empty()?;
    }
    if group.try_exists()? {
        return Err(invalid("supervisor cgroup still exists").into());
    }
    Ok(())
}

async fn stop_vm(machine: &mut Machine, reason: Option<String>) -> Result<()> {
    let requested = reason.is_none();
    let mut metadata_error = None;
    if let Some(reason) = reason
        && let Err(error) = machine.record_error(reason)
    {
        metadata_error = Some(error);
    }
    if let Err(error) = machine.set_phase("collecting") {
        metadata_error = Some(error);
    }
    // An expired, failed, or interrupted VM still needs physical collection.
    // A normal stop first gives PID1 a bounded chance to leave clean data.
    if requested && metadata_error.is_none() {
        let stopped =
            tokio::time::timeout(Duration::from_secs(8), machine.quiesce_volumes_for_stop()).await;
        let failure = match stopped {
            Ok(Ok(())) => None,
            Ok(Err(error)) => Some(format!("volume shutdown quiescence unconfirmed: {error}")),
            Err(_) => Some("volume shutdown quiescence deadline exceeded".into()),
        };
        if let Some(failure) = failure
            && let Err(error) = machine.record_error(failure)
        {
            metadata_error = Some(error);
        }
    }
    let mut report = GuestReport::empty(machine.generation);
    machine.collect(&mut report).await?;
    machine.record_console(&report.console)?;
    if !report.vmm_reaped || !report.root_absent || !report.cgroup_absent {
        return Err(invalid("VMM collection evidence incomplete").into());
    }
    if let Some(error) = metadata_error {
        return Err(error);
    }
    Ok(())
}

fn reject_policy(
    hold: Option<Uuid>,
    checkpoints: bool,
    operation: SupervisorOperation,
) -> Option<ApiError> {
    match operation {
        SupervisorOperation::Resume if hold.is_some() => Some(ApiError::new(
            ErrorCode::InvalidState,
            "captured source cannot resume",
        )),
        SupervisorOperation::CaptureHold { .. } if !checkpoints => Some(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "native checkpoints are disabled",
        )),
        SupervisorOperation::CaptureHold { capture } if capture.is_nil() => Some(ApiError::new(
            ErrorCode::InvalidRequest,
            "capture ID is nil",
        )),
        SupervisorOperation::CaptureHold { capture } if hold.is_some_and(|old| old != capture) => {
            Some(ApiError::new(
                ErrorCode::Conflict,
                "source already has a different capture hold",
            ))
        }
        _ => None,
    }
}
async fn write_reply(stream: &mut BufReader<UnixStream>, reply: &SupervisorReply) -> Result<()> {
    let mut bytes = serde_json::to_vec(reply)?;
    bytes.push(b'\n');
    stream.get_mut().write_all(&bytes).await?;
    stream.get_mut().shutdown().await?;
    Ok(())
}
fn reject_rootfs_policy(
    memory: Option<Uuid>,
    hold: Option<Uuid>,
    enabled: bool,
    operation: SupervisorOperation,
) -> Option<ApiError> {
    let message = match operation {
        SupervisorOperation::Pause
        | SupervisorOperation::Resume
        | SupervisorOperation::CaptureHold { .. }
            if hold.is_some() =>
        {
            Some("source is fenced by its original rootfs operation")
        }
        SupervisorOperation::RootfsHold { capture }
        | SupervisorOperation::RootfsRelease { capture }
            if !enabled || capture.is_nil() =>
        {
            Some("rootfs capture is disabled or its operation ID is nil")
        }
        SupervisorOperation::RootfsHold { capture }
            if memory.is_some() || hold.is_some_and(|old| old != capture) =>
        {
            Some("source is fenced by another capture kind or operation")
        }
        SupervisorOperation::RootfsRelease { capture }
            if memory.is_some() || hold != Some(capture) =>
        {
            Some("rootfs release is not the original source operation")
        }
        _ => None,
    };
    message.map(|s| ApiError::new(ErrorCode::InvalidState, s))
}
#[cfg(test)]
#[test]
fn rootfs_source_hold_is_exclusive_and_never_changes_memory_resume_policy() {
    let id = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    for operation in [
        SupervisorOperation::Pause,
        SupervisorOperation::Resume,
        SupervisorOperation::CaptureHold { capture: id },
        SupervisorOperation::RootfsHold { capture: foreign },
        SupervisorOperation::RootfsRelease { capture: foreign },
    ] {
        assert!(reject_rootfs_policy(None, Some(id), true, operation).is_some());
    }
    assert!(
        reject_rootfs_policy(
            Some(id),
            None,
            true,
            SupervisorOperation::RootfsHold { capture: id }
        )
        .is_some()
    );
    assert!(
        reject_rootfs_policy(
            None,
            Some(id),
            true,
            SupervisorOperation::RootfsHold { capture: id }
        )
        .is_none()
    );
    assert!(
        reject_rootfs_policy(
            None,
            Some(id),
            true,
            SupervisorOperation::RootfsRelease { capture: id }
        )
        .is_none()
    );
    assert!(
        reject_rootfs_policy(
            None,
            None,
            false,
            SupervisorOperation::RootfsHold { capture: id }
        )
        .is_some()
    );
    assert!(reject_policy(Some(id), true, SupervisorOperation::Resume).is_some());
    assert!(reject_policy(None, true, SupervisorOperation::Resume).is_none());
}
fn verify_rootfs_release(machine: &Machine, cfg: &DriverConfig, capture: Uuid) -> Result<()> {
    let store = cfg.rootfs_store()?;
    let intent = store
        .intent(capture)?
        .ok_or_else(|| invalid("rootfs release has no original capture intent"))?;
    let owner = &machine.record().owner;
    let source = &intent.source;
    if source.installation != owner.installation_id
        || source.sandbox != owner.sandbox_id
        || source.source_generation != owner.generation
        || source.request_sha256 != owner.request_sha256
        || !store.source_recovered(capture)?
    {
        return Err(invalid("rootfs release has no acknowledged original source recovery").into());
    }
    Ok(())
}

fn reject_volume_snapshot_policy(
    record: &VmJournal,
    enabled: bool,
    operation: SupervisorOperation,
) -> Option<ApiError> {
    let active = record.volume_snapshot_hold;
    let competing = record.capture_hold.is_some() || record.rootfs_hold.is_some();
    let reason = match operation {
        SupervisorOperation::Status | SupervisorOperation::Stop => None,
        SupervisorOperation::VolumeSnapshotHold(hold)
            if enabled && !competing && active.is_none_or(|existing| existing == hold) =>
        {
            None
        }
        SupervisorOperation::VolumeSnapshotRelease(hold)
            if enabled && !competing && active == Some(hold) =>
        {
            None
        }
        SupervisorOperation::VolumeSnapshotHold(_)
        | SupervisorOperation::VolumeSnapshotRelease(_) => {
            Some("volume snapshot source hold or release differs from the original operation")
        }
        _ if active.is_some() => Some("source is fenced by its original volume snapshot operation"),
        _ => None,
    };
    reason.map(|reason| ApiError::new(ErrorCode::InvalidState, reason))
}

fn verify_volume_snapshot_transition(
    record: &VmJournal,
    cfg: &DriverConfig,
    hold: VolumeSnapshotHold,
    release: bool,
) -> Result<()> {
    use crate::volumes::snapshot::VolumeSnapshotPhase;
    let store = cfg.volume_snapshot_store(false)?;
    if store.store_id() != hold.store {
        return Err(invalid("volume snapshot store changed before supervisor transition").into());
    }
    let intent = store
        .intent(hold.capture)?
        .ok_or_else(|| invalid("volume snapshot supervisor lacks the original reservation"))?;
    record.bind_volume_snapshot(&intent)?;
    let status = store.inspect(hold.capture)?;
    if release && !status.source_released
        || !release
            && record.volume_snapshot_hold.is_none()
            && status.phase != VolumeSnapshotPhase::Reserved
    {
        return Err(invalid(
            "volume snapshot supervisor transition lacks its durable operation observation",
        )
        .into());
    }
    Ok(())
}

async fn call(machine: &mut Machine, stream: UnixStream, cfg: &DriverConfig) -> Result<bool> {
    let peer = stream.peer_cred()?;
    if peer.uid() != 0 {
        return Err(invalid("native supervisor client is not root").into());
    }
    let mut stream = BufReader::new(stream);
    let frame = read_frame(&mut stream, 65536).await?;
    let request: SupervisorCall = serde_json::from_slice(&frame)?;
    if request.owner != machine.record().owner {
        return Err(invalid("native supervisor request ownership mismatch").into());
    }
    if machine.record().phase == "unknown"
        && !matches!(request.operation, SupervisorOperation::Stop)
    {
        let mut error = ApiError::new(
            ErrorCode::BackendUnavailable,
            "owned generation is fenced after an unconfirmed operation",
        );
        error.retryable = false;
        write_reply(
            &mut stream,
            &SupervisorReply {
                generation: machine.generation,
                state: ObservedState::Unknown,
                error: Some(error),
            },
        )
        .await?;
        return Ok(false);
    }
    // Rejected intent has not dispatched a runtime effect. Do not poison the
    // source journal or make its independent expiry loop collect a healthy VM.
    let mut rejected = reject_policy(
        machine.record().capture_hold,
        cfg.checkpoints.is_some(),
        request.operation,
    )
    .or_else(|| {
        reject_rootfs_policy(
            machine.record().capture_hold,
            machine.record().rootfs_hold,
            cfg.rootfs.is_some(),
            request.operation,
        )
    })
    .or_else(|| {
        reject_volume_snapshot_policy(
            machine.record(),
            cfg.volume_snapshots.is_some(),
            request.operation,
        )
    });
    if rejected.is_none()
        && let SupervisorOperation::RootfsRelease { capture } = request.operation
        && let Err(error) = verify_rootfs_release(machine, cfg, capture)
    {
        rejected = Some(ApiError::new(
            ErrorCode::BackendUnavailable,
            error.to_string(),
        ));
    }
    if rejected.is_none() {
        let transition = match request.operation {
            SupervisorOperation::VolumeSnapshotHold(hold) => Some((hold, false)),
            SupervisorOperation::VolumeSnapshotRelease(hold) => Some((hold, true)),
            _ => None,
        };
        if let Some((hold, release)) = transition
            && let Err(error) =
                verify_volume_snapshot_transition(machine.record(), cfg, hold, release)
        {
            rejected = Some(ApiError::new(
                ErrorCode::BackendUnavailable,
                error.to_string(),
            ));
        }
    }
    if let Some(error) = rejected {
        write_reply(
            &mut stream,
            &SupervisorReply {
                generation: machine.generation,
                state: ObservedState::Unknown,
                error: Some(error),
            },
        )
        .await?;
        return Ok(false);
    }
    let preflight_error = if matches!(request.operation, SupervisorOperation::Stop) {
        None
    } else {
        machine
            .check_expiry()
            .and_then(|_| machine.verify_volume_mounts())
            .err()
    };
    if let Some(error) = preflight_error
        .as_deref()
        .and_then(crate::volumes::retryable_metadata_error)
    {
        // No VMM effect was attempted. Do not turn a lock collision with
        // another volume operation into an Unknown phase and VM teardown.
        write_reply(
            &mut stream,
            &SupervisorReply {
                generation: machine.generation,
                state: ObservedState::Unknown,
                error: Some(error),
            },
        )
        .await?;
        return Ok(false);
    }
    let mut stopping = false;
    let operation = async {
        if let Some(error) = preflight_error {
            return Err(error);
        }
        if matches!(request.operation, SupervisorOperation::Stop) {
            stop_vm(machine, None).await?;
            stopping = true;
            return Ok(ObservedState::Exited);
        }
        let api = machine.api()?;
        match request.operation {
            SupervisorOperation::Status => (),
            SupervisorOperation::Pause => api.pause().await?,
            SupervisorOperation::Resume => api.resume().await?,
            SupervisorOperation::CaptureHold { capture } => {
                machine.hold_capture(capture)?;
            }
            SupervisorOperation::RootfsHold { capture } => machine.hold_rootfs(capture)?,
            SupervisorOperation::RootfsRelease { capture } => machine.release_rootfs(capture)?,
            SupervisorOperation::VolumeSnapshotHold(hold) => {
                if machine.record().volume_snapshot_hold.is_none()
                    && api.instance_info().await?.state != InstanceState::Running
                {
                    return Err(invalid(
                        "volume snapshot initial hold requires the original running VMM",
                    )
                    .into());
                }
                machine.hold_volume_snapshot(hold)?;
            }
            SupervisorOperation::VolumeSnapshotRelease(hold) => {
                if api.instance_info().await?.state != InstanceState::Running {
                    return Err(invalid(
                        "volume snapshot release requires confirmed original VMM running",
                    )
                    .into());
                }
                machine.release_volume_snapshot(hold)?;
            }
            SupervisorOperation::Stop => unreachable!(),
        }
        let state = match api.instance_info().await?.state {
            InstanceState::Running => ObservedState::Running,
            InstanceState::Paused => ObservedState::Paused,
            InstanceState::NotStarted => ObservedState::Starting,
        };
        let expected = match request.operation {
            SupervisorOperation::Pause => Some(ObservedState::Paused),
            SupervisorOperation::Resume => Some(ObservedState::Running),
            _ => None,
        };
        if expected.is_some_and(|value| value != state) {
            return Err(invalid("VMM lifecycle acknowledgement lacks expected observation").into());
        }
        match state {
            ObservedState::Running => machine.set_phase("running")?,
            ObservedState::Paused => machine.set_phase("paused")?,
            _ => (),
        }
        Ok(state)
    };
    let result: Result<ObservedState> = tokio::time::timeout(Duration::from_secs(8), operation)
        .await
        .unwrap_or_else(|_| Err(invalid("native lifecycle operation is uncertain").into()));
    let reply = match result {
        Ok(state) => SupervisorReply {
            generation: machine.generation,
            state,
            error: None,
        },
        Err(error) => {
            machine.record_error(error.to_string())?;
            SupervisorReply {
                generation: machine.generation,
                state: ObservedState::Unknown,
                error: Some(ApiError::new(
                    ErrorCode::BackendUnavailable,
                    "native lifecycle operation is unconfirmed",
                )),
            }
        }
    };
    write_reply(&mut stream, &reply).await?;
    Ok(stopping)
}

/// Root-only native service. It retains the jailer/VMM handles and bounded
/// console drain across API/worker failures, then confirms collection at expiry.
pub async fn run_supervisor(config: PathBuf, sandbox: Uuid, generation: Uuid) -> Result<()> {
    run_supervisor_with_input(config, sandbox, generation, None).await
}

pub async fn run_supervisor_with_input(
    config: PathBuf,
    sandbox: Uuid,
    generation: Uuid,
    input: Option<File>,
) -> Result<()> {
    if unsafe { libc::geteuid() } != 0 {
        return Err(invalid("native supervisor requires root").into());
    }
    let cfg: DriverConfig = read_json(&config)?;
    cfg.validate()?;
    let record_path = cfg.record_path(sandbox);
    let mut record: VmJournal = read_json(&record_path)?;
    record.validate(&cfg, sandbox)?;
    let mut input = input;
    let rootfs_input = match (&record.selected_image, &record.rootfs_boot, &input) {
        (None, None, None) => None,
        (Some(info), None, Some(file)) => {
            cfg.prepared_images
                .as_ref()
                .ok_or_else(|| invalid("prepared images are not configured"))?
                .validate_input(info, file)?;
            None
        }
        (None, Some(binding), Some(_)) => {
            let store = cfg.rootfs_store()?;
            let lease = store.boot_reader_inherited(
                &binding.target,
                &cfg.rootfs_boot_contract_for_origin(&binding.manifest.intent.origin)?,
                input.take().expect("inherited rootfs mutex"),
            )?;
            Some((store, lease))
        }
        _ => return Err(invalid("supervisor image descriptor and journal differ").into()),
    };
    if record.owner.generation != generation || record.phase != "reserved" {
        return Err(invalid("native supervisor launch intent mismatch").into());
    }
    let identity = process_identity(std::process::id())?;
    if identity.uid != 0 || identity.executable_sha256 != record.supervisor_artifact.sha256 {
        return Err(invalid("native supervisor executable mismatch").into());
    }
    let paths = cfg.paths(generation)?;
    let _group = super::cgroup::recorded(
        &paths.supervisor_cgroup,
        record.supervisor_cgroup_identity.as_ref(),
        &record.owner,
    )?
    .ok_or_else(|| invalid("supervisor cgroup receipt is absent"))?;
    let cg = std::fs::read_to_string("/proc/self/cgroup")?;
    if !cg.lines().any(|line| {
        line == format!(
            "0::/{}",
            paths
                .supervisor_cgroup
                .file_name()
                .unwrap()
                .to_string_lossy()
        )
    }) {
        return Err(invalid("native supervisor cgroup mismatch").into());
    }
    validate_original_cgroup(&record.original_cgroup)?;
    record.supervisor = Some(identity);
    atomic_json(&record_path, &record)?;
    let original = record.original_cgroup.clone();
    let artifacts = record.artifacts.clone();
    let mut machine = Machine::persistent(&cfg, record)?;
    if let Some(file) = input {
        machine.prepared_input(file)?;
    }
    if let Some((store, lease)) = rootfs_input {
        machine.rootfs_boot_input(store, lease)?;
    }
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut restoration: Option<Box<crate::checkpoint::storage::restore::RestoreSession>> = None;
    let started = {
        let operation = async {
            if let Some(binding) = machine.record().restore.clone() {
                restoration = Some(binding.claim(&cfg)?);
                machine
                    .restore_reserved(
                        &artifacts,
                        restoration.as_mut().expect("original restore session"),
                    )
                    .await?;
            } else {
                machine.start(&artifacts).await?;
            }
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
        };
        tokio::select! {
            result=operation=>result,
            _=term.recv()=>Err(invalid("native creation interrupted; collecting owned generation").into()),
        }
    };
    let result:Result<()>=match started {
        Ok(_)=>async {
            let endpoint=machine.root.join("control.sock");
            let listener=UnixListener::bind(&endpoint)?;
            std::fs::set_permissions(&endpoint,std::fs::Permissions::from_mode(0o600))?;
            let mut tick=tokio::time::interval(Duration::from_millis(100));
            loop {
                tokio::select! {
                    _=tick.tick()=>{if machine.record().expired()? || machine.exited()? || machine.record().phase=="unknown" {break;}},
                    _=term.recv()=>break,
                    stream=listener.accept()=>{
                        let (stream,_)=stream?;
                        let deadline=machine.record().clone();
                        tokio::select! {
                            result=call(&mut machine,stream,&cfg)=>{if matches!(result,Ok(true)) {return Ok(());}},
                            _=async {loop {if deadline.expired().unwrap_or(true){break;}tokio::time::sleep(Duration::from_millis(50)).await;}}=>break,
                        }
                    }
                }
            }
            let reason=machine.record().error.clone().unwrap_or_else(||"native absolute expiry, stop or VMM exit".into());
            stop_vm(&mut machine,Some(reason)).await
        }.await,
        Err(error)=>{let text=error.to_string();stop_vm(&mut machine,Some(text.clone())).await.and_then(|_|Err(invalid(text).into()))},
    };
    if result.is_err() && machine.record().phase != "vm_collected" {
        let _ = stop_vm(
            &mut machine,
            Some("native supervisor operation failed; fencing owned VM".into()),
        )
        .await;
    }
    if let (Some(session), Err(error)) = (&mut restoration, &result) {
        // All capture/load I/O is on this supervisor's reactor. It has ended
        // before this settlement acknowledgement; the original lease remains
        // held through physical VM collection.
        let _ = session.fail(&error.to_string());
    }
    drop(restoration);
    // Leave only this owned process in its original host group, then remove the
    // positively empty supervisor group. Never move or kill unrelated members.
    if machine.record().phase == "vm_collected" {
        if std::fs::write(original.join("cgroup.procs"), b"0").is_err() {
            // The original worker's service group can disappear while it is
            // down. Only after VMM collection, move this owned helper itself to
            // the stable hierarchy root so its empty group can still be removed.
            validate_original_cgroup(Path::new("/sys/fs/cgroup"))?;
            std::fs::write("/sys/fs/cgroup/cgroup.procs", b"0")?;
        }
        collect_supervisor_cgroup(&cfg, machine.record())?;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lifecycle::{HostCapacity, VmOwner};

    #[tokio::test]
    async fn actual_root_ipc_policy_rejection_preserves_the_source_journal_without_runtime_dispatch()
     {
        if unsafe { libc::geteuid() } != 0 {
            return;
        }
        // The unbooted Machine has no VMM/process/cgroup authority. Real kernel
        // root peer IPC must reject these intents before attempting its API.
        let directory = tempfile::Builder::new()
            .prefix("ghd-")
            .tempdir_in("/var/lib")
            .unwrap();
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        private_directory(&directory.path().join("records")).unwrap();
        let artifact = Artifact {
            path: "/operator/artifact".into(),
            sha256: "a".repeat(64),
            size: 1,
        };
        let resources = ResourceLimits {
            cpu_millis: 1000,
            memory_bytes: 256 * MIB,
            pids: 32,
        };
        let cfg = DriverConfig {
            desktop_rootfs_sha256: None,
            native_volumes: None,
            volume_snapshots: None,
            installation_id: Uuid::new_v4(),
            data_root: directory.path().into(),
            artifacts: BootInput {
                firecracker: artifact.clone(),
                jailer: artifact.clone(),
                kernel: artifact.clone(),
                rootfs: artifact.clone(),
            },
            supervisor: artifact.clone(),
            image: format!("sha256:{}", "a".repeat(64)),
            prepared_images: None,
            checkpoints: Some(crate::checkpoint::CheckpointStorePolicy {
                max_bytes: 2 * 1024 * MIB,
                max_checkpoints: 1,
            }),
            rootfs: None,
            max_resources: resources.clone(),
            capacity: HostCapacity::default(),
            max_ttl_seconds: 300,
        };
        cfg.validate().unwrap();
        let hold = Uuid::new_v4();
        let record = VmJournal {
            volume_boot: None,
            format: 1,
            owner: VmOwner {
                installation_id: cfg.installation_id,
                sandbox_id: Uuid::new_v4(),
                generation: Uuid::new_v4(),
                request_sha256: "a".repeat(64),
                expires_at: Utc::now() + chrono::Duration::seconds(300),
                host_boot_id: boot_id().unwrap(),
                boot_deadline_ns: boottime_ns().unwrap() + 300_000_000_000,
            },
            artifacts: cfg.artifacts.clone(),
            selected_image: None,
            rootfs_boot: None,
            profile_probe_context_sha256: None,
            capture_hold: Some(hold),
            rootfs_hold: None,
            volume_snapshot_hold: None,
            restore: None,
            resources,
            supervisor: None,
            supervisor_cgroup_identity: None,
            vm_cgroup_identity: None,
            vm_root: None,
            root_collection_started: false,
            supervisor_artifact: artifact,
            original_cgroup: "/sys/fs/cgroup".into(),
            process: None,
            phase: "paused".into(),
            ever_ready: true,
            error: None,
            console_tail: String::new(),
            supervisor_stderr_tail: String::new(),
            supervisor_cgroup_events: Default::default(),
        };
        let path = cfg.record_path(record.owner.sandbox_id);
        let original = serde_json::to_vec(&record).unwrap();
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        file.write_all(&original).unwrap();
        file.sync_all().unwrap();
        drop(file);
        let mut machine = Machine::persistent(&cfg, record).unwrap();
        for (operation, expected) in [
            (SupervisorOperation::Resume, ErrorCode::InvalidState),
            (
                SupervisorOperation::CaptureHold {
                    capture: Uuid::new_v4(),
                },
                ErrorCode::Conflict,
            ),
            (
                SupervisorOperation::CaptureHold {
                    capture: Uuid::nil(),
                },
                ErrorCode::InvalidRequest,
            ),
        ] {
            let (server, mut client) = UnixStream::pair().unwrap();
            let mut bytes = serde_json::to_vec(&SupervisorCall {
                owner: machine.record().owner.clone(),
                operation,
            })
            .unwrap();
            bytes.push(b'\n');
            let receive = async move {
                client.write_all(&bytes).await.unwrap();
                let mut reader = BufReader::new(client);
                let bytes = read_frame(&mut reader, 65536).await.unwrap();
                serde_json::from_slice::<SupervisorReply>(&bytes).unwrap()
            };
            let (stopped, reply) = tokio::join!(call(&mut machine, server, &cfg), receive);
            assert!(!stopped.unwrap());
            assert_eq!(reply.generation, machine.generation);
            assert_eq!(reply.error.unwrap().code, expected);
            assert_eq!(machine.record().phase, "paused");
            assert!(machine.record().error.is_none());
            assert_eq!(machine.record().capture_hold, Some(hold));
            assert!(machine.process.is_none());
            assert_eq!(
                std::fs::read(&path).unwrap(),
                original,
                "policy rejection must not write unknown or stop intent"
            );
        }
        // A genuine unavailable runtime still poisons the journal. Status must
        // not turn that Unknown back into Running/Paused before the expiry loop
        // fences the original generation.
        let (server, mut client) = UnixStream::pair().unwrap();
        let mut bytes = serde_json::to_vec(&SupervisorCall {
            owner: machine.record().owner.clone(),
            operation: SupervisorOperation::Pause,
        })
        .unwrap();
        bytes.push(b'\n');
        let receive = async move {
            client.write_all(&bytes).await.unwrap();
            let mut r = BufReader::new(client);
            let b = read_frame(&mut r, 65536).await.unwrap();
            serde_json::from_slice::<SupervisorReply>(&b).unwrap()
        };
        let (_, reply) = tokio::join!(call(&mut machine, server, &cfg), receive);
        assert!(reply.error.is_some());
        assert_eq!(machine.record().phase, "unknown");
        assert!(machine.record().error.is_some());
        let poisoned = std::fs::read(&path).unwrap();
        let (server, mut client) = UnixStream::pair().unwrap();
        let mut bytes = serde_json::to_vec(&SupervisorCall {
            owner: machine.record().owner.clone(),
            operation: SupervisorOperation::Status,
        })
        .unwrap();
        bytes.push(b'\n');
        let receive = async move {
            client.write_all(&bytes).await.unwrap();
            let mut r = BufReader::new(client);
            let b = read_frame(&mut r, 65536).await.unwrap();
            serde_json::from_slice::<SupervisorReply>(&b).unwrap()
        };
        let (stopped, reply) = tokio::join!(call(&mut machine, server, &cfg), receive);
        assert!(!stopped.unwrap());
        assert!(reply.error.is_some());
        assert_eq!(machine.record().phase, "unknown");
        assert_eq!(std::fs::read(&path).unwrap(), poisoned);
        drop(machine);
        let path = directory.path().to_owned();
        directory.close().unwrap();
        assert!(!path.exists());
    }
}
