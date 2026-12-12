//! Owned, jailed hardware bootstrap. This private gate is deliberately separate
//! from public driver capability registration and snapshot/restore acceptance.
use std::{
    collections::BTreeSet,
    fs::{File, OpenOptions},
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use goldenhoop_protocol::{
    AgentRequest, AgentResponse, CleanupState, CommandSpec, EventKind, ExecutionState,
};
use serde::{Deserialize, Serialize};
use tokio::{io::AsyncReadExt, process::Child, task::JoinHandle};
use uuid::Uuid;

mod bootstrap;
#[cfg(test)]
mod cgroup_tests;
mod checkpoint;
mod collection;
mod mounts;
mod restore;
mod rootfs;
mod volume_snapshot;
pub use restore::{RestoreProbeConfig, RestoreProbeReport, validate_restore};
pub use rootfs::RootfsCapturePolicy;
#[cfg(test)]
mod root_tests;
pub use checkpoint::CheckpointCaptureReport;

use crate::{
    agent::AgentClient,
    api::{ApiClient, PeerIdentity},
    kvm::{KvmState, probe_kvm},
    lifecycle::{DriverConfig, MIB, VmJournal, atomic_json},
    models::*,
};

const VMM_UID: u32 = 10000;
const MAX_LOG: usize = 64 * 1024;
const BOOT_ARGS: &str =
    "console=ttyS0 reboot=k panic=1 pci=off root=/dev/vda rw init=/sbin/goldenhoop-init";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub path: PathBuf,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BootInput {
    pub firecracker: Artifact,
    pub jailer: Artifact,
    pub kernel: Artifact,
    pub rootfs: Artifact,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessObservation {
    pub pid: u32,
    pub start_ticks: u64,
    pub boot_id: String,
    pub executable_sha256: String,
    pub uid: u32,
    pub namespace_pid: u32,
    pub namespace_isolated: bool,
    pub network_namespace_isolated: bool,
    pub no_new_privileges: bool,
    pub effective_capabilities: String,
    pub seccomp_mode: u32,
}

#[derive(Debug, Serialize)]
pub struct GuestReport {
    pub generation: Uuid,
    pub passed: bool,
    pub guest_started: bool,
    pub checks: Vec<String>,
    pub process: Option<ProcessObservation>,
    pub cleanup: CleanupState,
    pub root_absent: bool,
    pub cgroup_absent: bool,
    pub vmm_reaped: bool,
    pub error: Option<String>,
    pub console: String,
    pub console_truncated: bool,
    pub runtime_profile_published: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checkpoint: Option<CheckpointCaptureReport>,
}

impl GuestReport {
    pub(crate) fn empty(generation: Uuid) -> Self {
        Self {
            generation,
            passed: false,
            guest_started: false,
            checks: Vec::new(),
            process: None,
            cleanup: CleanupState::Unknown,
            root_absent: false,
            cgroup_absent: false,
            vmm_reaped: false,
            error: None,
            console: String::new(),
            console_truncated: false,
            runtime_profile_published: false,
            checkpoint: None,
        }
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
type ConsoleTask = JoinHandle<io::Result<(Vec<u8>, bool)>>;

pub(crate) fn trusted_file(path: &Path) -> io::Result<File> {
    if !path.is_absolute() {
        return Err(invalid("artifact path is not absolute"));
    }
    // Every ancestor is trusted as well: O_NOFOLLOW on the final component alone
    // cannot protect against an unprivileged replacement of an ancestor.
    let mut ancestor = path.parent();
    while let Some(directory) = ancestor {
        let metadata = std::fs::symlink_metadata(directory)?;
        if !metadata.is_dir() || metadata.uid() != 0 || metadata.mode() & 0o022 != 0 {
            return Err(invalid(
                "artifact ancestor is not root-owned and private from writers",
            ));
        }
        ancestor = directory.parent();
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.uid() != 0 || metadata.mode() & 0o022 != 0 {
        return Err(invalid("artifact is not a trusted regular file"));
    }
    Ok(file)
}

pub(crate) fn digest(input: File) -> io::Result<(String, u64)> {
    crate::fileio::digest(input)
}

fn copy_artifact(artifact: &Artifact, destination: &Path, mode: u32) -> io::Result<()> {
    if artifact.sha256.len() != 64
        || !artifact
            .sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || artifact.size == 0
        || artifact.size > 16 * 1024 * 1024 * 1024
    {
        return Err(invalid("invalid artifact digest or length"));
    }
    crate::fileio::copy(
        trusted_file(&artifact.path)?,
        destination,
        &artifact.sha256,
        artifact.size,
        mode,
    )
}

/// Minted only while the owning machine is closing, after positive original
/// VMM/cgroup collection. This type has no deserialization or public constructor.
pub(crate) struct VolumeVmGone {
    owner: crate::lifecycle::VmOwner,
    root: Option<crate::lifecycle::root::Receipt>,
    process: Option<crate::lifecycle::ProcessIdentity>,
    cgroup: PathBuf,
}
impl VolumeVmGone {
    pub(crate) fn owner(&self) -> &crate::lifecycle::VmOwner {
        &self.owner
    }
    pub(crate) fn root(&self) -> Option<&crate::lifecycle::root::Receipt> {
        self.root.as_ref()
    }
    pub(crate) fn verify(&self) -> Result<()> {
        if std::fs::read_to_string("/proc/sys/kernel/random/boot_id")?.trim()
            != self.owner.host_boot_id
            || !crate::lifecycle::recovery::absent(&self.cgroup)?
        {
            return Err(
                invalid("original volume VM boot or cgroup collection is unconfirmed").into(),
            );
        }
        if let Some(process) = &self.process
            && !crate::lifecycle::reaper::process_absent(process)?
        {
            return Err(invalid("original volume VMM is still present").into());
        }
        if let Some(root) = &self.root
            && root.producer != crate::lifecycle::process_identity(std::process::id())?
            && !crate::lifecycle::reaper::process_absent(&root.producer)?
        {
            return Err(invalid("original volume VM producer remains present").into());
        }
        Ok(())
    }
}

pub(crate) struct Machine {
    pub(crate) generation: Uuid,
    pub(crate) root: PathBuf,
    pub(crate) jail: PathBuf,
    cgroup: PathBuf,
    root_handle: Option<crate::lifecycle::root::Root>,
    cgroup_handle: Option<crate::lifecycle::cgroup::Group>,
    launcher: Option<Child>,
    launcher_pid: Option<u32>,
    pidfd: Option<OwnedFd>,
    candidate_pid: Option<u32>,
    pub(crate) process: Option<ProcessObservation>,
    console: Option<ConsoleTask>,
    persistent: Option<(PathBuf, VmJournal)>,
    browser_sandbox: bool,
    resources: goldenhoop_protocol::ResourceLimits,
    recovered: bool,
    rootfs_input: Option<File>,
    volume_store: Option<(Uuid, crate::volumes::NativeVolumeStoreConfig)>,
    volume_mounts: Option<crate::volumes::NativeNamedVolumeBoot>,
    rootfs_boot_lease: Option<(
        crate::rootfs::storage::RootfsStore,
        crate::rootfs::storage::RootfsReadLease,
    )>,
}

impl Machine {
    fn new() -> Self {
        Self::for_generation(Uuid::new_v4())
    }
    fn for_generation(generation: Uuid) -> Self {
        let name = format!("ghv-{}", &generation.simple().to_string()[..8]);
        // Guest disks belong on persistent host storage, not the small /run tmpfs.
        let root = Path::new("/var/lib").join(&name);
        let jail = root
            .join("j/firecracker")
            .join(generation.to_string())
            .join("root");
        Self {
            generation,
            jail,
            root,
            cgroup: Path::new("/sys/fs/cgroup").join(name),
            root_handle: None,
            cgroup_handle: None,
            launcher: None,
            launcher_pid: None,
            pidfd: None,
            candidate_pid: None,
            process: None,
            console: None,
            persistent: None,
            browser_sandbox: false,
            resources: goldenhoop_protocol::ResourceLimits {
                cpu_millis: 1000,
                memory_bytes: 256 * MIB,
                pids: 256,
            },
            recovered: false,
            rootfs_input: None,
            volume_store: None,
            volume_mounts: None,
            rootfs_boot_lease: None,
        }
    }

    pub(crate) fn persistent(cfg: &DriverConfig, journal: VmJournal) -> Result<Self> {
        let paths = cfg.paths(journal.owner.generation)?;
        let mut machine = Self::new();
        machine.generation = journal.owner.generation;
        machine.root = paths.root;
        machine.jail = paths.jail;
        machine.cgroup = paths.vm_cgroup;
        machine.resources = journal.resources.clone();
        // Only a direct boot of the operator-pinned desktop may provision
        // Chromium's namespace sandbox. A copied or prepared disk cannot opt in.
        machine.browser_sandbox = cfg.desktop_rootfs_sha256.as_ref()
            == Some(&journal.artifacts.rootfs.sha256)
            && journal.selected_image.is_none()
            && journal.rootfs_boot.is_none()
            && journal.volume_boot.is_none();
        machine.volume_store = cfg
            .native_volumes
            .clone()
            .map(|config| (cfg.installation_id, config));
        machine.persistent = Some((cfg.record_path(journal.owner.sandbox_id), journal));
        Ok(machine)
    }

    pub(crate) fn record(&self) -> &VmJournal {
        &self.persistent.as_ref().expect("persistent machine").1
    }

    pub(crate) fn prepared_input(&mut self, file: File) -> Result<()> {
        if self.recovered
            || self.rootfs_input.is_some()
            || self
                .persistent
                .as_ref()
                .is_none_or(|(_, record)| record.selected_image.is_none())
        {
            return Err(
                invalid("prepared input does not match a fresh selected generation").into(),
            );
        }
        self.rootfs_input = Some(file);
        Ok(())
    }
    pub(crate) fn rootfs_boot_input(
        &mut self,
        store: crate::rootfs::storage::RootfsStore,
        lease: crate::rootfs::storage::RootfsReadLease,
    ) -> Result<()> {
        let binding = self
            .record()
            .rootfs_boot
            .as_ref()
            .ok_or_else(|| invalid("native rootfs binding absent"))?;
        if self.recovered
            || self.rootfs_input.is_some()
            || self.rootfs_boot_lease.is_some()
            || self.record().selected_image.is_some()
            || self.record().restore.is_some()
            || binding.manifest.reference().map_err(invalid)?
                != lease.manifest.reference().map_err(invalid)?
        {
            return Err(invalid("rootfs source lease does not match a fresh native target").into());
        }
        self.rootfs_input = Some(lease.file().try_clone()?);
        self.rootfs_boot_lease = Some((store, lease));
        Ok(())
    }
    pub(crate) fn record_error(&mut self, message: String) -> Result<()> {
        let (_, record) = self.persistent.as_mut().expect("persistent machine");
        record.error = Some(message);
        self.set_phase("unknown")
    }

    pub(crate) fn record_console(&mut self, text: &str) -> Result<()> {
        let (_, record) = self.persistent.as_mut().expect("persistent machine");
        let mut start = text.len().saturating_sub(16 * 1024);
        while !text.is_char_boundary(start) {
            start += 1;
        }
        record.console_tail = text[start..].into();
        let phase = record.phase.clone();
        self.set_phase(&phase)
    }

    pub(crate) fn recover(cfg: &DriverConfig, journal: VmJournal) -> Result<Self> {
        Self::recover_inner(cfg, journal, false)
    }

    pub(crate) fn recover_for_collection(cfg: &DriverConfig, journal: VmJournal) -> Result<Self> {
        Self::recover_inner(cfg, journal, true)
    }

    fn recover_inner(cfg: &DriverConfig, journal: VmJournal, collection: bool) -> Result<Self> {
        journal.validate(cfg, journal.owner.sandbox_id)?;
        let mut machine = Self::persistent(cfg, journal)?;
        machine.recovered = true;
        machine.root_handle = crate::lifecycle::root::Root::recorded(
            &machine.root,
            machine.record().vm_root.as_ref(),
            machine.generation,
            machine.record().supervisor.as_ref(),
        )?;
        if let Some(root) = &machine.root_handle {
            if root.receipt().producer.executable_sha256 != cfg.supervisor.sha256 {
                return Err(invalid("VM root creator executable differs").into());
            }
            if collection {
                root.fence_producer()?;
            }
            machine.check_root_marker(collection)?;
        }
        if machine.cgroup.try_exists()? {
            machine.cgroup_handle = crate::lifecycle::cgroup::recorded(
                &machine.cgroup,
                machine.record().vm_cgroup_identity.as_ref(),
                &machine.record().owner,
            )?;
        }
        let pid = if let Some(process) = &machine.record().process {
            let expected = crate::lifecycle::ProcessIdentity {
                pid: process.pid,
                start_ticks: process.start_ticks,
                boot_id: process.boot_id.clone(),
                executable_sha256: process.executable_sha256.clone(),
                uid: process.uid,
            };
            if crate::lifecycle::reaper::process_absent(&expected)? {
                None
            } else {
                Some(process.pid)
            }
        } else if !collection
            && machine.root_handle.is_some()
            && machine.jail.join("firecracker.pid").try_exists()?
        {
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(machine.jail.join("firecracker.pid"))?;
            if !file.metadata()?.is_file() || file.metadata()?.len() > 16 {
                return Err(invalid("invalid recovered VMM PID file").into());
            }
            let mut text = String::new();
            file.take(17).read_to_string(&mut text)?;
            if text.is_empty() {
                None
            } else {
                Some(text.parse::<u32>()?)
            }
        } else {
            None
        };
        if let Some(pid) = pid {
            if Path::new("/proc").join(pid.to_string()).try_exists()?
                && machine.record().owner.host_boot_id == crate::lifecycle::boot_id()?
            {
                let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
                if fd < 0 {
                    return Err(io::Error::last_os_error().into());
                }
                let descriptor = unsafe { OwnedFd::from_raw_fd(fd as i32) };
                if crate::lifecycle::pidfd_exited(&descriptor)? && collection {
                    // A zombie still needs its real parent to reap it; never
                    // authenticate it from an executable link which has gone.
                    machine.process = machine.record().process.clone();
                    return Ok(machine);
                }
                let observed =
                    machine.observe(pid, &machine.record().artifacts.firecracker.sha256)?;
                machine.process = Some(observed);
                machine.pidfd = Some(descriptor);
                machine.candidate_pid = Some(pid);
            } else if !collection
                && let Some(group) = &machine.cgroup_handle
                && !group.empty()?
            {
                return Err(invalid("missing recorded VMM with populated cgroup").into());
            }
        }
        Ok(machine)
    }

    pub(crate) fn api(&self) -> Result<ApiClient> {
        let process = self
            .process
            .as_ref()
            .ok_or_else(|| invalid("VMM process not tracked"))?;
        if self.exited()? {
            return Err(invalid("VMM has exited").into());
        }
        self.observe(process.pid, &self.record().artifacts.firecracker.sha256)?;
        Ok(ApiClient::new(
            self.jail.join("api.sock"),
            PeerIdentity {
                pid: process.pid,
                uid: VMM_UID,
                instance: self.generation,
            },
            Duration::from_secs(3),
        )?)
    }

    pub(crate) fn agent(&self) -> Result<AgentClient> {
        Ok(AgentClient::new(
            self.api()?,
            self.jail.join("vsock.sock"),
            52,
            Duration::from_secs(3),
        )?)
    }

    pub(crate) fn set_phase(&mut self, phase: &str) -> Result<()> {
        let input = self.record().artifacts.clone();
        self.journal(&input, phase)
    }

    pub(crate) fn hold_capture(&mut self, capture: Uuid) -> Result<()> {
        if capture.is_nil()
            || self.record().rootfs_hold.is_some()
            || self.record().volume_snapshot_hold.is_some()
            || self.record().capture_hold.is_some_and(|id| id != capture)
        {
            return Err(invalid("native capture hold differs from the original intent").into());
        }
        let (_, record) = self.persistent.as_mut().expect("persistent machine");
        record.capture_hold = Some(capture);
        let phase = record.phase.clone();
        self.set_phase(&phase)
    }

    pub(crate) fn hold_rootfs(&mut self, capture: Uuid) -> Result<()> {
        if capture.is_nil()
            || self.record().capture_hold.is_some()
            || self.record().volume_snapshot_hold.is_some()
            || self.record().rootfs_hold.is_some_and(|id| id != capture)
        {
            return Err(invalid("rootfs hold differs from the original source operation").into());
        }
        let (_, record) = self.persistent.as_mut().expect("persistent machine");
        record.rootfs_hold = Some(capture);
        let phase = record.phase.clone();
        self.set_phase(&phase)
    }
    pub(crate) fn release_rootfs(&mut self, capture: Uuid) -> Result<()> {
        if self.record().capture_hold.is_some()
            || self.record().volume_snapshot_hold.is_some()
            || self.record().rootfs_hold != Some(capture)
        {
            return Err(invalid("rootfs release differs from the original source hold").into());
        }
        let (_, record) = self.persistent.as_mut().expect("persistent machine");
        record.rootfs_hold = None;
        let phase = record.phase.clone();
        self.set_phase(&phase)
    }

    pub(crate) fn check_expiry(&self) -> Result<()> {
        if let Some((_, record)) = &self.persistent
            && record.expired()?
        {
            return Err(invalid("native sandbox absolute deadline elapsed").into());
        }
        Ok(())
    }

    fn check_root_marker(&self, allow_missing: bool) -> Result<()> {
        let Some(root) = &self.root_handle else {
            if !crate::lifecycle::recovery::absent(&self.root)? {
                return Err(invalid("existing VM root has no acknowledged handle").into());
            }
            return Ok(());
        };
        let marker = root.marker()?;
        if marker.is_none()
            && (!self.recovered
                || allow_missing
                    && (self.record().root_collection_started
                        || self.record().phase == "preparing"
                            && !self.record().ever_ready
                            && self.record().process.is_none()))
        {
            return Ok(());
        }
        let marker = marker
            .ok_or_else(|| invalid("VM root marker missing without acknowledged recovery phase"))?;
        if marker["generation"] != self.generation.to_string() {
            return Err(invalid("VM root marker generation/owner differs").into());
        }
        if let Some((_, record)) = &self.persistent
            && marker["owner"] != serde_json::to_value(&record.owner)?
        {
            return Err(invalid("VM root marker generation/owner differs").into());
        }
        Ok(())
    }

    fn journal(&mut self, input: &BootInput, phase: &str) -> Result<()> {
        if let Some((path, record)) = &mut self.persistent {
            record.phase = phase.into();
            // Preserve the original identity through partial collection and PID
            // reuse; a missing live observation is not permission to erase it.
            if self.process.is_some() {
                record.process = self.process.clone();
            }
            record.ever_ready |= phase == "running";
            return atomic_json(path, record);
        }
        atomic_json(
            &self.root.join("intent.json"),
            &serde_json::json!({"format":1,"generation":self.generation,"phase":phase,"artifacts":input,"process":self.process,"cgroup":self.cgroup}),
        )
    }

    async fn run(&mut self, input: &BootInput, report: &mut GuestReport) -> Result<()> {
        let agent = self.start(input).await?;
        report.guest_started = true;
        report.checks.extend([
            "bounded_digest_verified_artifact_copies".into(),
            "actual_guest_ping_over_authenticated_vsock".into(),
        ]);
        report
            .checks
            .push("jailed_uid_pid_namespace_cgroup_seccomp_observed".into());
        let nonce = Uuid::new_v4().to_string();
        let data = STANDARD.encode(nonce.as_bytes());
        rpc(
            &agent,
            AgentRequest::WriteFile {
                path: "m4-roundtrip.txt".into(),
                data_base64: data.clone(),
            },
        )
        .await?;
        if !matches!(rpc(&agent,AgentRequest::ReadFile { path:"m4-roundtrip.txt".into(),max_bytes:1024 }).await?,AgentResponse::File{data_base64} if data_base64==data)
        {
            return Err(invalid("guest file roundtrip mismatch").into());
        }
        rpc(
            &agent,
            AgentRequest::RemoveFile {
                path: "m4-roundtrip.txt".into(),
            },
        )
        .await?;
        report
            .checks
            .push("guest_file_write_read_remove_nonce".into());
        let id = Uuid::new_v4();
        let script = format!(
            "import os,json,socket\ns=open('/proc/self/status').read()\nassert os.getuid()==1000 and os.getgid()==1000\nassert next(x.split(':',1)[1].strip() for x in s.splitlines() if x.startswith('NoNewPrivs:'))=='1'\nassert next(x.split(':',1)[1].strip() for x in s.splitlines() if x.startswith('CapEff:'))=='0000000000000000'\nassert open('/sys/fs/cgroup/goldenhoop/pids.max').read().strip()=='256'\nassert sorted(os.listdir('/sys/class/net'))==['lo']\nassert not any(k in os.environ for k in ['AWS_ACCESS_KEY_ID','AWS_SECRET_ACCESS_KEY','GITHUB_TOKEN','GH_TOKEN'])\nassert not os.path.exists('/var/run/docker.sock')\ntry:\n x=socket.socket(socket.AF_VSOCK,socket.SOCK_STREAM); x.bind((socket.VMADDR_CID_ANY,53))\nexcept PermissionError: pass\nelse: raise AssertionError('unprivileged reserved vsock bind')\nprint({nonce:?},flush=True)\n"
        );
        let mut command = CommandSpec::new(["python3", "-c", &script]);
        command.timeout_seconds = 15;
        command.max_output_bytes = 4096;
        if !matches!(rpc(&agent,AgentRequest::Start{id,command}).await?,AgentResponse::Execution(value) if value.id==id)
        {
            return Err(invalid("guest execution acknowledgement mismatch").into());
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
        loop {
            let AgentResponse::Execution(execution) =
                rpc(&agent, AgentRequest::Inspect { id }).await?
            else {
                return Err(invalid("guest execution inspect shape").into());
            };
            if execution.state.is_terminal() {
                if execution.state != ExecutionState::Succeeded
                    || execution.exit_code != Some(0)
                    || execution.cleanup != CleanupState::Complete
                {
                    return Err(invalid(format!(
                        "guest command or descendant cleanup failed: {:?}",
                        execution
                    ))
                    .into());
                }
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(invalid("guest execution deadline").into());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let AgentResponse::Events(events) =
            rpc(&agent, AgentRequest::Events { id, after: 0 }).await?
        else {
            return Err(invalid("guest event shape").into());
        };
        let mut stdout = Vec::new();
        for event in events
            .iter()
            .filter(|event| event.kind == EventKind::Stdout)
        {
            if event.execution_id != id || event.data["encoding"] != "base64" {
                return Err(invalid("guest stdout identity or encoding mismatch").into());
            }
            stdout.extend(
                STANDARD.decode(
                    event.data["data"]
                        .as_str()
                        .ok_or_else(|| invalid("missing guest stdout bytes"))?,
                )?,
            );
        }
        if String::from_utf8(stdout)?.trim() != nonce {
            return Err(invalid("guest command nonce absent from stdout").into());
        }
        report
            .checks
            .push("actual_uid1000_command_nnp_caps_pids_no_nic_and_no_host_authority".into());
        self.journal(input, "validated")?;
        Ok(())
    }
}

async fn rpc(agent: &AgentClient, request: AgentRequest) -> Result<AgentResponse> {
    Ok(agent.rpc_reply(&request).await?.into_result()?)
}

/// Real hardware gate, with failure-path collection and a report even on error.
/// The caller must provide trusted, immutable image artifacts; no fallback exists.
pub async fn validate_guest(input: BootInput) -> GuestReport {
    validate_guest_with_checkpoint(input, None).await
}

pub async fn validate_guest_with_checkpoint(
    input: BootInput,
    checkpoint: Option<crate::checkpoint::CheckpointProbeConfig>,
) -> GuestReport {
    let mut machine = Machine::new();
    let mut report = GuestReport {
        generation: machine.generation,
        passed: false,
        guest_started: false,
        checks: Vec::new(),
        process: None,
        cleanup: CleanupState::Unknown,
        root_absent: false,
        cgroup_absent: false,
        vmm_reaped: false,
        error: None,
        console: String::new(),
        console_truncated: false,
        runtime_profile_published: false,
        checkpoint: None,
    };
    let result = match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
        Ok(mut terminate) => {
            let operation = async {
                machine.run(&input, &mut report).await?;
                if let Some(config) = &checkpoint {
                    machine.capture(&input, config, &mut report).await?;
                }
                Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
            };
            tokio::select! {
                result=operation=>result,
                _=terminate.recv()=>Err(invalid("guest operation interrupted; collecting owned generation").into()),
            }
        }
        Err(error) => Err(error.into()),
    };
    report.process = machine.process.clone();
    let cleanup = machine.collect(&mut report).await;
    if cleanup.is_ok() {
        report.cleanup = CleanupState::Complete;
    }
    let result = result.and_then(|()| {
        if let Some(config) = &checkpoint {
            machine.verify_capture_after_collection(config, &mut report)?;
        }
        Ok(())
    });
    report.passed = result.is_ok() && cleanup.is_ok();
    report.error = match (result, cleanup) {
        (Ok(()), Ok(())) => None,
        (Err(error), Ok(())) => Some(error.to_string()),
        (result, Err(error)) => Some(format!(
            "operation={:?}; cleanup={error}",
            result.err().map(|error| error.to_string())
        )),
    };
    report
}
