use super::*;
use crate::{
    api::{PeerIdentity, authenticated_socket},
    kvm::{KvmState, probe_kvm},
    machine::{GuestReport, Machine},
    vsock::read_frame,
};
use async_trait::async_trait;
use goldenhoop_runtime::*;
use std::{os::unix::fs::MetadataExt, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncWriteExt, BufReader},
    sync::{Mutex, RwLock},
};
mod checkpoints;
mod drain;
pub(super) use drain::{observe_drained, observe_drained_journals};
mod fixed_boot;
mod initial_boot;
pub(super) mod managed_volumes;
mod memory_probe;
mod restore_closure;
mod restores;
mod rootfs;
mod rootfs_boot;
mod rootfs_pins;
mod rootfs_probe;
mod volume_probe;
mod volume_snapshot;
mod volume_snapshot_probe;

struct Inner {
    cfg: DriverConfig,
    _installation_lock: File,
    operations: Mutex<()>,
    vm_locks: Mutex<std::collections::HashMap<Uuid, std::sync::Weak<Mutex<()>>>>,
    profile: RwLock<RuntimeProfile>,
    probe_lock: Mutex<()>,
    children: std::sync::Mutex<std::collections::HashMap<Uuid, OwnedChild>>,
    recovered: std::collections::BTreeSet<Uuid>,
    metadata_recovery: metadata::Recovery,
    image_validation: Arc<tokio::sync::Semaphore>,
    volume_work: Arc<Mutex<()>>,
    capture_slot: Arc<tokio::sync::Semaphore>,
    capture_tasks: std::sync::Mutex<Vec<tokio::task::JoinHandle<Result<()>>>>,
}
struct OwnedChild {
    pid: u32,
    child: tokio::process::Child,
    status: Option<String>,
}
enum ChildState {
    NotOwned,
    Running,
    Exited(String),
}
fn probe_context(cfg: &DriverConfig) -> Result<String> {
    let namespace = std::fs::metadata("/proc/self/ns/pid")?;
    let mut digest = Sha256::new();
    digest.update(b"goldenhoop.profile-probe.v1\0");
    digest.update(super::manager::config_sha(cfg)?.as_bytes());
    digest.update(boot_id()?.as_bytes());
    digest.update(namespace.dev().to_le_bytes());
    digest.update(namespace.ino().to_le_bytes());
    Ok(format!("{:x}", digest.finalize()))
}
fn inventory(cfg: &DriverConfig) -> Result<Vec<VmJournal>> {
    let mut records = Vec::new();
    for entry in std::fs::read_dir(cfg.data_root.join("records"))? {
        let path = entry?.path();
        if path.extension().is_none_or(|extension| extension != "json") {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|value| value.to_str())
            .ok_or_else(|| invalid("invalid native record filename"))?;
        let id = Uuid::parse_str(stem)?;
        if id.to_string() != stem {
            return Err(invalid("noncanonical native record filename").into());
        }
        let record: VmJournal = read_json(&cfg.record_path(id))?;
        installation::validate_collected_record(cfg, id, &record)?;
        records.push(record);
    }
    Ok(records)
}

fn recover_records(cfg: &DriverConfig, allow_unconfirmed: bool) -> Result<metadata::Recovery> {
    metadata::recover_entries(
        &cfg.data_root.join("records"),
        &[],
        allow_unconfirmed,
        |name, bytes| {
            let id = name
                .strip_suffix(".json")
                .ok_or_else(|| invalid("pending journal filename differs"))?;
            let parsed = Uuid::parse_str(id)?;
            if parsed.to_string() != id {
                return Err(invalid("pending journal id is not canonical").into());
            }
            let record: VmJournal = serde_json::from_slice(bytes)?;
            installation::validate_collected_record(cfg, parsed, &record)
        },
    )
}

fn supervisor_gone(record: &VmJournal) -> Result<bool> {
    let Some(expected) = &record.supervisor else {
        return Ok(true);
    };
    if expected.boot_id != boot_id()? {
        return Ok(true);
    }
    match std::fs::read_to_string(
        Path::new("/proc")
            .join(expected.pid.to_string())
            .join("stat"),
    ) {
        Ok(stat) => Ok(stat
            .rsplit_once(')')
            .and_then(|(_, rest)| rest.split_whitespace().nth(19))
            .and_then(|ticks| ticks.parse::<u64>().ok())
            .is_some_and(|ticks| ticks != expected.start_ticks)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e.into()),
    }
}

fn physical_absence(cfg: &DriverConfig, record: &VmJournal) -> Result<bool> {
    let paths = cfg.paths(record.owner.generation)?;
    if !super::recovery::absent(&paths.root)?
        || !super::recovery::absent(&paths.vm_cgroup)?
        || !super::recovery::absent(&paths.supervisor_cgroup)?
        || !supervisor_gone(record)?
    {
        return Ok(false);
    }
    match &record.volume_boot {
        None => Ok(true),
        Some(binding) => cfg
            .native_volumes
            .as_ref()
            .ok_or_else(|| invalid("original native VM volume store configuration absent"))?
            .open(cfg.installation_id)?
            .aliases_collected(&record.owner, record.vm_root.as_ref(), binding),
    }
}
#[derive(Clone)]
pub(super) struct NativeEngine {
    inner: Arc<Inner>,
}

fn unavailable(error: impl std::fmt::Display) -> ApiError {
    let _ = error;
    let mut error = ApiError::new(
        ErrorCode::BackendUnavailable,
        "native operation is unconfirmed; reconcile the owned generation",
    );
    error.retryable = false;
    error
}

const VM_HOST_MEMORY_OVERHEAD: u64 = VM_HOST_MEMORY_OVERHEAD_MIB as u64 * MIB;
pub(super) fn native_handle(installation: Uuid, sandbox: Uuid, generation: Uuid) -> RuntimeHandle {
    RuntimeHandle {
        sandbox_id: sandbox,
        profile: PROFILE.into(),
        backend_ref: format!("fc1:{installation}:{generation}"),
    }
}

pub(super) fn profile(cfg: &DriverConfig) -> RuntimeProfile {
    RuntimeProfile {
        id: PROFILE.into(),
        placement: Placement::Local,
        isolation: Isolation::Firecracker,
        availability: Availability::Unverified,
        capabilities: Default::default(),
        code_languages: Default::default(),
        max_resources: cfg.max_resources.clone(),
        max_ttl_seconds: cfg.max_ttl_seconds,
        reason: Some("actual native lifecycle probe has not completed".into()),
    }
}

impl NativeEngine {
    pub(super) async fn create_with_volumes(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        attachments: Vec<goldenhoop_runtime::volumes::ManagedVolumeAttachment>,
    ) -> std::result::Result<RuntimeHandle, ApiError> {
        let binding = self
            .volume_boot_binding(sandbox.id, attachments)
            .map_err(managed_volumes::provider_error)?;
        self.create_with_input(sandbox, request, None, None, None, Some(binding))
            .await
    }

    fn volume_boot_binding(
        &self,
        sandbox: Uuid,
        mut attachments: Vec<goldenhoop_runtime::volumes::ManagedVolumeAttachment>,
    ) -> Result<crate::volumes::VolumeBootBinding> {
        let store = self.managed_store()?;
        attachments.sort_by(|a, b| a.mount_name.cmp(&b.mount_name));
        let mut binding = crate::volumes::VolumeBootBinding {
            store: store.store_id(),
            requests: attachments,
            guest: None,
            restored_references: None,
        };
        binding.validate(self.inner.cfg.installation_id, sandbox)?;
        let mut originals = Vec::with_capacity(binding.requests.len());
        for attachment in &binding.requests {
            let ready = store.observe_ready(&attachment.volume)?;
            let reference: crate::volumes::NativeVolumeReference =
                serde_json::from_value(ready.reference().clone())?;
            if reference.fingerprint()? != attachment.reference_sha256 {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "native original volume reference differs",
                )
                .into());
            }
            originals.push(reference);
        }
        if originals
            .iter()
            .any(crate::volumes::NativeVolumeReference::is_restored)
        {
            binding.restored_references = Some(originals);
            binding.validate(self.inner.cfg.installation_id, sandbox)?;
        }
        Ok(binding)
    }
    async fn check_input(&self, input: &image::Input) -> Result<()> {
        let policy = self
            .inner
            .cfg
            .prepared_images
            .clone()
            .ok_or_else(|| invalid("prepared images are disabled"))?;
        let info = input.info.clone();
        let file = input.file.try_clone()?;
        let permit = self.inner.image_validation.clone().acquire_owned().await?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            policy.validate_input(&info, &file)
        })
        .await??;
        Ok(())
    }
    pub(super) fn validate_prepared_info(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        info: &goldenhoop_images::ReadyImageInfo,
    ) -> Result<()> {
        if request.profile != PROFILE
            || sandbox.profile != PROFILE
            || sandbox.id.is_nil()
            || sandbox.image != request.image
            || request.image != info.reference.to_string()
        {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "prepared image request scope differs",
            )
            .into());
        }
        self.inner
            .cfg
            .prepared_images
            .as_ref()
            .ok_or_else(|| invalid("prepared images are not configured"))?
            .validate_info(info)
    }
    pub(super) async fn create_prepared(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        info: goldenhoop_images::ReadyImageInfo,
        file: File,
        volumes: Vec<goldenhoop_runtime::volumes::ManagedVolumeAttachment>,
    ) -> std::result::Result<RuntimeHandle, ApiError> {
        self.validate_prepared_info(sandbox, request, &info)
            .map_err(|error| {
                error
                    .downcast_ref::<ApiError>()
                    .cloned()
                    .unwrap_or_else(|| unavailable(error))
            })?;
        let volumes = if volumes.is_empty() {
            None
        } else {
            Some(
                self.volume_boot_binding(sandbox.id, volumes)
                    .map_err(managed_volumes::provider_error)?,
            )
        };
        self.create_with_input(
            sandbox,
            request,
            Some(image::Input { info, file }),
            None,
            None,
            volumes,
        )
        .await
    }
    async fn create_with_input(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        input: Option<image::Input>,
        restore_request: Option<&ManagedRestoreRequest>,
        rootfs_request: Option<&RootfsBootRequest>,
        volumes: Option<crate::volumes::VolumeBootBinding>,
    ) -> std::result::Result<RuntimeHandle, ApiError> {
        self.create_with_input_observed(
            sandbox,
            request,
            input,
            restore_request,
            rootfs_request,
            volumes,
        )
        .await
        .map_err(|error| {
            error
                .downcast_ref::<ApiError>()
                .cloned()
                .unwrap_or_else(|| unavailable(error))
        })
    }
    async fn create_with_input_observed(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        input: Option<image::Input>,
        restore_request: Option<&ManagedRestoreRequest>,
        rootfs_request: Option<&RootfsBootRequest>,
        volumes: Option<crate::volumes::VolumeBootBinding>,
    ) -> Result<RuntimeHandle> {
        if request.gpu_count.is_some() || sandbox.gpu_count.is_some() {
            return Err(ApiError::new(
                ErrorCode::UnsupportedCapability,
                "native Firecracker does not allocate GPU devices",
            )
            .into());
        }
        let lock = self.vm_lock(sandbox.id).await;
        let _guard = lock.lock().await;
        let result = async {
            self.require_restore_target_open(sandbox.id)?;
            if volumes.is_some() && (restore_request.is_some() || rootfs_request.is_some()) {
                return Err(
                    invalid("native data volumes require an independent fresh VM boot").into(),
                );
            }
            let restore = match restore_request {
                Some(request) => Some(self.restore_binding(request).await?),
                None => None,
            };
            if rootfs_request.is_some() && (restore.is_some() || input.is_some()) {
                return Err(invalid(
                    "native rootfs boot cannot mix image inputs or memory restoration",
                )
                .into());
            }
            let rootfs = rootfs_request
                .map(|request| self.rootfs_boot_binding(request))
                .transpose()?;
            self.create_owned(sandbox, request, input, restore, rootfs, volumes.clone())
                .await
        }
        .await;
        let digest = match restore_request {
            Some(request) => request.digest(),
            None => match rootfs_request {
                Some(request) => request.digest(),
                None => request_digest(request),
            },
        }
        .and_then(|base| match &volumes {
            Some(binding) => binding.digest(&base),
            None => Ok(base),
        });
        if result.is_err()
            && let Ok(mut record) = self.load(sandbox.id)
            && !record.ever_ready
            && digest.is_ok_and(|digest| digest == record.owner.request_sha256)
        {
            if let Err(error) = &result
                && !self.supervisor_alive(&record).unwrap_or(true)
            {
                let _ = self.retain_dead_supervisor_diagnostics(&mut record, &error.to_string());
            }
            let _ = self.remove_owned(&record).await;
        }
        result
    }
    pub fn connect(cfg: DriverConfig, lock: File) -> Result<Self> {
        cfg.validate()?;
        if unsafe { libc::geteuid() } != 0 {
            return Err(invalid("native driver requires Linux root").into());
        }
        for name in ["vm", "records"] {
            private_directory(&cfg.data_root.join(name))?;
        }
        if let Some(policy) = &cfg.prepared_images {
            policy.staging_directory()?;
        }
        if cfg.checkpoints.is_some() {
            crate::checkpoint::storage::CheckpointStore::open_or_initialize(
                &cfg.checkpoint_config(Uuid::new_v4())?,
            )?;
        }
        if cfg.rootfs.is_some() {
            cfg.rootfs_store()?;
        }
        if let Some(volumes) = &cfg.native_volumes {
            volumes.open(cfg.installation_id)?;
        }
        // Verify the actual helper before granting it root lifecycle authority.
        if digest(trusted_file(&cfg.supervisor.path)?)?
            != (cfg.supervisor.sha256.clone(), cfg.supervisor.size)
        {
            return Err(invalid("native supervisor artifact mismatch").into());
        }
        let metadata_recovery = recover_records(&cfg, true)?;
        let recovered = inventory(&cfg)?
            .into_iter()
            .filter(|record| record.phase != "collected")
            .map(|record| record.owner.sandbox_id)
            .collect();
        let observed = profile(&cfg);
        Ok(Self {
            inner: Arc::new(Inner {
                cfg,
                _installation_lock: lock,
                operations: Mutex::new(()),
                vm_locks: Mutex::new(Default::default()),
                profile: RwLock::new(observed),
                probe_lock: Mutex::new(()),
                children: std::sync::Mutex::new(Default::default()),
                recovered,
                metadata_recovery,
                image_validation: Arc::new(tokio::sync::Semaphore::new(2)),
                volume_work: Arc::new(Mutex::new(())),
                capture_slot: Arc::new(tokio::sync::Semaphore::new(1)),
                capture_tasks: std::sync::Mutex::new(Vec::new()),
            }),
        })
    }
    pub(super) fn recovered_count(&self) -> usize {
        self.inner.recovered.len()
    }
    pub(super) fn metadata_recovery(&self) -> metadata::Recovery {
        self.inner.metadata_recovery.clone()
    }

    /// Authenticate acknowledged live generations independently. An uncertain
    /// or unresponsive generation retains its reservation and journal rather
    /// than preventing unrelated installation operations from becoming ready.
    pub(super) async fn observe_recovery(
        &self,
    ) -> Result<Vec<super::recovery::GenerationRecovery>> {
        let records: Vec<_> = self
            .records()?
            .into_iter()
            .filter(|record| record.phase != "collected")
            .collect();
        if records.len() > self.inner.cfg.capacity.max_vms as usize {
            return Err(invalid("native recovery inventory exceeds configured capacity").into());
        }
        let permits = Arc::new(tokio::sync::Semaphore::new(8));
        let mut tasks = tokio::task::JoinSet::new();
        for record in records {
            let actor = self.clone();
            let permits = permits.clone();
            tasks.spawn(async move {
                let _permit = permits
                    .acquire_owned()
                    .await
                    .map_err(|_| invalid("native recovery observation closed"))?;
                let mut observed = super::recovery::GenerationRecovery {
                    sandbox_id: record.owner.sandbox_id,
                    generation: record.owner.generation,
                    previous_phase: record.phase.clone(),
                    previous_error_sha256: record
                        .error
                        .as_ref()
                        .map(|text| format!("{:x}", Sha256::digest(text.as_bytes()))),
                    observed_state: ObservedState::Unknown,
                    authenticated: false,
                };
                let check = async {
                    if !record.ever_ready
                        || !["running", "paused"].contains(&record.phase.as_str())
                        || record.expired()?
                        || record.process.is_none()
                    {
                        return Err(
                            invalid("native generation requires further reconciliation").into()
                        );
                    }
                    let state = actor
                        .supervisor_call(&record, SupervisorOperation::Status)
                        .await?;
                    if ![ObservedState::Running, ObservedState::Paused].contains(&state) {
                        return Err(
                            invalid("native VMM observation is not running or paused").into()
                        );
                    }
                    Ok::<_, Box<dyn std::error::Error + Send + Sync>>(state)
                };
                if let Ok(Ok(state)) = tokio::time::timeout(Duration::from_secs(3), check).await {
                    observed.observed_state = state;
                    observed.authenticated = true;
                }
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>(observed)
            });
        }
        let mut result = Vec::new();
        while let Some(observed) = tasks.join_next().await {
            result.push(observed.map_err(|_| invalid("native recovery observer failed"))??);
        }
        result.sort_by_key(|record| record.sandbox_id);
        Ok(result)
    }

    async fn vm_lock(&self, id: Uuid) -> Arc<Mutex<()>> {
        let mut locks = self.inner.vm_locks.lock().await;
        locks.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = locks.get(&id).and_then(std::sync::Weak::upgrade) {
            return lock;
        }
        let lock = Arc::new(Mutex::new(()));
        locks.insert(id, Arc::downgrade(&lock));
        lock
    }

    fn load(&self, id: Uuid) -> Result<VmJournal> {
        let record: VmJournal = read_json(&self.inner.cfg.record_path(id))?;
        installation::validate_collected_record(&self.inner.cfg, id, &record)?;
        Ok(record)
    }
    fn child_state(&self, id: Uuid, expected: Option<&ProcessIdentity>) -> Result<ChildState> {
        let mut children = self
            .inner
            .children
            .lock()
            .map_err(|_| invalid("native child registry poisoned"))?;
        let Some(owned) = children.get_mut(&id) else {
            return Ok(ChildState::NotOwned);
        };
        if expected.is_some_and(|identity| identity.pid != owned.pid) {
            return Err(invalid("recorded supervisor differs from actual owned child").into());
        }
        if owned.status.is_none()
            && let Some(status) = owned.child.try_wait()?
        {
            owned.status = Some(status.to_string());
        }
        Ok(match &owned.status {
            Some(status) => ChildState::Exited(status.clone()),
            None => ChildState::Running,
        })
    }
    pub(super) fn reap_children(&self) -> Result<()> {
        let mut children = self
            .inner
            .children
            .lock()
            .map_err(|_| invalid("native child registry poisoned"))?;
        for owned in children.values_mut() {
            if owned.status.is_none()
                && let Some(status) = owned.child.try_wait()?
            {
                owned.status = Some(status.to_string());
            }
        }
        Ok(())
    }

    pub(super) fn children_collected(&self) -> Result<bool> {
        self.reap_children()?;
        Ok(self
            .inner
            .children
            .lock()
            .map_err(|_| invalid("native child registry poisoned"))?
            .values()
            .all(|owned| owned.status.is_some()))
    }

    fn handle(&self, record: &VmJournal) -> RuntimeHandle {
        native_handle(
            record.owner.installation_id,
            record.owner.sandbox_id,
            record.owner.generation,
        )
    }
    fn for_handle(&self, handle: &RuntimeHandle) -> Result<VmJournal> {
        let record = self.load(handle.sandbox_id)?;
        if handle.profile != PROFILE || self.handle(&record).backend_ref != handle.backend_ref {
            return Err(invalid("native handle generation or installation mismatch").into());
        }
        Ok(record)
    }
    fn records(&self) -> Result<Vec<VmJournal>> {
        inventory(&self.inner.cfg)
    }

    fn admit(&self, resources: &ResourceLimits, disk_bytes: u64) -> Result<()> {
        let mut cpu = u64::from(resources.cpu_millis);
        let mut memory = resources
            .memory_bytes
            .checked_add(VM_HOST_MEMORY_OVERHEAD + super::manager::memory_budget(&self.inner.cfg))
            .ok_or_else(|| invalid("native reservation overflow"))?;
        if let Some(policy) = &self.inner.cfg.prepared_images {
            memory = memory
                .checked_add(policy.staging_bytes)
                .ok_or_else(|| invalid("native staging reservation overflow"))?;
        }
        let mut disk = disk_bytes;
        let mut count = 1u32;
        for record in self.records()? {
            if record.phase != "collected" {
                cpu = cpu
                    .checked_add(u64::from(record.resources.cpu_millis))
                    .ok_or_else(|| invalid("native CPU reservation overflow"))?;
                memory = memory
                    .checked_add(record.resources.memory_bytes)
                    .and_then(|n| n.checked_add(VM_HOST_MEMORY_OVERHEAD))
                    .ok_or_else(|| invalid("native memory reservation overflow"))?;
                count = count
                    .checked_add(1)
                    .ok_or_else(|| invalid("native VM reservation overflow"))?;
                disk = disk
                    .checked_add(record.artifacts.rootfs.size)
                    .ok_or_else(|| invalid("native disk reservation overflow"))?;
            }
        }
        if cpu > u64::from(self.inner.cfg.capacity.cpu_millis)
            || memory > self.inner.cfg.capacity.memory_bytes
            || count > self.inner.cfg.capacity.max_vms
            || self
                .inner
                .cfg
                .prepared_images
                .as_ref()
                .is_some_and(|policy| disk > policy.disk_budget_bytes)
        {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "native installation capacity is reserved",
            )
            .into());
        }
        Ok(())
    }

    fn prepare_supervisor_group(&self, record: &mut VmJournal) -> Result<()> {
        let group = self
            .inner
            .cfg
            .paths(record.owner.generation)?
            .supervisor_cgroup;
        std::fs::create_dir(&group)?;
        let group = super::cgroup::Group::capture(&group)?;
        record.supervisor_cgroup_identity = Some(group.identity());
        atomic_json(&self.inner.cfg.record_path(record.owner.sandbox_id), record)?;
        // Persist the actual object before limits, membership or child launch.
        for (file, value) in [
            ("cpu.max", "100000 100000"),
            ("memory.max", "134217728"),
            ("memory.swap.max", "0"),
            ("pids.max", "8"),
        ] {
            group.write(file, value.as_bytes())?;
            if group.read(file)?.trim() != value {
                return Err(invalid("supervisor cgroup budget readback mismatch").into());
            }
        }
        Ok(())
    }

    fn spawn_supervisor(
        &self,
        record: &VmJournal,
        input: Option<File>,
    ) -> Result<tokio::process::Child> {
        if let Some(binding) = &record.rootfs_boot {
            self.inner
                .cfg
                .rootfs_store()?
                .dispatch_boot(&binding.target)?;
        }
        let group = self
            .inner
            .cfg
            .paths(record.owner.generation)?
            .supervisor_cgroup;
        let group = super::cgroup::recorded(
            &group,
            record.supervisor_cgroup_identity.as_ref(),
            &record.owner,
        )?
        .ok_or_else(|| invalid("supervisor cgroup missing"))?;
        let tasks = group.file("cgroup.procs", true)?;
        let descriptor = tasks.as_raw_fd();
        let lock = self.inner._installation_lock.as_raw_fd();
        let stderr = OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(
                self.inner
                    .cfg
                    .data_root
                    .join("records")
                    .join(format!("{}.supervisor.log", record.owner.sandbox_id)),
            )?;
        let metadata = stderr.metadata()?;
        if !metadata.is_file() || metadata.uid() != 0 || metadata.mode() & 0o077 != 0 {
            return Err(invalid("native supervisor diagnostic file ownership mismatch").into());
        }
        let mut command = tokio::process::Command::new(&record.supervisor_artifact.path);
        let inherited = input
            .as_ref()
            .map(|file| {
                let fd = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 3) };
                if fd < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(unsafe { File::from_raw_fd(fd) })
                }
            })
            .transpose()?;
        let input_descriptor = inherited.as_ref().map(AsRawFd::as_raw_fd);
        command
            .arg("supervise")
            .arg("--config")
            .arg(self.inner.cfg.data_root.join("config.json"))
            .arg("--sandbox")
            .arg(record.owner.sandbox_id.to_string())
            .arg("--generation")
            .arg(record.owner.generation.to_string())
            .env_clear()
            .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
            .env("LANG", "C.UTF-8")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(stderr);
        if let Some(fd) = input_descriptor {
            command.arg("--image-fd").arg(fd.to_string());
        }
        // SAFETY: only async-signal-safe Linux syscalls execute after fork. The
        // inherited CLOEXEC installation lease fences restart until cgroup join.
        unsafe {
            command.pre_exec(move || {
                if libc::fcntl(lock, libc::F_GETFD, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::write(descriptor, b"0".as_ptr().cast(), 1) != 1 {
                    return Err(io::Error::last_os_error());
                }
                if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                    return Err(io::Error::last_os_error());
                }
                if let Some(fd) = input_descriptor
                    && libc::fcntl(fd, libc::F_SETFD, 0) != 0
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Ok(command.spawn()?)
    }

    async fn supervisor_call(
        &self,
        record: &VmJournal,
        operation: SupervisorOperation,
    ) -> Result<ObservedState> {
        let expected = record
            .supervisor
            .as_ref()
            .ok_or_else(|| invalid("native supervisor identity is not recorded"))?;
        let fd = track_process(expected)?;
        if expected.uid != 0
            || expected.executable_sha256 != self.inner.cfg.supervisor.sha256
            || record.supervisor_artifact != self.inner.cfg.supervisor
            || pidfd_exited(&fd)?
        {
            return Err(invalid("native supervisor is not live and authenticated").into());
        }
        let group = self
            .inner
            .cfg
            .paths(record.owner.generation)?
            .supervisor_cgroup;
        let _group = super::cgroup::recorded(
            &group,
            record.supervisor_cgroup_identity.as_ref(),
            &record.owner,
        )?
        .ok_or_else(|| invalid("supervisor cgroup missing"))?;
        let _membership = super::reaper::group_child(expected.pid, Some(&group), false)?
            .ok_or_else(|| invalid("native supervisor generation group is absent"))?;
        let path = self
            .inner
            .cfg
            .paths(record.owner.generation)?
            .root
            .join("control.sock");
        tokio::time::timeout(Duration::from_secs(10), async {
            let stream = authenticated_socket(
                &path,
                PeerIdentity {
                    pid: expected.pid,
                    uid: 0,
                    instance: record.owner.generation,
                },
            )
            .await?;
            let mut stream = BufReader::new(stream);
            let mut bytes = serde_json::to_vec(&SupervisorCall {
                owner: record.owner.clone(),
                operation,
            })?;
            bytes.push(b'\n');
            stream.get_mut().write_all(&bytes).await?;
            let frame = read_frame(&mut stream, 65536).await?;
            let reply: SupervisorReply = serde_json::from_slice(&frame)?;
            if reply.generation != record.owner.generation {
                return Err(invalid("native supervisor response generation mismatch").into());
            }
            if let Some(error) = reply.error {
                return Err(error.into());
            }
            Ok(reply.state)
        })
        .await
        .map_err(|_| invalid("native supervisor exchange is uncertain"))?
    }

    async fn wait_ready(
        &self,
        id: Uuid,
        child: Option<tokio::process::Child>,
    ) -> Result<RuntimeHandle> {
        if let Some(child) = child {
            let pid = child
                .id()
                .ok_or_else(|| invalid("native child PID missing"))?;
            let mut children = self
                .inner
                .children
                .lock()
                .map_err(|_| invalid("native child registry poisoned"))?;
            if children.contains_key(&id) {
                return Err(invalid("native child already tracked").into());
            }
            children.insert(
                id,
                OwnedChild {
                    pid,
                    child,
                    status: None,
                },
            );
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
        loop {
            let record = self.load(id)?;
            if record.expired()? {
                return Err(invalid("native sandbox expired during creation").into());
            }
            if ["vm_collected", "collected", "unknown"].contains(&record.phase.as_str()) {
                return Err(invalid(
                    record
                        .error
                        .unwrap_or_else(|| "native creation did not complete".into()),
                )
                .into());
            }
            if record.phase == "running"
                && self
                    .supervisor_call(&record, SupervisorOperation::Status)
                    .await
                    .is_ok_and(|state| state == ObservedState::Running)
            {
                return Ok(self.handle(&record));
            }
            if let ChildState::Exited(status) = self.child_state(id, record.supervisor.as_ref())? {
                return Err(invalid(format!(
                    "native supervisor exited during creation: {status}"
                ))
                .into());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(invalid(
                    "native creation deadline; generation retained for reconciliation",
                )
                .into());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn create_owned(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        mut input: Option<image::Input>,
        restore: Option<RestoreBinding>,
        rootfs_boot: Option<RootfsBootBinding>,
        volume_boot: Option<crate::volumes::VolumeBootBinding>,
    ) -> Result<RuntimeHandle> {
        let cfg = &self.inner.cfg;
        let original_restore = (restore.is_some() || rootfs_boot.is_some())
            && cfg.record_path(sandbox.id).try_exists()?;
        if request.profile != PROFILE
            || sandbox.profile != PROFILE
            || request.image != sandbox.image
            || sandbox.id.is_nil()
            || sandbox.resources != request.resources
            || request.network != NetworkPolicy::default()
            || request.child_budget.is_some()
            || request.feature_limit.is_some()
            || request.ttl_seconds == 0
            || request.ttl_seconds > cfg.max_ttl_seconds
            || !original_restore && sandbox.expires_at <= Utc::now()
            || sandbox.created_at > Utc::now()
            || sandbox.desired_state != DesiredState::Running
            || sandbox.expires_at - sandbox.created_at
                != chrono::Duration::seconds(request.ttl_seconds as i64)
            || sandbox.expires_at - sandbox.created_at
                > chrono::Duration::seconds(cfg.max_ttl_seconds as i64)
        {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "native sandbox request does not match the configured image, limits or lifetime",
            )
            .into());
        }
        let mut supported = std::collections::BTreeSet::from([
            Capability::Commands,
            Capability::Files,
            Capability::Pause,
            Capability::NetworkIsolation,
        ]);
        let observed = self.inner.profile.read().await;
        for capability in [
            Capability::MemorySnapshot,
            Capability::RootfsSnapshot,
            Capability::TemplateStartup,
        ] {
            if volume_boot.is_none() && observed.capabilities.contains(&capability) {
                supported.insert(capability);
            }
        }
        if volume_boot.is_some()
            && !request.volumes.is_empty()
            && observed.capabilities.contains(&Capability::VolumeSnapshot)
        {
            supported.insert(Capability::VolumeSnapshot);
        }
        drop(observed);
        if let Some(binding) = &volume_boot {
            supported.insert(Capability::ManagedVolumes);
            if !request.volumes.is_empty() {
                goldenhoop_protocol::validate_volume_mounts(&request.volumes)?;
                if binding.requests.len() != request.volumes.len()
                    || !request.volumes.iter().all(|mount| {
                        binding.requests.iter().any(|original| {
                            mount.volume_id == original.volume.volume
                                && mount.mount_name == original.mount_name
                                && mount.read_only == original.read_only
                        })
                    })
                {
                    return Err(ApiError::new(
                        ErrorCode::InvalidRequest,
                        "native volume mounts differ from the original request",
                    )
                    .into());
                }
            }
        } else if !request.volumes.is_empty() {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "native boot has no original volume bindings",
            )
            .into());
        }
        if request
            .required_capabilities
            .iter()
            .any(|capability| !supported.contains(capability))
        {
            return Err(ApiError::new(
                ErrorCode::UnsupportedCapability,
                "native requested capability has no implemented driver path",
            )
            .into());
        }
        validate_resources(&request.resources, &cfg.max_resources).map_err(|_| {
            ApiError::new(
                ErrorCode::InvalidRequest,
                "native resource bounds or memory granularity are invalid",
            )
        })?;
        let digest = match &restore {
            Some(restore) => ManagedRestoreRequest {
                sandbox: sandbox.clone(),
                request: request.clone(),
                reference: restore.intent.reference.clone(),
                restoration: restore.intent.restoration,
                expected_source: restore.expected_source.clone(),
            }
            .digest()?,
            None => match &rootfs_boot {
                Some(binding) => binding.target.request_sha256.clone(),
                None => request_digest(request)?,
            },
        };
        let digest = match &volume_boot {
            Some(binding) => {
                binding.validate(cfg.installation_id, sandbox.id)?;
                if restore.is_some() || rootfs_boot.is_some() || binding.guest.is_some() {
                    return Err(invalid("native initial volume boot intent differs").into());
                }
                binding.digest(&digest)?
            }
            None => digest,
        };
        let path = cfg.record_path(sandbox.id);
        if path.try_exists()? {
            let mut record = self.load(sandbox.id)?;
            if record.volume_boot.is_some() != volume_boot.is_some()
                || record
                    .volume_boot
                    .as_ref()
                    .zip(volume_boot.as_ref())
                    .is_some_and(|(a, b)| !a.same_intent(b))
            {
                return Err(
                    ApiError::new(ErrorCode::Conflict, "native VM volume intent differs").into(),
                );
            }
            if record.rootfs_boot.is_some() != rootfs_boot.is_some()
                || record
                    .rootfs_boot
                    .as_ref()
                    .zip(rootfs_boot.as_ref())
                    .is_some_and(|(a, b)| !a.same(b).unwrap_or(false))
            {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "native rootfs target boot intent differs",
                )
                .into());
            }
            if record.restore.is_some() != restore.is_some()
                || record
                    .restore
                    .as_ref()
                    .zip(restore.as_ref())
                    .is_some_and(|(a, b)| a != b)
            {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "native target boot/restore intent differs",
                )
                .into());
            }
            let expected_image = if let Some(binding) = &record.rootfs_boot {
                cfg.rootfs_image_name(&binding.manifest.intent.origin)?
            } else if let Some(binding) = &record.restore {
                cfg.memory_image_name(binding.intent.rootfs_origin.as_ref())?
            } else {
                record
                    .selected_image
                    .as_ref()
                    .map(|image| image.reference.to_string())
                    .unwrap_or_else(|| cfg.image.clone())
            };
            if record.owner.request_sha256 != digest
                || record.owner.expires_at != sandbox.expires_at
                || request.image != expected_image
                || input.as_ref().is_some_and(|input| {
                    record
                        .selected_image
                        .as_ref()
                        .is_none_or(|selected| selected.reference != input.info.reference)
                })
            {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "native sandbox identity already has a different intent",
                )
                .into());
            }
            if record.phase == "collected" || record.phase == "vm_collected" {
                if rootfs_boot.is_some() && !record.ever_ready {
                    return Err(ApiError::new(ErrorCode::InvalidState,
                        "rootfs target closed without acknowledged readiness; its identity remains spent").into());
                }
                if restore.is_some() || rootfs_boot.is_some() {
                    return Ok(self.handle(&record));
                }
                return Err(ApiError::new(
                    ErrorCode::InvalidState,
                    "collected native generations cannot be recreated",
                )
                .into());
            }
            if restore.is_none()
                && record.supervisor.is_none()
                && record.phase == "reserved"
                && !self.inner.recovered.contains(&sandbox.id)
                && (record.selected_image.is_none() || input.is_some())
            {
                if let Some(input) = &input {
                    self.check_input(input).await?;
                }
                let paths = cfg.paths(record.owner.generation)?;
                if !paths.root.try_exists()?
                    && !paths.vm_cgroup.try_exists()?
                    && supervisor::cgroup_empty(&paths.supervisor_cgroup)?
                {
                    if paths.supervisor_cgroup.try_exists()? {
                        supervisor::collect_supervisor_cgroup(cfg, &record)?;
                    }
                    self.prepare_supervisor_group(&mut record)?;
                    let descriptor = if let Some(binding) = &rootfs_boot {
                        Some(self.rootfs_supervisor_input(binding).await?)
                    } else {
                        input.take().map(|input| input.file)
                    };
                    let child = self.spawn_supervisor(&record, descriptor)?;
                    return self.wait_ready(sandbox.id, Some(child)).await;
                }
            }
            return self.wait_ready(sandbox.id, None).await;
        }
        if let Some(input) = &input {
            if request.image != input.info.reference.to_string() {
                return Err(ApiError::new(
                    ErrorCode::InvalidRequest,
                    "prepared image reference differs from request",
                )
                .into());
            }
            self.check_input(input).await?;
        } else if request.image != cfg.image && rootfs_boot.is_none() && restore.is_none() {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "native new image requires a verified private input",
            )
            .into());
        }
        if rootfs_boot.is_some() && (restore.is_some() || input.is_some()) {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "rootfs boot cannot mix prepared input or memory restoration",
            )
            .into());
        }
        if let Some(binding) = &restore
            && (input.is_some()
                || request.image != cfg.memory_image_name(binding.intent.rootfs_origin.as_ref())?)
        {
            return Err(invalid(
                "memory restoration cannot mix an ordinary prepared input or another image",
            )
            .into());
        }
        let restored_artifacts = restore
            .as_ref()
            .map(|binding| cfg.memory_restore_artifacts(binding))
            .transpose()?;
        if probe_kvm().state != KvmState::Ready {
            return Err(invalid("actual KVM is unavailable").into());
        }
        let admission = self.inner.operations.lock().await;
        if let Some(binding) = &restore {
            // Admission serializes native reservations. An earlier immutable
            // journal consumes this capture even before its supervisor starts;
            // competing native targets therefore fail before any allocation.
            if self.records()?.iter().any(|record| {
                record.restore.as_ref().is_some_and(|original| {
                    original.intent.reference.capture == binding.intent.reference.capture
                })
            }) {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "checkpoint already belongs to an original native target",
                )
                .into());
            }
            crate::checkpoint::storage::CheckpointStore::open_or_initialize(
                &cfg.checkpoint_config(binding.intent.reference.capture)?,
            )?
            .require_fresh_native_target(&binding.intent.reference)?;
        }
        let disk_bytes = input
            .as_ref()
            .map(|input| input.info.manifest.disk.size_bytes)
            .or_else(|| {
                rootfs_boot
                    .as_ref()
                    .map(|binding| binding.manifest.disk.size_bytes)
            })
            .or_else(|| {
                restored_artifacts
                    .as_ref()
                    .map(|artifacts| artifacts.rootfs.size)
            })
            .unwrap_or(cfg.artifacts.rootfs.size);
        self.admit(&request.resources, disk_bytes)?;
        let generation = restore
            .as_ref()
            .map(|r| r.intent.generation)
            .or_else(|| {
                rootfs_boot
                    .as_ref()
                    .map(|binding| binding.target.generation)
            })
            .unwrap_or_else(Uuid::new_v4);
        let paths = cfg.paths(generation)?;
        if paths.root.try_exists()?
            || paths.vm_cgroup.try_exists()?
            || paths.supervisor_cgroup.try_exists()?
        {
            return Err(invalid("native generation path already exists").into());
        }
        let remaining = (sandbox.expires_at - Utc::now()).to_std()?;
        let deadline = boottime_ns()?
            .checked_add(u64::try_from(remaining.as_nanos())?)
            .ok_or_else(|| invalid("native absolute deadline overflow"))?;
        let mut record = VmJournal {
            format: 1,
            owner: VmOwner {
                installation_id: cfg.installation_id,
                sandbox_id: sandbox.id,
                generation,
                request_sha256: digest,
                expires_at: sandbox.expires_at,
                host_boot_id: boot_id()?,
                boot_deadline_ns: deadline,
            },
            artifacts: match &input {
                Some(input) => cfg.selected_artifacts(generation, &input.info)?,
                None => match &rootfs_boot {
                    Some(binding) => cfg.rootfs_boot_artifacts(binding)?,
                    None => restored_artifacts
                        .clone()
                        .unwrap_or_else(|| cfg.artifacts.clone()),
                },
            },
            selected_image: input.as_ref().map(|input| input.info.clone()),
            rootfs_boot,
            volume_boot,
            capture_hold: None,
            rootfs_hold: None,
            volume_snapshot_hold: None,
            restore,
            profile_probe_context_sha256: None,
            resources: request.resources.clone(),
            supervisor: None,
            supervisor_cgroup_identity: None,
            vm_cgroup_identity: None,
            vm_root: None,
            root_collection_started: false,
            supervisor_artifact: cfg.supervisor.clone(),
            original_cgroup: supervisor::original_cgroup()?,
            process: None,
            phase: "reserved".into(),
            ever_ready: false,
            error: None,
            console_tail: String::new(),
            supervisor_stderr_tail: String::new(),
            supervisor_cgroup_events: Default::default(),
        };
        record.validate(cfg, sandbox.id)?;
        atomic_json(&path, &record)?;
        let launch = async {
            let descriptor = if let Some(binding) = &record.rootfs_boot {
                Some(self.rootfs_supervisor_input(binding).await?)
            } else {
                input.take().map(|input| input.file)
            };
            self.prepare_supervisor_group(&mut record)?;
            self.spawn_supervisor(&record, descriptor)
        }
        .await;
        drop(admission);
        match launch {
            Ok(child) => self.wait_ready(sandbox.id, Some(child)).await,
            Err(error) => {
                let _ = self.collect_dead(&record).await;
                Err(error)
            }
        }
    }

    fn supervisor_alive(&self, record: &VmJournal) -> Result<bool> {
        let Some(expected) = &record.supervisor else {
            return Ok(false);
        };
        if expected.uid != 0
            || expected.executable_sha256 != self.inner.cfg.supervisor.sha256
            || record.supervisor_artifact != self.inner.cfg.supervisor
        {
            return Err(invalid("native supervisor artifact or root identity differs").into());
        }
        match super::reaper::recorded(expected)? {
            Some(target) => target.authenticated_live(expected),
            None => Ok(false),
        }
    }

    fn retain_dead_supervisor_diagnostics(
        &self,
        record: &mut VmJournal,
        error: &str,
    ) -> Result<()> {
        if self.supervisor_alive(record)? {
            return Err(invalid("live supervisor retains exclusive journal writes").into());
        }
        let group = self
            .inner
            .cfg
            .paths(record.owner.generation)?
            .supervisor_cgroup;
        for name in [
            "memory.current",
            "memory.peak",
            "memory.events.local",
            "memory.stat",
            "io.stat",
            "pids.events",
            "cpu.stat",
        ] {
            match File::open(group.join(name)) {
                Ok(file) => {
                    let mut text = String::new();
                    file.take(8193).read_to_string(&mut text)?;
                    if text.len() > 8192 {
                        return Err(
                            invalid("supervisor resource event observation exceeds limit").into(),
                        );
                    }
                    record.supervisor_cgroup_events.insert(name.into(), text);
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound && !group.try_exists()? => (),
                Err(e) => return Err(e.into()),
            }
        }
        let path = self
            .inner
            .cfg
            .data_root
            .join("records")
            .join(format!("{}.supervisor.log", record.owner.sandbox_id));
        match trusted_file(&path) {
            Ok(mut file) => {
                use std::io::{Seek, SeekFrom};
                let length = file.metadata()?.len();
                file.seek(SeekFrom::Start(length.saturating_sub(16384)))?;
                let mut bytes = Vec::new();
                file.take(16384).read_to_end(&mut bytes)?;
                record.supervisor_stderr_tail = String::from_utf8_lossy(&bytes).into();
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
        if record.error.is_none() {
            record.error = Some(error.chars().take(2048).collect());
        }
        atomic_json(&self.inner.cfg.record_path(record.owner.sandbox_id), record)
    }

    fn physical_absence(&self, record: &VmJournal) -> Result<bool> {
        if matches!(
            self.child_state(record.owner.sandbox_id, record.supervisor.as_ref())?,
            ChildState::Running
        ) {
            return Ok(false);
        }
        physical_absence(&self.inner.cfg, record)
    }

    async fn settle_collected(&self, record: &VmJournal) -> Result<()> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            if matches!(
                self.child_state(record.owner.sandbox_id, record.supervisor.as_ref())?,
                ChildState::NotOwned
            ) && !supervisor_gone(record)?
                && let Some(identity) = &record.supervisor
                && let Some(target) = super::reaper::recorded(identity)?
            {
                let _ = target.collected()?;
            }
            // After an acknowledged stop, wait for the original identity's
            // actual absence. Its /proc/exe can disappear before exit/reaping;
            // this read-only wait must not reauthenticate a running service.
            if supervisor_gone(record)? {
                supervisor::collect_supervisor_cgroup(&self.inner.cfg, record)?;
                if self.physical_absence(record)? {
                    self.close_collected_restore(record).await?;
                    let mut updated = self.load(record.owner.sandbox_id)?;
                    if updated.owner != record.owner {
                        return Err(invalid("native generation changed during collection").into());
                    }
                    updated.phase = "collected".into();
                    atomic_json(
                        &self.inner.cfg.record_path(record.owner.sandbox_id),
                        &updated,
                    )?;
                    self.close_collected_volume_snapshot(&updated)?;
                    self.close_collected_rootfs_boot(&updated).await?;
                    self.inner
                        .children
                        .lock()
                        .map_err(|_| invalid("native child registry poisoned"))?
                        .remove(&record.owner.sandbox_id);
                    return Ok(());
                }
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(
                    invalid("native supervisor/process/filesystem collection unconfirmed").into(),
                );
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn collect_dead(&self, record: &VmJournal) -> Result<()> {
        if matches!(
            self.child_state(record.owner.sandbox_id, record.supervisor.as_ref())?,
            ChildState::Running
        ) {
            return Err(invalid(
                "owned supervisor is still preparing; refresh its durable identity before recovery",
            )
            .into());
        }
        if self.supervisor_alive(record)? {
            return Err(invalid("live native supervisor must own collection").into());
        }
        if let Some(identity) = &record.supervisor {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            loop {
                // Refresh the owned child wait first, then use a descriptor-bound
                // nonchild observation. An exited but unreaped writer is live
                // authority for neither journal mutation nor root collection.
                self.child_state(record.owner.sandbox_id, Some(identity))?;
                if let Some(target) = super::reaper::recorded(identity)? {
                    let _ = target.collected()?;
                }
                if super::reaper::process_absent(identity)? {
                    break;
                }
                if tokio::time::Instant::now() >= deadline {
                    return Err(invalid("original supervisor reaping unconfirmed").into());
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
        let mut machine = Machine::recover_for_collection(&self.inner.cfg, record.clone())?;
        let mut report = GuestReport::empty(record.owner.generation);
        machine.collect(&mut report).await?;
        self.settle_collected(record).await
    }

    async fn remove_owned(&self, record: &VmJournal) -> Result<()> {
        if record.phase == "vm_collected" && self.physical_absence(record)? {
            return self.settle_collected(record).await;
        }
        if self.physical_absence(record)? {
            return self.settle_collected(record).await;
        }
        if self.supervisor_alive(record)? {
            if ["reserved", "preparing", "launch_intent", "tracked"]
                .contains(&record.phase.as_str())
            {
                if matches!(
                    self.child_state(record.owner.sandbox_id, record.supervisor.as_ref())?,
                    ChildState::NotOwned
                ) {
                    return Err(invalid("unacknowledged adopted supervisor must settle its original effect before stop").into());
                }
                let identity = record
                    .supervisor
                    .as_ref()
                    .ok_or_else(|| invalid("native supervisor identity missing"))?;
                let fd = track_process(identity)?;
                let group = self
                    .inner
                    .cfg
                    .paths(record.owner.generation)?
                    .supervisor_cgroup;
                let _group = super::cgroup::recorded(
                    &group,
                    record.supervisor_cgroup_identity.as_ref(),
                    &record.owner,
                )?
                .ok_or_else(|| invalid("supervisor cgroup missing"))?;
                let _membership = super::reaper::group_child(identity.pid, Some(&group), false)?
                    .ok_or_else(|| invalid("owned supervisor generation group is absent"))?;
                let result = unsafe {
                    libc::syscall(
                        libc::SYS_pidfd_send_signal,
                        fd.as_raw_fd(),
                        libc::SIGTERM,
                        std::ptr::null::<libc::siginfo_t>(),
                        0,
                    )
                };
                if result < 0 && io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH) {
                    return Err(io::Error::last_os_error().into());
                }
                return self.settle_collected(record).await;
            }
            let result = self
                .supervisor_call(record, SupervisorOperation::Stop)
                .await;
            if result.is_err() && self.supervisor_alive(record)? {
                return Err(
                    invalid("native stop response is uncertain; supervisor retained").into(),
                );
            }
            self.settle_collected(record).await
        } else {
            self.collect_dead(record).await
        }
    }

    pub async fn reap_expired(&self) -> std::result::Result<Vec<Uuid>, ApiError> {
        let mut collected = Vec::new();
        let mut errors = false;
        for record in self.records().map_err(unavailable)? {
            if record.phase != "collected" && record.expired().map_err(unavailable)? {
                let lock = self.vm_lock(record.owner.sandbox_id).await;
                let _guard = lock.lock().await;
                match self.remove_owned(&record).await {
                    Ok(()) => collected.push(record.owner.sandbox_id),
                    Err(_) => errors = true,
                }
            }
        }
        if errors {
            return Err(unavailable(
                "some expired native generations remain unconfirmed",
            ));
        }
        Ok(collected)
    }

    async fn live_agent(&self, record: &VmJournal) -> Result<crate::agent::AgentClient> {
        if record.expired()?
            || record.phase != "running"
            || !record.ever_ready
            || record.capture_hold.is_some()
            || record.rootfs_hold.is_some()
            || record.volume_snapshot_hold.is_some()
        {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "native generation is not live for agent dispatch",
            )
            .into());
        }
        if self
            .supervisor_call(record, SupervisorOperation::Status)
            .await?
            != ObservedState::Running
        {
            return Err(invalid("native VMM is not running").into());
        }
        let machine = Machine::recover(&self.inner.cfg, self.load(record.owner.sandbox_id)?)?;
        let agent = machine.agent()?;
        let info = agent.control_info().await?;
        machine.validate_volume_guest(&info)?;
        if info.pids != record.resources.pids || record.expired()? {
            return Err(invalid("native guest limits or absolute lifetime mismatch").into());
        }
        Ok(agent)
    }
}

#[async_trait]
impl RuntimeDriver for NativeEngine {
    async fn probe(&self) -> RuntimeProfile {
        let _probe_guard = self.inner.probe_lock.lock().await;
        let memory_recovered = self.inner.cfg.checkpoints.is_some()
            && matches!(
                tokio::time::timeout(
                    Duration::from_secs(90),
                    self.collect_interrupted_memory_probes(),
                )
                .await,
                Ok(Ok(()))
            );
        let rootfs_recovered = self.inner.cfg.rootfs.is_some()
            && matches!(
                tokio::time::timeout(
                    Duration::from_secs(90),
                    self.collect_interrupted_rootfs_probes(),
                )
                .await,
                Ok(Ok(()))
            );
        let mut result = profile(&self.inner.cfg);
        let id = Uuid::new_v4();
        let now = Utc::now();
        let mut request = CreateSandbox::new(PROFILE, self.inner.cfg.image.clone());
        request.resources = ResourceLimits {
            cpu_millis: self.inner.cfg.max_resources.cpu_millis.min(1000),
            memory_bytes: self.inner.cfg.max_resources.memory_bytes.min(256 * MIB),
            pids: self.inner.cfg.max_resources.pids.min(32),
        };
        request.ttl_seconds = self.inner.cfg.max_ttl_seconds.min(240);
        let sandbox = Sandbox {
            gpu_count: None,
            id,
            profile: PROFILE.into(),
            image: request.image.clone(),
            state: SandboxState::Pending,
            desired_state: DesiredState::Running,
            cleanup: CleanupState::Pending,
            created_at: now,
            expires_at: now + chrono::Duration::seconds(request.ttl_seconds as i64),
            observed_at: None,
            resources: request.resources.clone(),
            metadata: Default::default(),
            reason: None,
        };
        let check = async {
            let handle = self.create(&sandbox, &request).await?;
            let agent_request = AgentRequest::WriteFile {
                path: "native-profile-probe".into(),
                data_base64: "bmF0aXZl".into(),
            };
            self.rpc(&handle, &agent_request).await?;
            if !matches!(self.rpc(&handle,&AgentRequest::ReadFile{path:"native-profile-probe".into(),max_bytes:32}).await?,AgentResponse::File{data_base64} if data_base64=="bmF0aXZl")
            {
                return Err(invalid("native probe file result mismatch").into());
            }
            let job = Uuid::new_v4();
            let nonce = Uuid::new_v4().to_string();
            let script = format!(
                "import os\nassert os.getuid()==1000\nassert sorted(os.listdir('/sys/class/net'))==['lo']\nprint({nonce:?},flush=True)"
            );
            let mut command = CommandSpec::new(["python3", "-c", &script]);
            command.timeout_seconds = 10;
            command.max_output_bytes = 4096;
            self.rpc(&handle, &AgentRequest::Start { id: job, command })
                .await?;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
            loop {
                let AgentResponse::Execution(execution) = self
                    .rpc(&handle, &AgentRequest::Inspect { id: job })
                    .await?
                else {
                    return Err(invalid("native execution result shape mismatch").into());
                };
                if execution.state.is_terminal() {
                    if execution.state != ExecutionState::Succeeded
                        || execution.exit_code != Some(0)
                        || execution.cleanup != CleanupState::Complete
                    {
                        return Err(
                            invalid("native execution or descendants did not complete").into()
                        );
                    }
                    break;
                }
                if tokio::time::Instant::now() >= deadline {
                    return Err(invalid("native command probe deadline").into());
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let AgentResponse::Events(events) = self
                .rpc(&handle, &AgentRequest::Events { id: job, after: 0 })
                .await?
            else {
                return Err(invalid("native event result shape mismatch").into());
            };
            use base64::Engine;
            let mut stdout = Vec::new();
            for event in events
                .iter()
                .filter(|event| event.kind == EventKind::Stdout)
            {
                if event.execution_id != job || event.data["encoding"] != "base64" {
                    return Err(invalid("native stdout identity mismatch").into());
                }
                stdout.extend(
                    base64::engine::general_purpose::STANDARD.decode(
                        event.data["data"]
                            .as_str()
                            .ok_or_else(|| invalid("native stdout bytes missing"))?,
                    )?,
                );
            }
            if String::from_utf8(stdout)?.trim() != nonce {
                return Err(invalid("native command stdout nonce mismatch").into());
            }
            self.pause(&handle).await?;
            if self.inspect(&handle).await?.state != ObservedState::Paused {
                return Err(invalid("native pause not observed").into());
            }
            self.resume(&handle).await?;
            self.remove(&handle).await?;
            Ok(())
        };
        let checked: Result<()> = check.await.and_then(|()| {
            let mut record = self.load(id)?;
            record.profile_probe_context_sha256 = Some(probe_context(&self.inner.cfg)?);
            record.validate(&self.inner.cfg, id)?;
            atomic_json(&self.inner.cfg.record_path(id), &record)
        });
        // Resource exhaustion is not loss of support for already-running VMs.
        // Reuse only an actual completed full probe for this exact config/boot,
        // and resample an authenticated live generation without mutating it.
        let recovered_probe = async {
            if !checked.as_ref().err().is_some_and(|error| {
                error
                    .downcast_ref::<ApiError>()
                    .is_some_and(|error| error.code == ErrorCode::QuotaExceeded)
            }) || self.inner.cfg.record_path(id).try_exists()?
                || probe_kvm().state != KvmState::Ready
            {
                return Ok::<bool, Box<dyn std::error::Error + Send + Sync>>(false);
            }
            let expected = probe_context(&self.inner.cfg)?;
            let boot = boot_id()?;
            if !self.records()?.iter().any(|record| {
                record.owner.host_boot_id == boot
                    && record.profile_probe_context_sha256.as_deref() == Some(expected.as_str())
            }) {
                return Ok(false);
            }
            Ok(self.observe_recovery().await?.iter().any(|observed| {
                observed.authenticated
                    && matches!(
                        observed.observed_state,
                        ObservedState::Running | ObservedState::Paused
                    )
            }))
        }
        .await
        .unwrap_or(false);
        if checked.is_ok() || recovered_probe {
            result.availability = Availability::Available;
            result.reason = None;
            result.capabilities.extend([
                Capability::Commands,
                Capability::Files,
                Capability::Pause,
                Capability::NetworkIsolation,
            ]);
            if self.inner.cfg.checkpoints.is_some() && memory_recovered {
                match self.probe_memory().await {
                    Ok(()) => {
                        result.capabilities.insert(Capability::MemorySnapshot);
                    }
                    Err(_) => {
                        result.reason = Some(
                            "basic native lifecycle verified; actual memory continuation or its collection is unconfirmed"
                                .into(),
                        );
                    }
                }
            } else if self.inner.cfg.checkpoints.is_some() {
                result.reason = Some(
                    "basic native lifecycle verified; an interrupted memory probe still requires collection"
                        .into(),
                );
            }
            if self.inner.cfg.rootfs.is_some() {
                let checked = rootfs_recovered && self.probe_rootfs().await.is_ok();
                if checked {
                    result.capabilities.insert(Capability::RootfsSnapshot);
                    if self.template_startup_probed().await.unwrap_or(false) {
                        result.capabilities.insert(Capability::TemplateStartup);
                    }
                } else {
                    let reason = if rootfs_recovered {
                        "actual rootfs capture/inspection/independent boot or its collection is unconfirmed"
                    } else {
                        "an interrupted rootfs probe still requires collection"
                    };
                    result.reason = Some(match result.reason.take() {
                        Some(previous) => format!("{previous}; {reason}"),
                        None => format!("basic native lifecycle verified; {reason}"),
                    });
                }
            }
            if self.inner.cfg.native_volumes.is_some() {
                if self.probe_managed_volumes().await.is_ok() {
                    result.capabilities.insert(Capability::ManagedVolumes);
                    if self.inner.cfg.volume_snapshots.is_some() {
                        if self.probe_volume_snapshots().await.is_ok() {
                            result.capabilities.insert(Capability::VolumeSnapshot);
                        } else {
                            let reason = "actual volume capture, independent restore, or original collection is unconfirmed";
                            result.reason = Some(match result.reason.take() {
                                Some(previous) => format!("{previous}; {reason}"),
                                None => format!("basic native lifecycle verified; {reason}"),
                            });
                        }
                    }
                } else {
                    let reason =
                        "actual managed volume read, write, mount or collection is unconfirmed";
                    result.reason = Some(match result.reason.take() {
                        Some(previous) => format!("{previous}; {reason}"),
                        None => format!("basic native lifecycle verified; {reason}"),
                    });
                }
            }
        } else {
            let lock = self.vm_lock(id).await;
            let _guard = lock.lock().await;
            if let Ok(record) = self.load(id) {
                let _ = self.remove_owned(&record).await;
            }
            result.availability = Availability::Unavailable;
            result.reason =
                Some("actual native create/agent/pause/resume/collection probe failed".into());
        }
        *self.inner.profile.write().await = result.clone();
        result
    }
    async fn create(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
    ) -> std::result::Result<RuntimeHandle, ApiError> {
        self.create_with_input(sandbox, request, None, None, None, None)
            .await
    }
    async fn inspect(
        &self,
        handle: &RuntimeHandle,
    ) -> std::result::Result<RuntimeObservation, ApiError> {
        let lock = self.vm_lock(handle.sandbox_id).await;
        let _guard = lock.lock().await;
        let record = self.for_handle(handle).map_err(unavailable)?;
        let state = if self.physical_absence(&record).map_err(unavailable)? {
            ObservedState::Missing
        } else if self.supervisor_alive(&record).map_err(unavailable)? {
            self.supervisor_call(&record, SupervisorOperation::Status)
                .await
                .map_err(|error| {
                    crate::volumes::retryable_metadata_error(error.as_ref())
                        .unwrap_or_else(|| unavailable(error))
                })?
        } else {
            ObservedState::Unknown
        };
        Ok(RuntimeObservation {
            state,
            exit_code: None,
            oom_killed: None,
            observed_at: Utc::now(),
        })
    }
    async fn remove(&self, handle: &RuntimeHandle) -> std::result::Result<(), ApiError> {
        let lock = self.vm_lock(handle.sandbox_id).await;
        let _guard = lock.lock().await;
        let record = self.for_handle(handle).map_err(unavailable)?;
        self.remove_owned(&record).await.map_err(unavailable)
    }
    async fn discover(&self) -> std::result::Result<Vec<RuntimeHandle>, ApiError> {
        let _guard = self.inner.operations.lock().await;
        Ok(self
            .records()
            .map_err(unavailable)?
            .iter()
            .filter(|record| record.phase != "collected")
            .map(|record| self.handle(record))
            .collect())
    }
    async fn pause(&self, handle: &RuntimeHandle) -> std::result::Result<(), ApiError> {
        let lock = self.vm_lock(handle.sandbox_id).await;
        let _guard = lock.lock().await;
        let record = self.for_handle(handle).map_err(unavailable)?;
        if record.expired().map_err(unavailable)? {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "native sandbox lifetime elapsed",
            ));
        }
        self.supervisor_call(&record, SupervisorOperation::Pause)
            .await
            .map_err(|error| {
                error
                    .downcast_ref::<ApiError>()
                    .cloned()
                    .unwrap_or_else(|| unavailable(error))
            })?;
        Ok(())
    }
    async fn resume(&self, handle: &RuntimeHandle) -> std::result::Result<(), ApiError> {
        let lock = self.vm_lock(handle.sandbox_id).await;
        let _guard = lock.lock().await;
        let record = self.for_handle(handle).map_err(unavailable)?;
        if record.capture_hold.is_some()
            || record.rootfs_hold.is_some()
            || record.volume_snapshot_hold.is_some()
        {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "captured source cannot resume",
            ));
        }
        if record.expired().map_err(unavailable)? {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "native sandbox lifetime elapsed",
            ));
        }
        self.supervisor_call(&record, SupervisorOperation::Resume)
            .await
            .map_err(|error| {
                error
                    .downcast_ref::<ApiError>()
                    .cloned()
                    .unwrap_or_else(|| unavailable(error))
            })?;
        Ok(())
    }
}

#[async_trait]
impl AgentTransport for NativeEngine {
    async fn rpc(
        &self,
        handle: &RuntimeHandle,
        request: &AgentRequest,
    ) -> std::result::Result<AgentResponse, ApiError> {
        self.rpc_reply(handle, request).await?.into_result()
    }
    async fn rpc_reply(
        &self,
        handle: &RuntimeHandle,
        request: &AgentRequest,
    ) -> std::result::Result<AgentReply, ApiError> {
        let lock = self.vm_lock(handle.sandbox_id).await;
        let _guard = lock.lock().await;
        let record = self.for_handle(handle).map_err(unavailable)?;
        let agent = self.live_agent(&record).await.map_err(|error| {
            error
                .downcast_ref::<ApiError>()
                .cloned()
                .unwrap_or_else(|| unavailable(error))
        })?;
        let reply = agent
            .rpc_reply(request)
            .await
            .map_err(|error| error.error)?;
        if record.expired().map_err(unavailable)?
            || !self.supervisor_alive(&record).map_err(unavailable)?
        {
            return Err(unavailable("native response arrived after absolute expiry"));
        }
        Ok(reply)
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::*;

    struct Fixture {
        directory: tempfile::TempDir,
        cfg: DriverConfig,
        request: CreateSandbox,
        sandbox: Sandbox,
        record: VmJournal,
        engine: NativeEngine,
    }

    fn fixture() -> Fixture {
        let directory = tempfile::Builder::new()
            .prefix("gm-")
            .tempdir_in("/var/lib")
            .unwrap();
        let artifact_path = PathBuf::from("/usr/bin/true");
        let (sha256, size) = digest(trusted_file(&artifact_path).unwrap()).unwrap();
        let artifact = Artifact {
            path: artifact_path,
            sha256,
            size,
        };
        let supervisor_path = PathBuf::from("/usr/bin/sleep");
        let (sha256, size) = digest(trusted_file(&supervisor_path).unwrap()).unwrap();
        let resources = ResourceLimits {
            cpu_millis: 500,
            memory_bytes: 256 * MIB,
            pids: 32,
        };
        let cfg = DriverConfig {
            desktop_rootfs_sha256: None,
            native_volumes: None,
            volume_snapshots: None,
            installation_id: Uuid::new_v4(),
            data_root: directory.path().join("d"),
            artifacts: BootInput {
                firecracker: artifact.clone(),
                jailer: artifact.clone(),
                kernel: artifact.clone(),
                rootfs: artifact.clone(),
            },
            image: format!("sha256:{}", artifact.sha256),
            checkpoints: None,
            prepared_images: None,
            supervisor: Artifact {
                path: supervisor_path,
                sha256,
                size,
            },
            rootfs: None,
            max_resources: resources.clone(),
            capacity: HostCapacity::default(),
            max_ttl_seconds: 300,
        };
        let mut request = CreateSandbox::new(PROFILE, cfg.image.clone());
        request.resources = resources.clone();
        request.ttl_seconds = 120;
        let now = Utc::now();
        let id = Uuid::new_v4();
        let generation = Uuid::new_v4();
        let sandbox = Sandbox {
            gpu_count: None,
            id,
            profile: PROFILE.into(),
            image: cfg.image.clone(),
            state: SandboxState::Pending,
            desired_state: DesiredState::Running,
            cleanup: CleanupState::Pending,
            created_at: now,
            expires_at: now + chrono::Duration::seconds(120),
            observed_at: None,
            resources: resources.clone(),
            metadata: Default::default(),
            reason: None,
        };
        let lease = metadata::claim_installation(&cfg.data_root, cfg.installation_id).unwrap();
        for name in ["records", "vm"] {
            private_directory(&cfg.data_root.join(name)).unwrap();
        }
        let record = VmJournal {
            volume_boot: None,
            format: 1,
            owner: VmOwner {
                installation_id: cfg.installation_id,
                sandbox_id: id,
                generation,
                request_sha256: request_digest(&request).unwrap(),
                expires_at: sandbox.expires_at,
                host_boot_id: boot_id().unwrap(),
                boot_deadline_ns: boottime_ns().unwrap() + 120_000_000_000,
            },
            artifacts: cfg.artifacts.clone(),
            selected_image: None,
            rootfs_boot: None,
            capture_hold: None,
            rootfs_hold: None,
            volume_snapshot_hold: None,
            restore: None,
            profile_probe_context_sha256: None,
            resources,
            supervisor: None,
            supervisor_cgroup_identity: None,
            vm_cgroup_identity: None,
            vm_root: None,
            root_collection_started: false,
            supervisor_artifact: cfg.supervisor.clone(),
            original_cgroup: supervisor::original_cgroup().unwrap(),
            process: None,
            phase: "reserved".into(),
            ever_ready: false,
            error: None,
            console_tail: String::new(),
            supervisor_stderr_tail: String::new(),
            supervisor_cgroup_events: Default::default(),
        };
        atomic_json(&cfg.record_path(id), &record).unwrap();
        let engine = NativeEngine::connect(cfg.clone(), lease).unwrap();
        Fixture {
            directory,
            cfg,
            request,
            sandbox,
            record,
            engine,
        }
    }

    #[tokio::test]
    async fn recovered_unacknowledged_intent_never_replays_or_signals_on_create_error() {
        if unsafe { libc::geteuid() } != 0 {
            return;
        }
        let Fixture {
            directory,
            cfg,
            request,
            sandbox,
            record,
            engine,
        } = fixture();
        let id = sandbox.id;
        let paths = cfg.paths(record.owner.generation).unwrap();
        assert!(
            !paths.root.exists() && !paths.vm_cgroup.exists() && !paths.supervisor_cgroup.exists()
        );
        let snapshot = std::fs::read(cfg.record_path(id)).unwrap();
        let observed = engine.observe_recovery().await.unwrap();
        assert_eq!(observed.len(), 1);
        assert!(!observed[0].authenticated && observed[0].observed_state == ObservedState::Unknown);
        let outcome = tokio::time::timeout(
            Duration::from_millis(80),
            engine.create_owned(&sandbox, &request, None, None, None, None),
        )
        .await;
        let unchanged = std::fs::read(cfg.record_path(id)).unwrap() == snapshot;
        let absent =
            !paths.root.exists() && !paths.vm_cgroup.exists() && !paths.supervisor_cgroup.exists();
        let no_children = engine.inner.children.lock().unwrap().is_empty();
        // The fixture uses no KVM and grants no runtime capability. If a
        // regression dispatched its inert helper, use only normal owned drain.
        if !absent || !no_children {
            let handle = engine.handle(&record);
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            loop {
                let _ = engine.reap_children();
                if engine.remove(&handle).await.is_ok() {
                    break;
                }
                if tokio::time::Instant::now() >= deadline {
                    let retained = directory.keep();
                    panic!(
                        "unexpected owned dispatch retained for reconciliation: {}",
                        retained.display()
                    );
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
        assert!(
            outcome.is_err(),
            "must wait for the original effect instead of replaying create"
        );
        assert!(
            unchanged && absent && no_children,
            "recovery dispatched or rewrote an unacknowledged reservation"
        );
        assert_eq!(
            engine.inner.profile.read().await.availability,
            Availability::Unverified
        );

        // This real process is intentionally absent from this engine's owned
        // child registry, as a previous manager's supervisor would be. The
        // fixture parent still owns its final kill/wait; no KVM is involved.
        let mut child = tokio::process::Command::new(&cfg.supervisor.path)
            .arg("60")
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let identity = process_identity(child.id().unwrap()).unwrap();
        let mut pending = record.clone();
        pending.supervisor = Some(identity.clone());
        pending.phase = "preparing".into();
        atomic_json(&cfg.record_path(id), &pending).unwrap();
        let snapshot = std::fs::read(cfg.record_path(id)).unwrap();
        let mut expired = sandbox.clone();
        expired.created_at = Utc::now() - chrono::Duration::seconds(121);
        expired.expires_at = expired.created_at + chrono::Duration::seconds(120);
        let result =
            tokio::time::timeout(Duration::from_secs(2), engine.create(&expired, &request)).await;
        let preserved = child.try_wait().unwrap().is_none()
            && std::fs::read(cfg.record_path(id)).unwrap() == snapshot;
        child.kill().await.unwrap();
        child.wait().await.unwrap();
        assert!(super::super::reaper::process_absent(&identity).unwrap());
        assert!(result.is_ok_and(|value| value.is_err()));
        assert!(
            preserved,
            "a rejected create retry signalled or rewrote an unacknowledged adopted supervisor"
        );
        drop(engine);
        let path = directory.path().to_owned();
        directory.close().unwrap();
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn closed_initial_boot_requires_exact_intent_and_physical_absence() {
        if unsafe { libc::geteuid() } != 0 {
            return;
        }
        let Fixture {
            directory,
            cfg,
            request,
            sandbox,
            mut record,
            engine,
        } = fixture();
        let mut unknown = sandbox.clone();
        unknown.id = Uuid::new_v4();
        for original in [&unknown, &sandbox] {
            assert!(
                engine
                    .observe_initial_boot_closure(original, &request, vec![])
                    .await
                    .unwrap()
                    .is_none()
            );
        }

        let path = cfg.record_path(sandbox.id);
        record.phase = "collected".into();
        atomic_json(&path, &record).unwrap();
        assert!(engine.discover().await.unwrap().is_empty());
        let mut foreign = request.clone();
        foreign.metadata.insert("request".into(), "changed".into());
        let mut changed_deadline = sandbox.clone();
        changed_deadline.expires_at += chrono::Duration::seconds(1);
        for (target, input) in [(&sandbox, &foreign), (&changed_deadline, &request)] {
            assert_eq!(
                engine
                    .observe_initial_boot_closure(target, input, vec![])
                    .await
                    .unwrap_err()
                    .code,
                ErrorCode::Conflict
            );
        }
        let vm_root = cfg.paths(record.owner.generation).unwrap().root;
        std::fs::create_dir(&vm_root).unwrap();
        let still_present = engine
            .observe_initial_boot_closure(&sandbox, &request, vec![])
            .await;
        assert!(vm_root.is_dir());
        std::fs::remove_dir(vm_root).unwrap();
        assert_eq!(
            still_present.unwrap_err().code,
            ErrorCode::BackendUnavailable
        );

        record.phase = "vm_collected".into();
        atomic_json(&path, &record).unwrap();
        assert_eq!(
            engine
                .observe_initial_boot_closure(&sandbox, &request, vec![])
                .await
                .unwrap(),
            Some(InitialBootClosure {
                handle: engine.handle(&record),
                ever_ready: false
            })
        );
        assert_eq!(engine.load(sandbox.id).unwrap().phase, "collected");

        drop(engine);
        let path = directory.path().to_owned();
        directory.close().unwrap();
        assert!(!path.exists());
    }
}
