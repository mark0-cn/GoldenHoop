//! Planned restart of a drained desktop on its original, exclusively mounted
//! installation filesystem. No path adopts outstanding processes or live mounts.
use super::*;
use crate::checkpoint::storage::CheckpointStore;
use crate::lifecycle::{VmJournal, driver};
use sha2::{Digest, Sha256};

const TARGET: &str = "desktop-restart-target.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Permit {
    destination: Uuid,
    kernel: String,
    journals: String,
    checkpoints: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    installation: Uuid,
    source_boot: Uuid,
    destination: Uuid,
}

fn machine() -> Result<Uuid> {
    let machine = Uuid::parse_str(fs::read_to_string("/etc/machine-id")?.trim())?;
    if machine.is_nil() {
        return Err(invalid("machine identity unavailable for desktop continuation").into());
    }
    Ok(machine)
}

fn kernel() -> Result<String> {
    let release = fs::read_to_string("/proc/sys/kernel/osrelease")?;
    Ok(format!("{:x}", Sha256::digest(release.as_bytes())))
}

fn journal_digest(journals: &mut [VmJournal]) -> Result<String> {
    journals.sort_by_key(|journal| journal.owner.sandbox_id);
    let mut digest = Sha256::new();
    for journal in journals {
        if journal.phase != "collected" || journal.volume_boot.is_some() {
            return Err(invalid("desktop handoff requires a collected, volume-free source").into());
        }
        digest.update(Sha256::digest(serde_json::to_vec(journal)?));
    }
    Ok(format!("{:x}", digest.finalize()))
}

fn eligible(cfg: &DriverConfig) -> bool {
    cfg.desktop_rootfs_sha256.is_some()
        && cfg.checkpoints.is_some()
        && cfg.native_volumes.is_none()
        && cfg.prepared_images.is_none()
        && cfg.rootfs.is_none()
        && cfg.volume_snapshots.is_none()
}

pub(super) fn prepare(cfg: &DriverConfig, inventory: &DrainInventory) -> Result<Option<Permit>> {
    if !eligible(cfg) {
        return Ok(None);
    }
    let target = cfg.data_root.join(TARGET);
    let destination = if record_present(&target)? {
        let request: Target = read_json(&target)?;
        if request.installation != cfg.installation_id || request.destination.is_nil() {
            return Err(
                invalid("desktop restart request belongs to a different installation").into(),
            );
        }
        if request.source_boot == boot_id()? {
            request.destination
        } else {
            machine()?
        }
    } else {
        machine()?
    };
    let (actual, mut journals) = driver::observe_drained_journals(cfg)?;
    if &actual != inventory {
        return Err(invalid("desktop inventory changed before shutdown").into());
    }
    let store = CheckpointStore::open(&cfg.checkpoint_config(Uuid::new_v4())?)?;
    Ok(Some(Permit {
        destination,
        kernel: kernel()?,
        journals: journal_digest(&mut journals)?,
        checkpoints: store.drained_inventory(&journals, None)?,
    }))
}

pub(super) fn require_target(record: &NamespaceRecord) -> Result<()> {
    if let Some(permit) = record.drain.as_ref().and_then(|d| d.restart.as_ref())
        && (permit.destination != machine()? || permit.kernel != kernel()?)
    {
        return Err(invalid("desktop drain belongs to another host or kernel").into());
    }
    Ok(())
}

pub(super) fn verify_recovery(cfg: &DriverConfig, record: &NamespaceRecord) -> Result<()> {
    let Some(drain) = &record.drain else {
        return Ok(());
    };
    let Some(permit) = &drain.restart else {
        return Ok(());
    };
    let (inventory, mut journals) = driver::observe_drained_journals(cfg)?;
    if !eligible(cfg)
        || inventory != drain.inventory
        || journal_digest(&mut journals)? != permit.journals
    {
        return Err(invalid("collected journals changed since the desktop drain").into());
    }
    let store = CheckpointStore::open(&cfg.checkpoint_config(Uuid::new_v4())?)?;
    store.drained_inventory(&journals, Some(&permit.checkpoints))?;
    Ok(())
}

pub(super) fn rebind(
    cfg: &DriverConfig,
    old: &NamespaceRecord,
    root: Identity,
    boot: Uuid,
    service: ServiceOwner,
    notify: &notify::Store,
) -> Result<NamespaceStart> {
    old.validate(cfg.installation_id, root, old.boot)?;
    if !eligible(cfg)
        || old.phase != Phase::Drained
        || old.boot == boot
        || old.supervisor_upgrade.is_some()
        || !old.closed_journal_upgrades.is_empty()
        || !old
            .service
            .as_ref()
            .is_some_and(|owner| service.same_unit(owner))
    {
        return Err(invalid(
            "a changed host boot needs a clean desktop drain and the original unit",
        )
        .into());
    }
    if old
        .drain
        .as_ref()
        .and_then(|d| d.restart.as_ref())
        .is_none()
    {
        return Err(invalid("desktop restart permit absent").into());
    }
    require_target(old)?;
    let mut next = old.clone();
    next.boot = boot;
    next.service = Some(service);
    retirement::require_stopped(cfg, &next)?;
    verify_recovery(cfg, &next)?;
    let ambient = current_namespace()?;
    let fd = create_private()?;
    next.namespace = Identity::mount_namespace(&fd)?;
    if next.namespace == ambient || current_namespace()? != ambient {
        return Err(invalid("desktop restart requires a fresh private namespace").into());
    }
    next.validate(cfg.installation_id, root, boot)?;
    let path = cfg.data_root.join(RECORD_NAME);
    if read_json::<NamespaceRecord>(&path)? != *old {
        return Err(invalid("installed drain changed during desktop restart").into());
    }
    // The next invocation must still receive and verify systemd's exact FD.
    metadata::atomic_json(&path, &next)?;
    notify.retain(&fd)?;
    Ok(NamespaceStart::RestartRequired)
}
