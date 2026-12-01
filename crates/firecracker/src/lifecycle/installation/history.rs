//! Read-only authority for journals positively collected before a supervisor change.
use super::*;
use crate::lifecycle::{VmJournal, private_directory};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub(super) const MAX_UPGRADES: usize = 512;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Seal {
    authorization: Uuid,
    installation: Uuid,
    sandbox: Uuid,
    generation: Uuid,
    sha256: String,
}

impl Seal {
    fn from_collected(authorization: Uuid, journal: &VmJournal) -> Result<Self> {
        if journal.phase != "collected" {
            return Err(
                invalid("only a collected VM journal can be retained as upgrade history").into(),
            );
        }
        Ok(Self {
            authorization,
            installation: journal.owner.installation_id,
            sandbox: journal.owner.sandbox_id,
            generation: journal.owner.generation,
            sha256: format!("{:x}", Sha256::digest(serde_json::to_vec(journal)?)),
        })
    }
}

fn directory(root: &Path, authorization: Uuid) -> PathBuf {
    root.join(format!("collected-upgrade-{authorization}"))
}

// The caller holds the original installation lease and has independently
// checked collection of the returned journals in the original namespace.
pub(super) fn seal(
    previous: &DriverConfig,
    record: &NamespaceRecord,
    authorization: Uuid,
    journals: Vec<VmJournal>,
) -> Result<bool> {
    let mut expected = BTreeMap::new();
    for journal in journals
        .iter()
        .filter(|journal| journal.supervisor_artifact == previous.supervisor)
    {
        let entry = Seal::from_collected(authorization, journal)?;
        if expected
            .insert(format!("{}.json", entry.sandbox), entry)
            .is_some()
        {
            return Err(invalid("duplicate collected VM journal at upgrade").into());
        }
    }
    if expected.is_empty() {
        return Ok(false);
    }
    if record.closed_journal_upgrades.len() >= MAX_UPGRADES
        || record.closed_journal_upgrades.contains(&authorization)
        || record
            .supervisor_upgrade
            .as_ref()
            .map(|plan| plan.authorization)
            != Some(authorization)
    {
        return Err(invalid("installed journal history cannot be staged for this upgrade").into());
    }
    let root = directory(&previous.data_root, authorization);
    private_directory(&root)?;
    // Publish the directory name before any namespace record can refer to it.
    File::open(&previous.data_root)?.sync_all()?;
    metadata::recover_entries(&root, &[], false, |name, bytes| {
        let saved: Seal = serde_json::from_slice(bytes)?;
        if expected.get(name) != Some(&saved) {
            return Err(
                invalid("pending collected journal differs from the drained original").into(),
            );
        }
        Ok(())
    })?;
    for entry in fs::read_dir(&root)? {
        let name = entry?.file_name();
        if name.to_str().is_none_or(|key| !expected.contains_key(key)) {
            return Err(invalid("unexpected entry in prepared collected journal history").into());
        }
    }
    for (name, entry) in &expected {
        let path = root.join(name);
        if record_present(&path)? {
            if read_json::<Seal>(&path)? != *entry {
                return Err(
                    invalid("stored collected journal differs from the drained original").into(),
                );
            }
        } else {
            metadata::initial_json(&path, entry)?;
        }
    }
    Ok(true)
}

fn historical(cfg: &DriverConfig, journal: &VmJournal) -> Result<bool> {
    let path = cfg.data_root.join(RECORD_NAME);
    if !record_present(&path)? {
        return Ok(false);
    }
    let record: NamespaceRecord = read_json(&path)?;
    record.validate(
        cfg.installation_id,
        Identity::of(&File::open(&cfg.data_root)?)?,
        boot_id()?,
    )?;
    if record.closed_journal_upgrades.is_empty()
        || record.configuration_sha256.as_deref() != Some(config_sha(cfg)?.as_str())
    {
        return Ok(false);
    }
    let name = format!("{}.json", journal.owner.sandbox_id);
    for authorization in record.closed_journal_upgrades {
        let path = directory(&cfg.data_root, authorization).join(&name);
        if record_present(&path)? {
            let saved: Seal = read_json(&path)?;
            return Ok(saved == Seal::from_collected(authorization, journal)?);
        }
    }
    Ok(false)
}

// Used only by manager journal readers. Supervisor execution paths keep the
// original strict current-config check. A closed journal cannot authorize a
// VM start or an old executable: only its exact collected bytes can be read.
pub(in crate::lifecycle) fn validate_collected_record(
    cfg: &DriverConfig,
    sandbox: Uuid,
    journal: &VmJournal,
) -> Result<()> {
    if journal.supervisor_artifact != cfg.supervisor
        && journal.phase == "collected"
        && journal.owner.sandbox_id == sandbox
        && historical(cfg, journal)?
    {
        let mut original = cfg.clone();
        original.supervisor = journal.supervisor_artifact.clone();
        journal.validate(&original, sandbox)
    } else {
        journal.validate(cfg, sandbox)
    }
}
