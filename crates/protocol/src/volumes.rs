//! Public volume resources. Provider paths, inodes and receipts stay private.
use crate::{ApiError, CleanupState, ErrorCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use utoipa::ToSchema;
use uuid::Uuid;

/// Smallest supported managed-volume capacity (4 MiB).
pub const MIN_MANAGED_VOLUME_BYTES: u64 = 4 * 1024 * 1024;
/// Largest supported managed-volume capacity (16 GiB).
pub const MAX_MANAGED_VOLUME_BYTES: u64 = 16 * 1024 * 1024 * 1024;
/// Maximum number of distinct managed volumes attached to one sandbox.
pub const MAX_SANDBOX_VOLUMES: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateVolume {
    pub profile: String,
    /// Requested size in bytes, aligned to 4 KiB and within the managed-volume bounds.
    pub capacity_bytes: u64,
}
impl CreateVolume {
    /// Check the profile identifier and requested capacity before sending the request.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidRequest`] for an empty or oversized profile, characters
    /// other than ASCII letters, digits, dash, underscore or dot, or a capacity outside the
    /// aligned bounds. The profile name limit is 128 bytes.
    pub fn validate(&self) -> Result<(), ApiError> {
        if self.profile.is_empty()
            || self.profile.len() > 128
            || !self
                .profile
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
            || !(MIN_MANAGED_VOLUME_BYTES..=MAX_MANAGED_VOLUME_BYTES).contains(&self.capacity_bytes)
            || !self.capacity_bytes.is_multiple_of(4096)
        {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "managed volume bounds or profile are invalid",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum VolumeState {
    Pending,
    Provisioning,
    Ready,
    Unknown,
    Deleting,
    Collected,
}

/// Provisioning and cleanup record for persistent storage independent of a sandbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Volume {
    pub id: Uuid,
    pub profile: String,
    pub capacity_bytes: u64,
    pub state: VolumeState,
    pub cleanup: CleanupState,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct VolumePage {
    pub items: Vec<Volume>,
    pub next_cursor: Option<Uuid>,
}

/// Mount a provisioned volume at `/workspace/volumes/<mount_name>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct VolumeMount {
    pub volume_id: Uuid,
    /// Single path component below `/workspace/volumes/`; see [`valid_volume_mount_name`].
    pub mount_name: String,
    /// Mount without write access. Defaults to false.
    #[serde(default)]
    pub read_only: bool,
}

/// Return whether a name has 1–48 ASCII characters, starts with a letter or digit, and
/// otherwise contains only letters, digits, dash or underscore.
pub fn valid_volume_mount_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 48
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// Validate the IDs, names and count of a proposed mount set.
///
/// # Errors
///
/// Returns [`ErrorCode::InvalidRequest`] for more than [`MAX_SANDBOX_VOLUMES`] mounts, a nil or
/// duplicate volume ID, or an invalid or duplicate mount name. Storage existence and runtime
/// compatibility are checked separately.
pub fn validate_volume_mounts(mounts: &[VolumeMount]) -> Result<(), ApiError> {
    let mut ids = BTreeSet::new();
    let mut names = BTreeSet::new();
    if mounts.len() > MAX_SANDBOX_VOLUMES
        || mounts.iter().any(|mount| {
            mount.volume_id.is_nil()
                || !ids.insert(mount.volume_id)
                || !names.insert(&mount.mount_name)
                || !valid_volume_mount_name(&mount.mount_name)
        })
    {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "volumes need distinct IDs and valid mount names",
        ));
    }
    Ok(())
}
