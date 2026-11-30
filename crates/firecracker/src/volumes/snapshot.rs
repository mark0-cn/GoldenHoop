//! The original, ordered data volume set and the exact bytes copied at its
//! guest barrier. These types describe content, not VM or lease authority.
use super::{BackingIdentity, NativeVolumeReference, sha};
use crate::{
    checkpoint::CaptureIdentity,
    control::{
        GuestBarrierPhase, GuestVolumeBarrierInfo,
        volume_boot::{GuestVolumeMountReport, MAX_BOOT_VOLUMES, firecracker_file_serial},
    },
};
use goldenhoop_protocol::{ApiError, ErrorCode};
use goldenhoop_runtime::volumes::{
    MAX_MANAGED_VOLUME_BYTES, ManagedVolumeAttachment, ManagedVolumeRequest,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use uuid::Uuid;

#[cfg(target_os = "linux")]
mod copying;
#[cfg(target_os = "linux")]
pub use super::native::{
    VolumeSnapshotCapture, VolumeSnapshotPhase, VolumeSnapshotReadLease, VolumeSnapshotStatus,
    VolumeSnapshotStore, VolumeSnapshotStorePolicy, VolumeSnapshotVmControl,
};
#[cfg(all(test, target_os = "linux"))]
pub(crate) use copying::tests::Fixture as CopyFixture;
#[cfg(target_os = "linux")]
pub use copying::{VolumeSnapshotCopyPolicy, VolumeSnapshotDraft, VolumeSnapshotRestoreDraft};

pub const MAX_VOLUME_SNAPSHOT_BYTES: u64 = MAX_MANAGED_VOLUME_BYTES * MAX_BOOT_VOLUMES as u64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeSnapshotSlot {
    pub attachment: ManagedVolumeAttachment,
    pub backing: NativeVolumeReference,
    /// ID of the independent snapshot object, not the original backing ID.
    pub artifact: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeSnapshotIntent {
    pub source: CaptureIdentity,
    pub source_store: Uuid,
    pub barrier: Uuid,
    pub original: GuestVolumeMountReport,
    /// Canonical mount-name order from the original boot, including RO mounts.
    pub slots: Vec<VolumeSnapshotSlot>,
}

fn conflict(message: &'static str) -> ApiError {
    ApiError::new(ErrorCode::Conflict, message)
}

fn fingerprint(domain: &[u8], value: &impl Serialize) -> Result<String, ApiError> {
    let bytes =
        serde_json::to_vec(value).map_err(|_| conflict("volume snapshot cannot be encoded"))?;
    if bytes.len() > 65536 {
        return Err(conflict("volume snapshot metadata exceeds its bound"));
    }
    let mut sum = Sha256::new();
    sum.update(domain);
    sum.update(bytes);
    Ok(format!("{:x}", sum.finalize()))
}

impl VolumeSnapshotIntent {
    pub fn validate(&self, max_bytes: u64) -> Result<u64, ApiError> {
        self.original
            .validate(&self.original.plan)
            .map_err(conflict)?;
        let source = &self.source;
        let identity = [
            source.installation,
            source.sandbox,
            source.source_generation,
            source.capture,
            self.source_store,
            self.barrier,
        ];
        let mut used = identity.into_iter().collect::<BTreeSet<_>>();
        if identity.iter().any(Uuid::is_nil)
            || used.len() != identity.len()
            || !sha(&source.request_sha256)
            || self.original.plan.generation != source.source_generation
            || self.slots.len() != self.original.mounts.len()
            || max_bytes == 0
            || max_bytes > MAX_VOLUME_SNAPSHOT_BYTES
        {
            return Err(conflict("volume snapshot source, mounts or budget differ"));
        }
        let mut backings = BTreeSet::new();
        let mut bytes = 0u64;
        let mut previous = None;
        for (slot, mount) in self.slots.iter().zip(&self.original.mounts) {
            let attachment = &slot.attachment;
            let backing = &slot.backing;
            let device = &mount.device;
            attachment.validate()?;
            backing.validate_for(&attachment.volume)?;
            let ids = [
                attachment.attachment,
                attachment.volume.volume,
                attachment.volume.generation,
                attachment.volume.creation,
                backing.disk,
                slot.artifact,
            ];
            if ids.iter().any(Uuid::is_nil)
                || ids.into_iter().any(|id| !used.insert(id))
                || attachment.target != source.sandbox
                || attachment.volume.installation != source.installation
                || attachment.mount_name != device.mount_name
                || previous.is_some_and(|name| name >= attachment.mount_name.as_str())
                || attachment.read_only != device.read_only
                || backing.store != self.source_store
                || backing.fingerprint()? != attachment.reference_sha256
                || !backings.insert((backing.backing.device, backing.backing.inode))
                || backing.filesystem_uuid != device.filesystem_uuid
                || backing.capacity_bytes != device.capacity_bytes
                || firecracker_file_serial(backing.backing.device, 0, backing.backing.inode)
                    != device.serial
            {
                return Err(conflict(
                    "volume snapshot slot crosses its original mount or backing",
                ));
            }
            previous = Some(attachment.mount_name.as_str());
            bytes = bytes
                .checked_add(device.capacity_bytes)
                .ok_or_else(|| conflict("volume snapshot size overflow"))?;
        }
        if bytes > max_bytes {
            return Err(conflict(
                "volume snapshot exceeds its original byte reservation",
            ));
        }
        Ok(bytes)
    }

    pub fn fingerprint(&self) -> Result<String, ApiError> {
        self.validate(MAX_VOLUME_SNAPSHOT_BYTES)?;
        fingerprint(b"goldenhoop.native-volume-snapshot.intent.v1\0", self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeSnapshotArtifact {
    pub id: Uuid,
    pub sha256: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeSnapshotManifest {
    pub format: u16,
    pub intent: VolumeSnapshotIntent,
    pub frozen: GuestVolumeBarrierInfo,
    pub artifacts: Vec<VolumeSnapshotArtifact>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeSnapshotReference {
    pub installation: Uuid,
    pub capture: Uuid,
    pub manifest_sha256: String,
}

/// Cold import into new volume identities, ordered exactly like the snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeRestoreRequest {
    pub restore: Uuid,
    pub snapshot: VolumeSnapshotReference,
    pub volumes: Vec<ManagedVolumeRequest>,
}

impl VolumeRestoreRequest {
    pub fn validate(&self, installation: Uuid) -> Result<u64, ApiError> {
        let mut ids = BTreeSet::from([installation, self.restore, self.snapshot.capture]);
        if self.snapshot.installation != installation
            || ids.len() != 3
            || ids.contains(&Uuid::nil())
            || !sha(&self.snapshot.manifest_sha256)
            || !(1..=MAX_BOOT_VOLUMES).contains(&self.volumes.len())
        {
            return Err(conflict("volume restore original request is invalid"));
        }
        let mut bytes = 0_u64;
        for volume in &self.volumes {
            volume.validate()?;
            if volume.installation != installation
                || ![volume.volume, volume.generation, volume.creation]
                    .into_iter()
                    .all(|id| ids.insert(id))
            {
                return Err(conflict(
                    "volume restore needs a distinct identity for each target",
                ));
            }
            bytes += volume.spec.capacity_bytes;
        }
        Ok(bytes)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VolumeRestorePhase {
    Reserved,
    Publishing,
    Ready,
    Aborting,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeRestoreStatus {
    pub restore: Uuid,
    pub phase: VolumeRestorePhase,
    pub references: Vec<NativeVolumeReference>,
}

/// Immutable origin of one imported disk. Only the predecessor fingerprint is
/// retained, so repeatedly snapshotting restored disks does not nest metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct VolumeRestoreLineage {
    pub(super) restore: Uuid,
    pub(super) snapshot: VolumeSnapshotReference,
    pub(super) slot: usize,
    pub(super) source_store: Uuid,
    pub(super) source_volume: Uuid,
    pub(super) source_generation: Uuid,
    pub(super) source_disk: Uuid,
    pub(super) source_backing: BackingIdentity,
    pub(super) source_reference_sha256: String,
    pub(super) filesystem_uuid: Uuid,
    pub(super) read_only: bool,
    pub(super) artifact: VolumeSnapshotArtifact,
}

impl VolumeRestoreLineage {
    #[cfg(target_os = "linux")]
    pub(super) fn from_manifest(
        manifest: &VolumeSnapshotManifest,
        snapshot: &VolumeSnapshotReference,
        restore: Uuid,
        slot: usize,
    ) -> Result<Self, ApiError> {
        let source = manifest
            .intent
            .slots
            .get(slot)
            .ok_or_else(|| conflict("volume restore slot is outside its original manifest"))?;
        let artifact = manifest
            .artifacts
            .get(slot)
            .ok_or_else(|| conflict("volume restore artifact is absent"))?;
        Ok(Self {
            restore,
            snapshot: snapshot.clone(),
            slot,
            source_store: source.backing.store,
            source_volume: source.backing.volume,
            source_generation: source.backing.generation,
            source_disk: source.backing.disk,
            source_backing: source.backing.backing.clone(),
            source_reference_sha256: source.attachment.reference_sha256.clone(),
            filesystem_uuid: source.backing.filesystem_uuid,
            read_only: source.attachment.read_only,
            artifact: artifact.clone(),
        })
    }

    pub(super) fn validate_target(&self, target: &ManagedVolumeRequest) -> Result<(), ApiError> {
        if self.snapshot.installation != target.installation
            || self.slot >= MAX_BOOT_VOLUMES
            || [
                self.restore,
                self.snapshot.capture,
                self.source_store,
                self.source_volume,
                self.source_generation,
                self.source_disk,
                self.filesystem_uuid,
                self.artifact.id,
            ]
            .into_iter()
            .any(|id| id.is_nil())
            || self.restore == self.snapshot.capture
            || target.volume == self.source_volume
            || target.generation == self.source_generation
            || self.artifact.size_bytes != target.spec.capacity_bytes
            || self.source_backing.inode == 0
            || self.source_backing.birth_nanoseconds >= 1_000_000_000
            || !sha(&self.snapshot.manifest_sha256)
            || !sha(&self.source_reference_sha256)
            || !sha(&self.artifact.sha256)
        {
            return Err(conflict(
                "restored volume differs from its original slot lineage",
            ));
        }
        Ok(())
    }

    pub(super) fn fingerprint(&self) -> Result<String, ApiError> {
        fingerprint(b"goldenhoop.native-volume.restore-slot.v1\0", self)
    }
}

impl VolumeSnapshotManifest {
    pub fn validate(&self, max_bytes: u64) -> Result<u64, ApiError> {
        let bytes = self.intent.validate(max_bytes)?;
        self.frozen
            .validate(&self.intent.original, self.intent.barrier)
            .map_err(conflict)?;
        if self.format != 1
            || self.frozen.phase != GuestBarrierPhase::Quiesced
            || self.artifacts.len() != self.intent.slots.len()
            || self
                .artifacts
                .iter()
                .zip(&self.intent.slots)
                .any(|(disk, slot)| {
                    disk.id != slot.artifact
                        || disk.size_bytes != slot.backing.capacity_bytes
                        || !sha(&disk.sha256)
                })
        {
            return Err(conflict(
                "volume snapshot freeze, format or artifact set differs",
            ));
        }
        Ok(bytes)
    }

    pub fn reference(&self) -> Result<VolumeSnapshotReference, ApiError> {
        self.validate(MAX_VOLUME_SNAPSHOT_BYTES)?;
        Ok(VolumeSnapshotReference {
            installation: self.intent.source.installation,
            capture: self.intent.source.capture,
            manifest_sha256: fingerprint(b"goldenhoop.native-volume-snapshot.manifest.v1\0", self)?,
        })
    }

    /// Check against a reference pinned separately by the trusted store. The
    /// manifest cannot certify its own identity or an operation's readiness.
    pub fn admit(
        &self,
        original: &VolumeSnapshotReference,
        max_bytes: u64,
    ) -> Result<u64, ApiError> {
        let bytes = self.validate(max_bytes)?;
        if &self.reference()? != original {
            return Err(conflict(
                "volume snapshot manifest digest or original identity differs",
            ));
        }
        Ok(bytes)
    }
}
