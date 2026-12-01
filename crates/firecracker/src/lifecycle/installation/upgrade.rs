//! A stopped installation can change only its pinned supervisor artifact.
//! The original unit and descriptor authorize the commit; neither staging
//! nor cancellation can admit workloads.
use super::*;
use crate::lifecycle::{Artifact, digest, driver, recovery::absent, trusted_file};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SupervisorUpgrade {
    pub(super) authorization: Uuid,
    previous: Artifact,
    replacement: Artifact,
    pub(super) replacement_config_sha256: String,
}

impl SupervisorUpgrade {
    pub(super) fn valid(&self) -> bool {
        let valid_artifact = |artifact: &Artifact| {
            artifact.path.is_absolute()
                && artifact.size > 0
                && sha256_shape(&artifact.sha256)
                && !artifact.path.components().any(|part| {
                    matches!(
                        part,
                        std::path::Component::ParentDir | std::path::Component::CurDir
                    )
                })
        };
        !self.authorization.is_nil()
            && valid_artifact(&self.previous)
            && valid_artifact(&self.replacement)
            && self.previous.path != self.replacement.path
            && self.previous.sha256 != self.replacement.sha256
            && sha256_shape(&self.replacement_config_sha256)
    }

    fn previous_config(&self, replacement: &DriverConfig) -> DriverConfig {
        let mut result = replacement.clone();
        result.supervisor = self.previous.clone();
        result
    }

    fn replacement_config(&self, previous: &DriverConfig) -> DriverConfig {
        let mut result = previous.clone();
        result.supervisor = self.replacement.clone();
        result
    }
}

fn verify_artifact(artifact: &Artifact) -> Result<()> {
    if digest(trusted_file(&artifact.path)?)? != (artifact.sha256.clone(), artifact.size) {
        return Err(invalid("installed supervisor artifact differs from its pin").into());
    }
    Ok(())
}

pub(super) fn verify_running_supervisor(cfg: &DriverConfig) -> Result<()> {
    let pinned = trusted_file(&cfg.supervisor.path)?;
    let running = File::open("/proc/self/exe")?;
    let expected = (cfg.supervisor.sha256.clone(), cfg.supervisor.size);
    // Both descriptors refer to the same bytes when they identify the same
    // inode. Distinct identities, including remapped filesystems, still
    // require a digest for each descriptor.
    if Identity::of(&pinned)? != Identity::of(&running)? && digest(pinned)? != expected {
        return Err(invalid("installed supervisor artifact differs from its pin").into());
    }
    if digest(running)? != expected {
        return Err(invalid("running installed executable differs from its supervisor pin").into());
    }
    Ok(())
}

fn stopped_record(cfg: &DriverConfig) -> Result<(File, NamespaceRecord)> {
    cfg.validate()?;
    let path = cfg.data_root.join(RECORD_NAME);
    if !record_present(&path)? {
        return Err(invalid("supervisor upgrade requires an existing installed owner").into());
    }
    let lease = metadata::claim_installation(&cfg.data_root, cfg.installation_id)?;
    let root = Identity::of(&File::open(&cfg.data_root)?)?;
    let boot = boot_id()?;
    reconcile_marker(&cfg.data_root, cfg.installation_id, root, boot)?;
    let record: NamespaceRecord = read_json(&path)?;
    record.validate(cfg.installation_id, root, boot)?;
    if record.phase != Phase::Drained || record.service.is_none() {
        return Err(invalid("supervisor upgrade requires a confirmed installed drain").into());
    }
    Ok((lease, record))
}

fn saved_before_admission(cfg: &DriverConfig, previous: &str, replacement: &str) -> Result<String> {
    let root = &cfg.data_root;
    if !absent(&root.join("manager.json"))? || !absent(&root.join("manager.sock"))? {
        return Err(invalid("original native manager has not been positively stopped").into());
    }
    metadata::recover_entries(
        root,
        &["config.json", "manager.json"],
        false,
        |name, bytes| {
            if name != "config.json" {
                return Err(invalid("native manager metadata still needs recovery").into());
            }
            let saved: DriverConfig = serde_json::from_slice(bytes)?;
            let hash = config_sha(&saved)?;
            if hash != previous && hash != replacement {
                return Err(invalid(
                    "pending native configuration differs from the prepared upgrade",
                )
                .into());
            }
            saved.validate()
        },
    )?;
    let saved: DriverConfig = read_json(&root.join("config.json"))?;
    let actual = config_sha(&saved)?;
    if actual != previous && actual != replacement {
        return Err(
            invalid("persisted native configuration differs from the prepared upgrade").into(),
        );
    }
    Ok(actual)
}

/// Stage only a compatible replacement. The caller is the candidate binary;
/// the original package remains available for cancellation before activation.
pub fn prepare_supervisor_upgrade(previous: &DriverConfig, next: &DriverConfig) -> Result<()> {
    next.validate()?;
    let (_lease, mut record) = stopped_record(previous)?;
    let plan = SupervisorUpgrade {
        authorization: record
            .supervisor_upgrade
            .as_ref()
            .map(|item| item.authorization)
            .unwrap_or_else(Uuid::new_v4),
        previous: previous.supervisor.clone(),
        replacement: next.supervisor.clone(),
        replacement_config_sha256: config_sha(next)?,
    };
    let original = config_sha(previous)?;
    if !plan.valid()
        || config_sha(&plan.previous_config(next))? != original
        || record
            .drain
            .as_ref()
            .is_none_or(|drain| drain.config_sha256 != original)
    {
        return Err(invalid(
            "compatible installed upgrade may change only the supervisor artifact",
        )
        .into());
    }
    verify_artifact(&previous.supervisor)?;
    verify_running_supervisor(next)?;
    if let Some(staged) = &record.supervisor_upgrade {
        if staged != &plan {
            return Err(
                invalid("a different installed supervisor upgrade is already prepared").into(),
            );
        }
        saved_before_admission(previous, &original, &plan.replacement_config_sha256)?;
        return Ok(());
    }
    retirement::require_stopped(previous, &record)?;
    record.supervisor_upgrade = Some(plan);
    metadata::atomic_json(&previous.data_root.join(RECORD_NAME), &record)
}

/// Keep the old package authoritative only while the original drain still
/// owns the installation. Once activation commits, backward startup is fenced.
pub fn cancel_supervisor_upgrade(previous: &DriverConfig) -> Result<()> {
    let (_lease, mut record) = stopped_record(previous)?;
    let plan = record
        .supervisor_upgrade
        .as_ref()
        .ok_or_else(|| invalid("there is no prepared installed supervisor upgrade"))?;
    let original = config_sha(previous)?;
    if previous.supervisor != plan.previous
        || record
            .drain
            .as_ref()
            .is_none_or(|drain| drain.config_sha256 != original)
        || config_sha(&plan.replacement_config(previous))? != plan.replacement_config_sha256
    {
        return Err(
            invalid("cancellation requires the exact previous installed configuration").into(),
        );
    }
    verify_artifact(&previous.supervisor)?;
    if saved_before_admission(previous, &original, &plan.replacement_config_sha256)? != original {
        metadata::atomic_json(&previous.data_root.join("config.json"), previous)?;
    }
    record.supervisor_upgrade = None;
    metadata::atomic_json(&previous.data_root.join(RECORD_NAME), &record)
}

/// Recheck the original namespace and all drained native effects before
/// publishing its new config. If interrupted, this step resumes from either
/// exact config while the prepared record remains authoritative.
pub(super) fn activate(
    cfg: &DriverConfig,
    record: &NamespaceRecord,
    plan: &SupervisorUpgrade,
    service: &ServiceOwner,
) -> Result<bool> {
    let drain = record
        .drain
        .as_ref()
        .ok_or_else(|| invalid("installed upgrade drain is missing"))?;
    let previous = plan.previous_config(cfg);
    if record.phase != Phase::Drained
        || cfg.supervisor != plan.replacement
        || config_sha(cfg)? != plan.replacement_config_sha256
        || config_sha(&previous)? != drain.config_sha256
        || current_namespace()? != record.namespace
        || !service.manager_holds(record.namespace)?
    {
        return Err(invalid(
            "installed upgrade requires the prepared executable in the original service namespace",
        )
        .into());
    }
    let saved = saved_before_admission(cfg, &drain.config_sha256, &plan.replacement_config_sha256)?;
    let (inventory, journals) = driver::observe_drained_journals(&previous)?;
    if inventory != drain.inventory {
        return Err(
            invalid("original native drain inventory changed before supervisor upgrade").into(),
        );
    }
    let sealed = history::seal(&previous, record, plan.authorization, journals)?;
    if saved != plan.replacement_config_sha256 {
        metadata::atomic_json(&cfg.data_root.join("config.json"), cfg)?;
    }
    Ok(sealed)
}
