//! Durable ownership for the exact immutable files of one publication.
use super::*;
use crate::volumes::snapshot::VolumeSnapshotArtifact;

const OBJECT: &std::ffi::CStr = c"user.goldenhoop.volume-snapshot.object.v1";

pub(super) fn object_name(capture: Uuid, slot: usize) -> String {
    format!("snapshot-{capture}-{slot}.disk")
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ObjectReceipt {
    format: u16,
    store: Uuid,
    snapshot: VolumeSnapshotReference,
    slot: usize,
    artifact: VolumeSnapshotArtifact,
    identity: BackingIdentity,
}

impl ObjectReceipt {
    fn verify(&self, file: &File, links: u64) -> Result<()> {
        let metadata = file.metadata()?;
        if !metadata.is_file()
            || metadata.uid() != 0
            || metadata.gid() != 0
            || metadata.mode() & 0o7777 != 0o400
            || metadata.nlink() != links
            || metadata.len() != self.artifact.size_bytes
            || self.identity != BackingIdentity::of(file)?
            || files::attribute::<Self>(file, OBJECT)? != *self
        {
            return Err(invalid(
                "volume snapshot object differs from its original inode and receipt",
            )
            .into());
        }
        Ok(())
    }
    fn own(&self, scope: &Scope) -> Result<Option<File>> {
        let name = object_name(self.snapshot.capture, self.slot);
        let file = scope.object(&name)?;
        if let Some(file) = &file {
            self.verify(file, 1)?;
        }
        Ok(file)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Publication {
    pub(super) manifest: VolumeSnapshotManifest,
    pub(super) reference: VolumeSnapshotReference,
    objects: Vec<ObjectReceipt>,
}

impl Publication {
    pub(super) fn stamp(
        root: &Root,
        scope: &Scope,
        draft: VolumeSnapshotDraft,
    ) -> Result<(Self, Vec<File>)> {
        let (manifest, files) = draft.into_parts();
        let reference = manifest.reference()?;
        let mut objects = Vec::with_capacity(files.len());
        for (slot, (file, artifact)) in files.iter().zip(&manifest.artifacts).enumerate() {
            if file.metadata()?.dev() != scope.descriptor().metadata()?.dev() {
                return Err(invalid("volume snapshot object is on another filesystem").into());
            }
            let record = ObjectReceipt {
                format: 1,
                store: root.store(),
                snapshot: reference.clone(),
                slot,
                artifact: artifact.clone(),
                identity: BackingIdentity::of(file)?,
            };
            files::attach(file, OBJECT, &record)?;
            record.verify(file, 0)?;
            objects.push(record);
        }
        let result = Self {
            manifest,
            reference,
            objects,
        };
        result.validate(root, &result.manifest.intent)?;
        Ok((result, files))
    }

    pub(super) fn validate(&self, root: &Root, intent: &VolumeSnapshotIntent) -> Result<()> {
        self.manifest
            .admit(&self.reference, MAX_VOLUME_SNAPSHOT_BYTES)?;
        if &self.manifest.intent != intent || self.objects.len() != self.manifest.artifacts.len() {
            return Err(
                invalid("volume snapshot published manifest or object count differs").into(),
            );
        }
        let mut identities = std::collections::BTreeSet::new();
        for (index, (object, artifact)) in self
            .objects
            .iter()
            .zip(&self.manifest.artifacts)
            .enumerate()
        {
            if object.format != 1
                || object.store != root.store()
                || object.snapshot != self.reference
                || object.slot != index
                || &object.artifact != artifact
                || object.identity.inode == 0
                || object.identity.birth_nanoseconds >= 1_000_000_000
                || !identities.insert((object.identity.device, object.identity.inode))
            {
                return Err(
                    invalid("volume snapshot artifact receipt is crossed or repeated").into(),
                );
            }
        }
        Ok(())
    }

    pub(super) fn link(
        &self,
        scope: &Scope,
        files: &[File],
        mut observe: impl FnMut(usize),
    ) -> Result<()> {
        if files.len() != self.objects.len() {
            return Err(invalid("volume snapshot unnamed object set is incomplete").into());
        }
        // All target names must be absent before the first link. The kernel
        // still refuses a collision at the actual no-replace link boundary.
        for (file, record) in files.iter().zip(&self.objects) {
            record.verify(file, 0)?;
            if scope.exists(&object_name(self.reference.capture, record.slot))? {
                return Err(invalid("volume snapshot target is already occupied").into());
            }
        }
        for (file, record) in files.iter().zip(&self.objects) {
            scope.link_original(file, &object_name(self.reference.capture, record.slot))?;
            record
                .own(scope)?
                .ok_or_else(|| invalid("original volume snapshot link absent"))?;
            observe(record.slot);
        }
        Ok(())
    }

    fn named(&self, scope: &Scope) -> Result<Vec<Option<File>>> {
        self.objects.iter().map(|entry| entry.own(scope)).collect()
    }

    pub(super) fn all_files(&self, scope: &Scope) -> Result<Option<Vec<File>>> {
        Ok(self.named(scope)?.into_iter().collect())
    }

    /// Recovery accepts original durable links only. Missing unnamed files
    /// cannot be reproduced from whatever the sandbox later wrote.
    pub(super) fn recovered_complete(&self, scope: &Scope) -> Result<bool> {
        let Some(files) = self.all_files(scope)? else {
            return Ok(false);
        };
        for (file, artifact) in files.into_iter().zip(&self.manifest.artifacts) {
            let (digest, size) = crate::fileio::digest_exact(file, artifact.size_bytes)?;
            if digest != artifact.sha256 || size != artifact.size_bytes {
                return Err(invalid("original volume snapshot publication content changed").into());
            }
        }
        Ok(true)
    }

    pub(super) fn collect(&self, scope: &Scope) -> Result<()> {
        // Load and verify every named inode before the first unlink.
        let originals = self.named(scope)?;
        for (receipt, file) in self.objects.iter().zip(originals) {
            if let Some(file) = file {
                scope.unlink_original(&object_name(self.reference.capture, receipt.slot), &file)?;
            }
        }
        Ok(())
    }
}
