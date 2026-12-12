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
mod collection;
mod creation;
mod drain;
#[cfg(test)]
mod recovery_tests;
mod runtime;
mod supervision;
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
