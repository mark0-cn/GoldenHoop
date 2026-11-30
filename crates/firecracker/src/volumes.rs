//! Protected native data-volume ownership. A reference describes the original
//! backing inode and format lineage, never the current mutable data digest.
use goldenhoop_protocol::{ApiError, ErrorCode};
use goldenhoop_runtime::volumes::{ManagedVolumeAttachment, ManagedVolumeRequest};
use serde::{Deserialize, Serialize};
use snapshot::VolumeRestoreLineage;
use uuid::Uuid;

pub const VOLUME_METADATA_BUSY: &str =
    "native volume metadata is busy; inspect the original operation";

/// An unchanged native operation deferred by a volume metadata lock.
pub fn volume_metadata_busy(error: &ApiError) -> bool {
    error.code == ErrorCode::BackendUnavailable
        && error.retryable
        && error.message == VOLUME_METADATA_BUSY
}

/// For guard reads performed before a native effect. A busy store lock
/// refuses that effect while the original VM remains owned and unchanged.
#[cfg(target_os = "linux")]
pub(crate) fn retryable_metadata_error(
    error: &(dyn std::error::Error + Send + Sync + 'static),
) -> Option<ApiError> {
    error
        .downcast_ref::<ApiError>()
        .filter(|error| volume_metadata_busy(error))
        .cloned()
}

pub mod snapshot;

#[cfg(target_os = "linux")]
mod native;
#[cfg(target_os = "linux")]
pub(crate) use native::{
    BoundVolumeRestoreOutcome, NativeNamedVolumeBoot, VolumeBootBinding,
    volume_probe_mount_identity,
};
#[cfg(target_os = "linux")]
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeVolumeStoreConfig {
    pub path: std::path::PathBuf,
    pub policy: NativeVolumePolicy,
}
#[cfg(target_os = "linux")]
pub use native::{
    NativeMountPreparationObservation, NativePreparedAttachment, NativePreparedVolumeBoot,
    NativeVolumeBootPreparationObservation, NativeVolumePolicy, NativeVolumeStore,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackingIdentity {
    device: u64,
    inode: u64,
    birth_seconds: u64,
    birth_nanoseconds: u32,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeVolumeReference {
    format: u16,
    store: Uuid,
    disk: Uuid,
    installation: Uuid,
    volume: Uuid,
    generation: Uuid,
    creation: Uuid,
    request_sha256: String,
    filesystem_uuid: Uuid,
    capacity_bytes: u64,
    backing: BackingIdentity,
    /// Hash of the original format manifest (v1) or restore receipt (v2).
    initial_format_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    restored: Option<VolumeRestoreLineage>,
}
impl NativeVolumeReference {
    #[cfg(target_os = "linux")]
    pub(crate) fn is_restored(&self) -> bool {
        self.restored.is_some()
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn matches_restore(
        &self,
        binding: &goldenhoop_runtime::volume_snapshots::VolumeRestoreBinding,
        slot: usize,
    ) -> bool {
        self.store == binding.source.destination
            && self.restored.as_ref().is_some_and(|origin| {
                origin.restore == binding.restore
                    && origin.snapshot == binding.source.reference
                    && origin.slot == slot
            })
    }

    pub fn validate_for(&self, request: &ManagedVolumeRequest) -> Result<(), ApiError> {
        let bad = || {
            ApiError::new(
                ErrorCode::Conflict,
                "native volume original reference differs",
            )
        };
        request.validate()?;
        if self.store.is_nil()
            || self.disk.is_nil()
            || self.store == self.disk
            || self.installation != request.installation
            || self.volume != request.volume
            || self.generation != request.generation
            || self.creation != request.creation
            || self.request_sha256 != request.fingerprint()?
            || self.capacity_bytes != request.spec.capacity_bytes
            || self.backing.inode == 0
            || self.backing.birth_nanoseconds >= 1_000_000_000
            || !sha(&self.initial_format_sha256)
        {
            return Err(bad());
        }
        match (&self.restored, self.format) {
            (None, 1) if self.filesystem_uuid == request.generation => {}
            (Some(lineage), 2) => {
                lineage.validate_target(request)?;
                if self.filesystem_uuid != lineage.filesystem_uuid
                    || self.backing == lineage.source_backing
                    || self.disk == lineage.source_disk
                    || self.initial_format_sha256 != lineage.fingerprint()?
                {
                    return Err(bad());
                }
            }
            _ => return Err(bad()),
        }
        Ok(())
    }
    pub fn value(&self) -> Result<serde_json::Value, ApiError> {
        serde_json::to_value(self).map_err(|_| {
            ApiError::new(
                ErrorCode::Internal,
                "native volume reference cannot be encoded",
            )
        })
    }
    pub fn fingerprint(&self) -> Result<String, ApiError> {
        ManagedVolumeAttachment::reference_fingerprint(&self.value()?)
    }
}
fn sha(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeVolumePhase {
    Reserved,
    Formatting,
    Publishing,
    Ready,
    Failed,
    Collecting,
    Collected,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeVolumeStatus {
    pub request: ManagedVolumeRequest,
    pub phase: NativeVolumePhase,
    pub closed: bool,
    pub reserved: bool,
    pub producer_settled: bool,
    pub reference: Option<NativeVolumeReference>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeVolumeLeaseStatus {
    pub request: ManagedVolumeAttachment,
    pub closed: bool,
    pub dispatched: bool,
}
