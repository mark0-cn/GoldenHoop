//! A manager can transfer a dormant checkpoint only after proving collection
//! of the exact VM generation while still on its original boot. Copied objects
//! without the original local store, journal, locks and inodes grant no authority.
use super::*;
use std::collections::BTreeMap;

impl Record {
    pub(super) fn require_retired_source(&self) -> Result<()> {
        let here = Context::current()?;
        if self.released_to.as_ref() != Some(&here) {
            self.intent.writer.require_absent()?;
        }
        self.intent.source_directory.require_absent()
    }
}

impl CheckpointStore {
    /// Bind each unused checkpoint to the corresponding collected journal.
    /// On re-entry the caller must first authenticate the installation drain.
    /// The immutable manifest covers each object's role, size and hash. Local
    /// file receipts may be republished after a verified object recovery.
    pub(crate) fn drained_inventory(
        &self,
        journals: &[lifecycle::VmJournal],
        expected: Option<&str>,
    ) -> Result<String> {
        let _quota = self.root.quota(true)?;
        self.root.recover()?;
        let mut seals = BTreeMap::new();
        let mut ready = Vec::new();
        let here = Context::current()?;
        for record in self.root.records()? {
            if record.phase == Phase::Collected {
                continue;
            }
            let source = &record.intent.source;
            let id = source.capture;
            if record.phase != Phase::Ready
                || record.outcome != Outcome::Ready
                || record.restoration.is_some()
                || record.forks.iter().any(|f| !f.closed())
                || !record.producer_settled
                || !journals.iter().any(|j| {
                    j.phase == "collected"
                        && j.capture_hold == Some(id)
                        && j.owner.installation_id == source.installation
                        && j.owner.sandbox_id == source.sandbox
                        && j.owner.generation == source.source_generation
                        && j.owner.host_boot_id == record.intent.writer.context.boot
                        && j.owner.request_sha256 == source.request_sha256
                        && j.resources == record.intent.resources
                })
            {
                return Err(invalid("unsettled or unbound checkpoint at desktop handoff").into());
            }
            let lease = self
                .root
                .job_lock(id, &record.mutex, &record.intent.digest()?, true)?;
            record.intent.source_directory.require_absent()?;
            if expected.is_none() || here.boot == record.intent.writer.context.boot {
                record.require_retired_source()?;
            }
            if compatibility_for(&record.intent.writer.context)?
                != record.intent.runtime.host_compatibility_sha256
            {
                return Err(invalid("checkpoint CPU or kernel policy changed").into());
            }
            if expected.is_none() {
                self.root.verify_objects(&record.objects)?;
            }
            let mut stable = record.clone();
            stable.released_to = None;
            stable.objects.clear();
            seals.insert(id, Sha256::digest(serde_json::to_vec(&stable)?).to_vec());
            ready.push((record, lease));
        }
        let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(&seals)?));
        if let Some(expected) = expected {
            if digest != expected {
                return Err(
                    invalid("checkpoint inventory changed since the verified drain").into(),
                );
            }
            for (mut record, _lease) in ready {
                self.recover_objects(&mut record)?;
                self.root.verify_objects(&record.objects)?;
                if record.intent.writer.context.boot == here.boot
                    || record.released_to.as_ref() == Some(&here)
                {
                    continue;
                }
                record.released_to = Some(here.clone());
                record.validate(&self.root)?;
                let path = self
                    .root
                    .path
                    .join(record_name(record.intent.source.capture));
                metadata::atomic_json(&path, &record)?;
            }
        }
        Ok(digest)
    }

    /// Restore only absent roles. An existing object must still have the exact
    /// inode, receipt, owner and digest. Never replace an occupied path.
    pub(super) fn recover_objects(&self, record: &mut Record) -> Result<()> {
        let capture = record.intent.source.capture;
        let mut missing = Vec::new();
        for (index, object) in record.objects.iter().enumerate() {
            if self.root.owned(object)?.is_none() {
                missing.push(index);
            }
        }
        if missing.is_empty() {
            return Ok(());
        }
        let staging = self.root.path.join(format!("recovery-{capture}"));
        let open = |name: &str| crate::machine::trusted_file(&staging.join(name));
        let inputs = CheckpointFiles {
            state: open("state")?,
            memory: open("memory")?,
            disk: open("disk")?,
        };
        let mut verified = Vec::new();
        for (role, file) in [
            ("state", &inputs.state),
            ("memory", &inputs.memory),
            ("disk", &inputs.disk),
        ] {
            let m = file.metadata()?;
            verified.push((role, m.dev(), m.ino()));
        }
        let manifest = record
            .manifest
            .clone()
            .ok_or_else(|| invalid("missing recovery manifest"))?;
        let reference = record
            .reference
            .as_ref()
            .ok_or_else(|| invalid("missing recovery reference"))?;
        let staged = StagedCheckpoint::materialize(
            manifest,
            reference,
            &record.intent.runtime,
            record.reserved_bytes,
            inputs,
            0,
            &self.root.path,
        )?;
        let receipts = self.root.receipts(staged.manifest(), staged.files())?;
        let files = staged.files();
        let sources = [&files.state, &files.memory, &files.disk];
        // Record the new file identity before linkat. After a crash the same
        // verified bytes can replace any still-missing role without adoption.
        for &index in &missing {
            record.objects[index] = receipts[index].clone();
        }
        record.validate(&self.root)?;
        metadata::atomic_json(&self.root.path.join(record_name(capture)), record)?;
        for index in missing {
            self.root
                .publish_object(sources[index], &record.objects[index])?;
        }
        self.root.verify_objects(&record.objects)?;
        // Only remove the exact private files we verified. Leave unexpected
        // files or replacements for the operator instead of traversing them.
        for (role, device, inode) in verified {
            let path = staging.join(role);
            let entry = std::fs::symlink_metadata(&path)?;
            if (entry.dev(), entry.ino()) == (device, inode) {
                std::fs::remove_file(path)?;
            }
        }
        std::fs::remove_dir(staging)?;
        Ok(())
    }
}
