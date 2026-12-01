//! Positive readback before a stopped installed manager can mark its scope drained.
use super::*;
use crate::lifecycle::installation::{DrainInventory, VolumeDrainInventory};
use std::fs;

// The kernel quotes these four bytes in the mountinfo mount point column.
fn mountinfo_path(path: &Path) -> Vec<u8> {
    let mut output = Vec::new();
    for &byte in path.as_os_str().as_encoded_bytes() {
        match byte {
            b' ' => output.extend_from_slice(b"\\040"),
            b'\t' => output.extend_from_slice(b"\\011"),
            b'\n' => output.extend_from_slice(b"\\012"),
            b'\\' => output.extend_from_slice(b"\\134"),
            byte => output.push(byte),
        }
    }
    output
}

fn require_unmounted_vm_scope(vm_root: &Path) -> Result<()> {
    let root = mountinfo_path(vm_root);
    let info = fs::read("/proc/thread-self/mountinfo")?;
    let lines = info
        .strip_suffix(b"\n")
        .ok_or_else(|| invalid("mount inventory is incomplete during installed drain"))?;
    for line in lines.split(|&b| b == b'\n') {
        let point = line
            .split(|&b| b == b' ')
            .nth(4)
            .filter(|point| point.starts_with(b"/"))
            .ok_or_else(|| invalid("invalid mount inventory during installed drain"))?;
        if point == root
            || point
                .strip_prefix(root.as_slice())
                .is_some_and(|tail| tail.starts_with(b"/"))
        {
            return Err(invalid("a mount remains at or below the installed VM directory").into());
        }
    }
    Ok(())
}

impl NativeEngine {
    pub(in crate::lifecycle) fn prove_namespace_drained(&self) -> Result<DrainInventory> {
        if !self.children_collected()? {
            return Err(invalid("native children remain during installed drain").into());
        }
        observe_drained(&self.inner.cfg)
    }
}

/// Shared by graceful shutdown and the independent service invocation that
/// checks the saved proof. The caller holds the original installation lock
/// and has already joined the verified mount namespace.
pub(in crate::lifecycle) fn observe_drained(cfg: &DriverConfig) -> Result<DrainInventory> {
    Ok(observe_drained_journals(cfg)?.0)
}

pub(in crate::lifecycle) fn observe_drained_journals(
    cfg: &DriverConfig,
) -> Result<(DrainInventory, Vec<VmJournal>)> {
    recover_records(cfg, false)?;
    let records = inventory(cfg)?;
    for record in &records {
        if record.phase != "collected" || !physical_absence(cfg, record)? {
            return Err(invalid("original native VM collection remains unconfirmed").into());
        }
    }
    let vm_root = cfg.data_root.join("vm");
    if fs::read_dir(&vm_root)?.next().transpose()?.is_some() {
        return Err(invalid("installed VM directory is not empty after drain").into());
    }
    require_unmounted_vm_scope(&vm_root)?;
    let id = cfg.installation_id.simple();
    let prefixes = [
        format!("ghv-{id}-"),
        format!("ghs-{id}-"),
        format!("ghm-{id}-"),
    ];
    for entry in fs::read_dir("/sys/fs/cgroup")? {
        let name = entry?.file_name();
        if prefixes
            .iter()
            .any(|prefix| name.as_encoded_bytes().starts_with(prefix.as_bytes()))
        {
            return Err(
                invalid("a cgroup of the original installation remains after drain").into(),
            );
        }
    }
    let volumes = if let Some(config) = &cfg.native_volumes {
        let store = config.open(cfg.installation_id)?;
        let (alias_generations, attachment_leases) = store.namespace_drain_inventory()?;
        Some(VolumeDrainInventory {
            store: store.store_id(),
            alias_generations,
            attachment_leases,
        })
    } else {
        None
    };
    Ok((
        DrainInventory {
            vm_generations: records.len(),
            volumes,
        },
        records,
    ))
}
