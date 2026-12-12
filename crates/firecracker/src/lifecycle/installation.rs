//! Same-boot ownership of the private mount namespace used by the native manager.
//! A systemd unit holds the namespace descriptor independently of the manager.

use std::{
    collections::BTreeSet,
    env, fs,
    os::{
        fd::{AsFd, FromRawFd},
        unix::fs::MetadataExt,
    },
};

use super::{DriverConfig, Result, invalid, manager::config_sha, metadata, read_json};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io,
    os::fd::AsRawFd,
    path::{Path, PathBuf},
};
use uuid::Uuid;

mod history;
mod notify;
mod restart;
mod retirement;
mod upgrade;
pub(super) use history::validate_collected_record;
use retirement::ServiceOwner;
pub use retirement::{InstalledRetirement, RetirementExit, request_retirement};
pub use upgrade::{cancel_supervisor_upgrade, prepare_supervisor_upgrade};

const RECORD_NAME: &str = "installation-mount-namespace.json";
const FD_NAME: &str = "goldenhoop-mount-namespace";
const NSFS_MAGIC: i128 = 0x6e736673;

/// A provisioned descriptor must be handed back by a different service
/// invocation before any native workload or mount may be started.
pub const RESTART_FOR_NAMESPACE: i32 = 75;
/// A refused retirement needs operator reconciliation, not automatic retries.
pub const RETIREMENT_REFUSED: i32 = 78;

pub enum NamespaceStart {
    RestartRequired,
    Joined(InstalledMountNamespace),
    Retirement(InstalledRetirement),
}

pub struct InstalledMountNamespace {
    scope: JoinedScope,
    // This is the same native installation lock used by the manual manager.
    lease: File,
}

pub(super) struct JoinedScope {
    installation: Uuid,
    data_root: PathBuf,
    receipt: NamespaceRecord,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Identity {
    device: u64,
    inode: u64,
}

impl Identity {
    fn of(file: &File) -> io::Result<Self> {
        let stat = file.metadata()?;
        Ok(Self {
            device: stat.dev(),
            inode: stat.ino(),
        })
    }

    fn mount_namespace(file: &File) -> Result<Self> {
        let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
        syscall(unsafe { libc::fstatfs(file.as_raw_fd(), info.as_mut_ptr()) })?;
        // NS_GET_NSTYPE is _IO(0xb7, 3), a Linux nsfs ioctl, with no operand.
        if i128::from(unsafe { info.assume_init() }.f_type) != NSFS_MAGIC
            || unsafe { libc::ioctl(file.as_raw_fd(), 0xb703) } != libc::CLONE_NEWNS
        {
            return Err(invalid("descriptor is not a Linux mount namespace").into());
        }
        Ok(Self::of(file)?)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Prepared,
    Active,
    Drained,
    RetirementRequested,
    ReleasePending,
    Retired,
}

impl Phase {
    fn is_retirement(self) -> bool {
        matches!(
            self,
            Self::RetirementRequested | Self::ReleasePending | Self::Retired
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DrainInventory {
    pub(super) vm_generations: usize,
    pub(super) volumes: Option<VolumeDrainInventory>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct VolumeDrainInventory {
    pub(super) store: Uuid,
    pub(super) alias_generations: usize,
    pub(super) attachment_leases: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DrainReceipt {
    config_sha256: String,
    inventory: DrainInventory,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    restart: Option<restart::Permit>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NamespaceRecord {
    format: u32,
    installation: Uuid,
    boot: Uuid,
    root: Identity,
    namespace: Identity,
    phase: Phase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    service: Option<ServiceOwner>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    drain: Option<DrainReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    configuration_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    supervisor_upgrade: Option<upgrade::SupervisorUpgrade>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    closed_journal_upgrades: BTreeSet<Uuid>,
}

fn sha256_shape(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

impl NamespaceRecord {
    fn validate(&self, installation: Uuid, root: Identity, boot: Uuid) -> Result<()> {
        if self.format == 1
            && self.installation == installation
            && self.root == root
            && self.boot == boot
            && self.namespace.inode != 0
            && self.service.as_ref().is_none_or(ServiceOwner::valid)
            && (!self.phase.is_retirement() || self.service.is_some())
            && self
                .configuration_sha256
                .as_deref()
                .is_none_or(sha256_shape)
            && self.supervisor_upgrade.as_ref().is_none_or(|upgrade| {
                self.phase == Phase::Drained
                    && self.service.is_some()
                    && upgrade.valid()
                    && !self
                        .closed_journal_upgrades
                        .contains(&upgrade.authorization)
            })
            && self.closed_journal_upgrades.len() <= history::MAX_UPGRADES
            && (self.closed_journal_upgrades.is_empty()
                || self.phase != Phase::Prepared
                    && self.service.is_some()
                    && self.configuration_sha256.is_some()
                    && self.closed_journal_upgrades.iter().all(|id| !id.is_nil()))
            && match (&self.phase, &self.drain) {
                (Phase::Prepared | Phase::Active, None) => true,
                (
                    Phase::Drained
                    | Phase::RetirementRequested
                    | Phase::ReleasePending
                    | Phase::Retired,
                    Some(drain),
                ) => {
                    sha256_shape(&drain.config_sha256)
                        && self
                            .configuration_sha256
                            .as_ref()
                            .is_none_or(|pinned| *pinned == drain.config_sha256)
                        && self.supervisor_upgrade.as_ref().is_none_or(|upgrade| {
                            upgrade.replacement_config_sha256 != drain.config_sha256
                        })
                        && drain
                            .inventory
                            .volumes
                            .as_ref()
                            .is_none_or(|v| !v.store.is_nil())
                }
                _ => false,
            }
        {
            Ok(())
        } else {
            Err(
                invalid("mount namespace record differs from the original installation or boot")
                    .into(),
            )
        }
    }
}

fn syscall(result: libc::c_int) -> io::Result<()> {
    if result == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn current_namespace() -> Result<Identity> {
    Identity::mount_namespace(&File::open("/proc/thread-self/ns/mnt")?)
}

fn private_propagation() -> Result<()> {
    let mountinfo = fs::read_to_string("/proc/thread-self/mountinfo")?;
    let mut seen = false;
    for line in mountinfo.lines() {
        let (entry, _) = line
            .split_once(" - ")
            .ok_or_else(|| invalid("invalid mount namespace inventory"))?;
        let mut fields = entry.split_ascii_whitespace();
        if fields.nth(5).is_none()
            || fields.any(|part| {
                ["shared:", "master:", "propagate_from:"]
                    .iter()
                    .any(|prefix| part.starts_with(prefix))
            })
        {
            return Err(invalid("native installation mount propagation is not private").into());
        }
        seen = true;
    }
    if !seen {
        return Err(invalid("native installation mount inventory is empty").into());
    }
    Ok(())
}

fn create_private() -> Result<File> {
    // Only the helper thread changes namespace. Move its owned descriptor back
    // to the service's original thread; the unjoined namespace stays alive.
    std::thread::spawn(|| {
        syscall(unsafe { libc::unshare(libc::CLONE_NEWNS) })?;
        syscall(unsafe {
            libc::mount(
                std::ptr::null(),
                c"/".as_ptr(),
                std::ptr::null(),
                libc::MS_REC | libc::MS_PRIVATE,
                std::ptr::null(),
            )
        })?;
        private_propagation()?;
        Ok(File::open("/proc/thread-self/ns/mnt")?)
    })
    .join()
    .map_err(|_| invalid("mount namespace preparation thread failed"))?
}

fn received_descriptor() -> Result<Option<File>> {
    let (pid, count, names) = (
        env::var_os("LISTEN_PID"),
        env::var_os("LISTEN_FDS"),
        env::var_os("LISTEN_FDNAMES"),
    );
    if pid.is_none() && count.is_none() && names.is_none() {
        return Ok(None);
    }
    if pid
        .as_deref()
        .and_then(|value| value.to_str())
        .and_then(|value| value.parse::<u32>().ok())
        != Some(std::process::id())
        || count.as_deref() != Some(std::ffi::OsStr::new("1"))
        || names.as_deref() != Some(std::ffi::OsStr::new(FD_NAME))
    {
        return Err(invalid("unexpected systemd activation descriptor set").into());
    }
    const ACTIVATION_FD: libc::c_int = 3;
    let flags = unsafe { libc::fcntl(ACTIVATION_FD, libc::F_GETFD) };
    syscall(flags)?;
    syscall(unsafe { libc::fcntl(ACTIVATION_FD, libc::F_SETFD, flags | libc::FD_CLOEXEC) })?;
    // Own only our new copy. The activation descriptor also stays CLOEXEC
    // for the remaining service lifetime, including all native child execs.
    let copy = unsafe { libc::fcntl(ACTIVATION_FD, libc::F_DUPFD_CLOEXEC, 3) };
    syscall(copy)?;
    Ok(Some(unsafe { File::from_raw_fd(copy) }))
}

fn record_present(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn reconcile_marker(
    data_root: &Path,
    installation: Uuid,
    root: Identity,
    boot: Uuid,
) -> Result<()> {
    metadata::recover_entries(data_root, &[RECORD_NAME], false, |_, bytes| {
        let record: NamespaceRecord = serde_json::from_slice(bytes)?;
        record.validate(installation, root, boot)
    })?;
    Ok(())
}

fn boot_id() -> Result<Uuid> {
    let id: Uuid = fs::read_to_string("/proc/sys/kernel/random/boot_id")?
        .trim()
        .parse()?;
    if id.is_nil() {
        return Err(invalid("no original Linux host boot identity").into());
    }
    Ok(id)
}

/// Enter only the original mount namespace handed back by systemd. The
/// process must call this before starting its runtime or opening descriptors.
pub fn acquire(installation: Uuid, data_root: &Path) -> Result<NamespaceStart> {
    acquire_inner(installation, data_root, None)
}

/// Installed native managers bind their executable and configuration before
/// consuming the durable drain or admitting any work.
pub fn acquire_manager(cfg: &DriverConfig) -> Result<NamespaceStart> {
    cfg.validate()?;
    upgrade::verify_running_supervisor(cfg)?;
    acquire_inner(cfg.installation_id, &cfg.data_root, Some(cfg))
}

fn acquire_inner(
    installation: Uuid,
    data_root: &Path,
    cfg: Option<&DriverConfig>,
) -> Result<NamespaceStart> {
    if unsafe { libc::geteuid() } != 0 {
        return Err(invalid("native installation mount ownership requires root").into());
    }
    let returned = received_descriptor()?;
    let notify = notify::Store::connect()?;
    let service = ServiceOwner::current()?;
    let lease = metadata::claim_installation(data_root, installation)?;
    let root = Identity::of(&File::open(data_root)?)?;
    let boot = boot_id()?;
    let ambient = current_namespace()?;
    let path = data_root.join(RECORD_NAME);
    let configuration = cfg.map(config_sha).transpose()?;
    reconcile_marker(data_root, installation, root, boot)?;
    let existing = record_present(&path)?
        .then(|| read_json::<NamespaceRecord>(&path))
        .transpose()?;
    if let Some(record) = &existing
        && record.boot != boot
        && returned.is_none()
    {
        let cfg =
            cfg.ok_or_else(|| invalid("restart requires the installed manager configuration"))?;
        return restart::rebind(cfg, record, root, boot, service, &notify);
    }
    if let Some(record) = &existing {
        record.validate(installation, root, boot)?;
    }

    if let Some(fd) = returned {
        let mut receipt =
            existing.ok_or_else(|| invalid("inherited mount namespace has no durable owner"))?;
        if receipt.namespace != Identity::mount_namespace(&fd)? || receipt.namespace == ambient {
            return Err(invalid("systemd returned a substituted mount namespace").into());
        }
        if receipt.phase == Phase::Retired {
            return Err(invalid("retired installation received an unexpected descriptor").into());
        }
        service.require_original(&receipt)?;
        syscall(unsafe { libc::unshare(libc::CLONE_FS) })?;
        syscall(unsafe { libc::setns(fd.as_fd().as_raw_fd(), libc::CLONE_NEWNS) })?;
        if current_namespace()? != receipt.namespace
            || Identity::of(&File::open(data_root)?)? != root
        {
            return Err(invalid("joined mount namespace or installation root differs").into());
        }
        private_propagation()?;
        if receipt.phase.is_retirement() {
            return Ok(NamespaceStart::Retirement(InstalledRetirement::new(
                JoinedScope {
                    installation,
                    data_root: data_root.into(),
                    receipt,
                },
                lease,
                notify,
                true,
            )));
        }
        if receipt.phase == Phase::Prepared {
            metadata::namespace_preparation_inventory(data_root, RECORD_NAME)?;
        }
        verify_configuration(&mut receipt, cfg, configuration.as_deref(), &service)?;
        if receipt.phase != Phase::Active
            || receipt.service.is_none()
            || receipt.configuration_sha256 != configuration
        {
            // Clear the drain receipt before the manager can admit any new work.
            receipt.phase = Phase::Active;
            receipt.drain = None;
            receipt.supervisor_upgrade = None;
            receipt.configuration_sha256 = configuration;
            // Older records can be bound only after the exact descriptor is
            // handed back and the durable root and namespace are verified.
            receipt.service = Some(service);
            metadata::atomic_json(&path, &receipt)?;
        }
        return Ok(NamespaceStart::Joined(InstalledMountNamespace {
            scope: JoinedScope {
                installation,
                data_root: data_root.into(),
                receipt,
            },
            lease,
        }));
    }

    if let Some(receipt) = &existing {
        match receipt.phase {
            Phase::ReleasePending | Phase::Retired => {
                service.require_original(receipt)?;
                if ambient == receipt.namespace {
                    return Err(
                        invalid("release confirmation is still in the original namespace").into(),
                    );
                }
                return Ok(NamespaceStart::Retirement(InstalledRetirement::new(
                    JoinedScope {
                        installation,
                        data_root: data_root.into(),
                        receipt: receipt.clone(),
                    },
                    lease,
                    notify,
                    false,
                )));
            }
            Phase::RetirementRequested => {
                return Err(
                    invalid("retirement requires the original mount namespace descriptor").into(),
                );
            }
            Phase::Active | Phase::Drained => {
                return Err(
                    invalid("original active mount namespace descriptor is missing").into(),
                );
            }
            Phase::Prepared => service.require_original(receipt)?,
        }
    }
    // A crash before the first verified join has exposed no VM or host mount.
    // Re-prepare only while the old record is provisional and the root unused.
    metadata::namespace_preparation_inventory(data_root, RECORD_NAME)?;
    let fd = create_private()?;
    let namespace = Identity::mount_namespace(&fd)?;
    if namespace == ambient || current_namespace()? != ambient {
        return Err(invalid("failed to prepare a distinct private mount namespace").into());
    }
    let record = NamespaceRecord {
        format: 1,
        installation,
        boot,
        root,
        namespace,
        phase: Phase::Prepared,
        service: Some(service),
        drain: None,
        configuration_sha256: configuration,
        supervisor_upgrade: None,
        closed_journal_upgrades: BTreeSet::new(),
    };
    if existing.is_some() {
        metadata::atomic_json(&path, &record)?;
    } else {
        metadata::initial_json(&path, &record)?;
    }
    notify.retain(&fd)?;
    Ok(NamespaceStart::RestartRequired)
}

fn verify_configuration(
    receipt: &mut NamespaceRecord,
    cfg: Option<&DriverConfig>,
    configuration: Option<&str>,
    service: &ServiceOwner,
) -> Result<()> {
    if let Some(plan) = &receipt.supervisor_upgrade {
        let cfg =
            cfg.ok_or_else(|| invalid("prepared supervisor upgrade needs the configured service"))?;
        if upgrade::activate(cfg, receipt, plan, service)? {
            receipt.closed_journal_upgrades.insert(plan.authorization);
        }
        return Ok(());
    }
    if let Some(pinned) = receipt.configuration_sha256.as_deref()
        && configuration != Some(pinned)
    {
        return Err(invalid("installed configuration changed without a prepared upgrade").into());
    }
    if receipt.phase == Phase::Drained {
        let cfg = cfg.ok_or_else(|| invalid("installed drain has no configured service"))?;
        restart::require_target(receipt)?;
        if receipt
            .drain
            .as_ref()
            .map(|drain| drain.config_sha256.as_str())
            != configuration
        {
            return Err(
                invalid("installed configuration changed without a prepared upgrade").into(),
            );
        }
        retirement::require_stopped(cfg, receipt)?;
        restart::verify_recovery(cfg, receipt)?;
    } else if receipt.phase == Phase::Active
        && receipt.configuration_sha256.is_none()
        && let Some(cfg) = cfg
    {
        // Bind a legacy active installation only to the original persisted config.
        let path = cfg.data_root.join("config.json");
        if record_present(&path)?
            && config_sha(&read_json::<DriverConfig>(&path)?)? != configuration.unwrap_or_default()
        {
            return Err(invalid("legacy active installation configuration differs").into());
        }
    }
    Ok(())
}

impl InstalledMountNamespace {
    pub(super) fn into_native_scope(self, cfg: &DriverConfig) -> Result<(File, JoinedScope)> {
        self.scope.verify(cfg.installation_id, &cfg.data_root)?;
        if self.scope.receipt.configuration_sha256.as_deref() != Some(config_sha(cfg)?.as_str()) {
            return Err(
                invalid("installation namespace did not bind the manager configuration").into(),
            );
        }
        Ok((self.lease, self.scope))
    }
}

impl JoinedScope {
    fn verify(&self, installation: Uuid, data_root: &Path) -> Result<()> {
        if (self.installation, self.data_root.as_path()) != (installation, data_root)
            || self.receipt.namespace != current_namespace()?
            || self.receipt.root != Identity::of(&File::open(data_root)?)?
            || self.receipt.phase != Phase::Active
        {
            return Err(
                invalid("verified mount namespace does not own this native manager").into(),
            );
        }
        Ok(())
    }

    pub(super) fn record_drain(
        mut self,
        cfg: &super::DriverConfig,
        inventory: DrainInventory,
    ) -> Result<()> {
        self.verify(cfg.installation_id, &cfg.data_root)?;
        let configuration = config_sha(cfg)?;
        if self.receipt.configuration_sha256.as_deref() != Some(configuration.as_str()) {
            return Err(invalid("installed configuration differs during drain").into());
        }
        let path = self.data_root.join(RECORD_NAME);
        if read_json::<NamespaceRecord>(&path)? != self.receipt {
            return Err(invalid("installed mount namespace owner changed during drain").into());
        }
        private_propagation()?;
        self.receipt.phase = Phase::Drained;
        self.receipt.drain = Some(DrainReceipt {
            config_sha256: configuration,
            restart: restart::prepare(cfg, &inventory)?,
            inventory,
        });
        self.receipt.validate(
            self.installation,
            Identity::of(&File::open(&self.data_root)?)?,
            boot_id()?,
        )?;
        metadata::atomic_json(&path, &self.receipt)
    }
}

pub(super) fn require_manual_scope(data_root: &Path, installation: Uuid) -> Result<()> {
    let root = Identity::of(&File::open(data_root)?)?;
    reconcile_marker(data_root, installation, root, boot_id()?)?;
    if record_present(&data_root.join(RECORD_NAME))? {
        return Err(
            invalid("installed manager must recover its original systemd mount namespace").into(),
        );
    }
    Ok(())
}
