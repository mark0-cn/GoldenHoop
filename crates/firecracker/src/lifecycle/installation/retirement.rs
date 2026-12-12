//! Retirement cannot admit native work. Only a proven drain in the original
//! service can release its saved descriptor, and the next invocation checks
//! the kernel descriptor table independently of the notification barrier.

use super::*;
use crate::lifecycle::{DriverConfig, driver, manager::config_sha, recovery::absent};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ServiceOwner {
    pid_namespace: Identity,
    manager_start_ticks: u64,
    unit_cgroup: PathBuf,
}

impl ServiceOwner {
    pub(super) fn same_unit(&self, old: &Self) -> bool {
        self.unit_cgroup == old.unit_cgroup
    }

    pub(super) fn valid(&self) -> bool {
        self.pid_namespace.inode != 0
            && self.manager_start_ticks != 0
            && self.unit_cgroup.is_absolute()
            && self.unit_cgroup.as_os_str().len() <= 4096
            && self
                .unit_cgroup
                .extension()
                .is_some_and(|suffix| suffix == "service")
            && !self.unit_cgroup.components().any(|part| {
                matches!(
                    part,
                    std::path::Component::CurDir | std::path::Component::ParentDir
                )
            })
    }

    pub(super) fn current() -> Result<Self> {
        if fs::read_link("/proc/1/exe")?.file_name() != Some(std::ffi::OsStr::new("systemd")) {
            return Err(invalid("native installation requires the systemd system manager").into());
        }
        let pid_namespace = Identity::of(&File::open("/proc/1/ns/pid")?)?;
        if pid_namespace != Identity::of(&File::open("/proc/thread-self/ns/pid")?)? {
            return Err(
                invalid("native installation is outside the system manager PID namespace").into(),
            );
        }
        let stat = fs::read_to_string("/proc/1/stat")?;
        let manager_start_ticks = stat
            .rsplit_once(')')
            .and_then(|(_, rest)| rest.split_whitespace().nth(19))
            .and_then(|ticks| ticks.parse().ok())
            .ok_or_else(|| invalid("systemd process start identity is missing"))?;
        let cgroup = fs::read_to_string("/proc/thread-self/cgroup")?;
        let unit_cgroup = cgroup
            .strip_suffix('\n')
            .and_then(|entry| entry.strip_prefix("0::"))
            .filter(|path| !path.bytes().any(|byte| byte.is_ascii_control()))
            .ok_or_else(|| {
                invalid("native installation requires a unified systemd service cgroup")
            })?;
        let value = Self {
            pid_namespace,
            manager_start_ticks,
            unit_cgroup: unit_cgroup.into(),
        };
        if !value.valid() {
            return Err(
                invalid("native installation requires a named systemd service scope").into(),
            );
        }
        Ok(value)
    }

    pub(super) fn require_original(&self, record: &NamespaceRecord) -> Result<()> {
        if record.service.as_ref().is_some_and(|owner| owner != self) {
            return Err(
                invalid("systemd service differs from the original installation scope").into(),
            );
        }
        Ok(())
    }

    pub(super) fn manager_holds(&self, namespace: Identity) -> Result<bool> {
        if *self != Self::current()? {
            return Err(invalid("original systemd service identity changed").into());
        }
        let expected = format!("mnt:[{}]", namespace.inode);
        let mut observed_table = false;
        for entry in fs::read_dir("/proc/1/fd")? {
            let entry = entry?;
            match fs::read_link(entry.path()) {
                Ok(link) => {
                    observed_table = true;
                    if link.as_os_str() == expected.as_str() {
                        let fd = File::open(entry.path())?;
                        if Identity::mount_namespace(&fd)? != namespace {
                            return Err(invalid(
                                "systemd descriptor identity changed during observation",
                            )
                            .into());
                        }
                        return Ok(true);
                    }
                }
                // Other services can close unrelated descriptors concurrently.
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                Err(error) => return Err(error.into()),
            }
        }
        if !observed_table {
            return Err(invalid("systemd descriptor table was not observable").into());
        }
        Ok(false)
    }
}

pub(super) fn require_stopped(cfg: &DriverConfig, record: &NamespaceRecord) -> Result<()> {
    let root = &cfg.data_root;
    record.validate(
        cfg.installation_id,
        Identity::of(&File::open(root)?)?,
        boot_id()?,
    )?;
    let drain = record
        .drain
        .as_ref()
        .ok_or_else(|| invalid("retirement requires a confirmed installed drain"))?;
    if drain.config_sha256 != config_sha(cfg)? {
        return Err(invalid("retirement configuration differs from the original drain").into());
    }
    metadata::recover_entries(root, &["config.json", "manager.json"], false, |_, _| {
        Err(invalid("native manager metadata still needs recovery").into())
    })?;
    let saved: DriverConfig = read_json(&root.join("config.json"))?;
    if config_sha(&saved)? != drain.config_sha256
        || !absent(&root.join("manager.json"))?
        || !absent(&root.join("manager.sock"))?
    {
        return Err(invalid("original native manager has not been positively stopped").into());
    }
    Ok(())
}

/// Stage an explicit retirement on a stopped installation. Only its original
/// systemd unit can act on this request; this caller holds no namespace FD.
pub fn request_retirement(cfg: &DriverConfig) -> Result<()> {
    cfg.validate()?;
    let path = cfg.data_root.join(RECORD_NAME);
    if !record_present(&path)? {
        return Err(invalid("retirement requires an existing installed namespace owner").into());
    }
    let _lease = metadata::claim_installation(&cfg.data_root, cfg.installation_id)?;
    let root = Identity::of(&File::open(&cfg.data_root)?)?;
    reconcile_marker(&cfg.data_root, cfg.installation_id, root, boot_id()?)?;
    let mut record: NamespaceRecord = read_json(&path)?;
    if record.service.is_none()
        || record.supervisor_upgrade.is_some()
        || !matches!(record.phase, Phase::Drained | Phase::RetirementRequested)
    {
        return Err(invalid(
            "retirement requires a confirmed drain of the original systemd service",
        )
        .into());
    }
    require_stopped(cfg, &record)?;
    if record.phase == Phase::Drained {
        record.phase = Phase::RetirementRequested;
        metadata::atomic_json(&path, &record)?;
    }
    Ok(())
}

pub enum RetirementExit {
    RestartRequired,
    Complete,
}

pub struct InstalledRetirement {
    scope: JoinedScope,
    _lease: File,
    notify: notify::Store,
    joined: bool,
}

impl InstalledRetirement {
    pub(super) fn new(
        scope: JoinedScope,
        lease: File,
        notify: notify::Store,
        joined: bool,
    ) -> Self {
        Self {
            scope,
            _lease: lease,
            notify,
            joined,
        }
    }

    /// Run before the Tokio runtime. No native manager or workload is started
    /// while verifying or confirming the release.
    pub fn finish(mut self, cfg: &DriverConfig) -> Result<RetirementExit> {
        let scope = &mut self.scope;
        if (cfg.installation_id, cfg.data_root.as_path())
            != (scope.installation, scope.data_root.as_path())
        {
            return Err(invalid("retirement does not own this native installation").into());
        }
        let path = scope.data_root.join(RECORD_NAME);
        if read_json::<NamespaceRecord>(&path)? != scope.receipt {
            return Err(
                invalid("installed mount namespace owner changed during retirement").into(),
            );
        }
        require_stopped(cfg, &scope.receipt)?;
        let service = scope
            .receipt
            .service
            .as_ref()
            .ok_or_else(|| invalid("original systemd service is missing"))?;
        let original = scope.receipt.namespace;

        if self.joined {
            if !matches!(
                scope.receipt.phase,
                Phase::RetirementRequested | Phase::ReleasePending
            ) || current_namespace()? != original
                || !service.manager_holds(original)?
            {
                return Err(
                    invalid("systemd does not hold the joined original mount namespace").into(),
                );
            }
            private_propagation()?;
            let current = driver::observe_drained(cfg)?;
            let drain = scope
                .receipt
                .drain
                .as_ref()
                .ok_or_else(|| invalid("original drain receipt is missing"))?;
            if current != drain.inventory {
                return Err(
                    invalid("native drain inventory changed before namespace release").into(),
                );
            }
            if scope.receipt.phase == Phase::RetirementRequested {
                scope.receipt.phase = Phase::ReleasePending;
                metadata::atomic_json(&path, &scope.receipt)?;
            }
            self.notify.release()?;
            return Ok(RetirementExit::RestartRequired);
        }

        if !matches!(scope.receipt.phase, Phase::ReleasePending | Phase::Retired)
            || current_namespace()? == original
            || service.manager_holds(original)?
        {
            return Err(
                invalid("systemd still holds the original mount namespace after release").into(),
            );
        }
        if scope.receipt.phase == Phase::ReleasePending {
            scope.receipt.phase = Phase::Retired;
            metadata::atomic_json(&path, &scope.receipt)?;
        }
        Ok(RetirementExit::Complete)
    }
}
