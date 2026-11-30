//! Private managed-volume intents. Stored receipts and user JSON do not grant
//! fresh provisioning, attachment, detach, or collection authority.
use goldenhoop_protocol::{ApiError, ErrorCode, valid_volume_mount_name};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub use goldenhoop_protocol::{MAX_MANAGED_VOLUME_BYTES, MIN_MANAGED_VOLUME_BYTES};

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedVolumeLimits {
    pub count: u32,
    pub capacity_bytes: u64,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManagedVolumeAction {
    Provision,
    Reconcile,
    Collect,
}

#[derive(Clone, Debug)]
pub enum ManagedVolumeObservation {
    Pending,
    Ready(ManagedVolumeProvisioned),
    Collected(ManagedVolumeCollected),
}

pub fn managed_volumes_unsupported() -> ApiError {
    ApiError::new(
        ErrorCode::UnsupportedCapability,
        "managed volumes are not configured for this driver",
    )
}

fn conflict(message: &str) -> ApiError {
    ApiError::new(ErrorCode::Conflict, message)
}
fn digest(prefix: &[u8], value: &impl Serialize) -> Result<String, ApiError> {
    let mut digest = Sha256::new();
    digest.update(prefix);
    digest.update(
        serde_json::to_vec(value).map_err(|_| conflict("volume intent cannot be encoded"))?,
    );
    Ok(format!("{:x}", digest.finalize()))
}
fn valid_sha(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}
fn reference(value: &serde_json::Value) -> Result<(), ApiError> {
    if value.as_object().is_none_or(|value| value.is_empty())
        || serde_json::to_vec(value)
            .map_err(|_| conflict("volume reference cannot be encoded"))?
            .len()
            > 65536
    {
        return Err(conflict("volume reference is missing or exceeds its bound"));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedVolumeSpec {
    pub profile: String,
    pub capacity_bytes: u64,
}
impl ManagedVolumeSpec {
    pub fn validate(&self) -> Result<(), ApiError> {
        goldenhoop_protocol::CreateVolume {
            profile: self.profile.clone(),
            capacity_bytes: self.capacity_bytes,
        }
        .validate()
    }
    pub fn fingerprint(&self) -> Result<String, ApiError> {
        self.validate()?;
        digest(b"goldenhoop.managed-volume.spec.v1\0", self)
    }
}
impl From<goldenhoop_protocol::CreateVolume> for ManagedVolumeSpec {
    fn from(value: goldenhoop_protocol::CreateVolume) -> Self {
        Self {
            profile: value.profile,
            capacity_bytes: value.capacity_bytes,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedVolumeRequest {
    pub installation: Uuid,
    pub volume: Uuid,
    pub generation: Uuid,
    pub creation: Uuid,
    pub spec: ManagedVolumeSpec,
}
impl ManagedVolumeRequest {
    pub fn validate(&self) -> Result<(), ApiError> {
        self.spec.validate()?;
        let ids = [
            self.installation,
            self.volume,
            self.generation,
            self.creation,
        ];
        if ids.iter().any(Uuid::is_nil)
            || ids.iter().collect::<std::collections::BTreeSet<_>>().len() != ids.len()
        {
            return Err(conflict("managed volume identity is invalid"));
        }
        Ok(())
    }
    pub fn fingerprint(&self) -> Result<String, ApiError> {
        self.validate()?;
        digest(b"goldenhoop.managed-volume.request.v1\0", self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedVolumeAttachment {
    pub attachment: Uuid,
    pub volume: ManagedVolumeRequest,
    /// Identity of the original protected backing, not a mutable data digest.
    pub reference_sha256: String,
    pub target: Uuid,
    /// PID1 maps this single component beneath /workspace/volumes.
    pub mount_name: String,
    pub read_only: bool,
}
impl ManagedVolumeAttachment {
    pub fn validate(&self) -> Result<(), ApiError> {
        self.volume.validate()?;
        if self.attachment.is_nil()
            || self.target.is_nil()
            || [
                self.volume.volume,
                self.volume.generation,
                self.volume.creation,
                self.target,
            ]
            .contains(&self.attachment)
            || [
                self.volume.installation,
                self.volume.volume,
                self.volume.generation,
                self.volume.creation,
            ]
            .contains(&self.target)
            || self.attachment == self.volume.installation
            || !valid_sha(&self.reference_sha256)
            || !valid_volume_mount_name(&self.mount_name)
        {
            return Err(conflict(
                "volume attachment differs from its original identity or mount",
            ));
        }
        Ok(())
    }
    pub fn fingerprint(&self) -> Result<String, ApiError> {
        self.validate()?;
        digest(b"goldenhoop.managed-volume.attachment.v1\0", self)
    }
    pub fn reference_fingerprint(reference_value: &serde_json::Value) -> Result<String, ApiError> {
        reference(reference_value)?;
        digest(b"goldenhoop.managed-volume.reference.v1\0", reference_value)
    }
}

/// Construct only after an authenticated provider has freshly verified the
/// original owned backing. This type cannot be deserialized from a saved ACK.
#[derive(Clone, Debug)]
pub struct ManagedVolumeProvisioned {
    request_sha256: String,
    reference: serde_json::Value,
}
impl ManagedVolumeProvisioned {
    pub fn from_provider(
        request: &ManagedVolumeRequest,
        original_reference: serde_json::Value,
    ) -> Result<Self, ApiError> {
        reference(&original_reference)?;
        Ok(Self {
            request_sha256: request.fingerprint()?,
            reference: original_reference,
        })
    }
    pub fn validate_for(&self, request: &ManagedVolumeRequest) -> Result<(), ApiError> {
        if self.request_sha256 != request.fingerprint()? {
            return Err(conflict("volume backing belongs to another creation"));
        }
        reference(&self.reference)
    }
    pub fn reference(&self) -> &serde_json::Value {
        &self.reference
    }
}

/// A fresh provider observation of this exact original attachment or closure.
/// Inspection of stored metadata is not a substitute for native observation.
#[derive(Clone, Debug)]
pub struct ManagedVolumeAttachmentObservation {
    request_sha256: String,
    closed: bool,
    receipt: serde_json::Value,
}
impl ManagedVolumeAttachmentObservation {
    pub fn from_provider(
        request: &ManagedVolumeAttachment,
        closed: bool,
        receipt: serde_json::Value,
    ) -> Result<Self, ApiError> {
        reference(&receipt)?;
        Ok(Self {
            request_sha256: request.fingerprint()?,
            closed,
            receipt,
        })
    }
    pub fn validate_for(
        &self,
        request: &ManagedVolumeAttachment,
        closed: bool,
    ) -> Result<(), ApiError> {
        if self.request_sha256 != request.fingerprint()? || self.closed != closed {
            return Err(conflict(
                "volume attachment observation differs from its original intent",
            ));
        }
        reference(&self.receipt)
    }
    pub fn receipt(&self) -> &serde_json::Value {
        &self.receipt
    }
}

#[derive(Clone, Debug)]
pub struct ManagedVolumeCollected {
    request_sha256: String,
    receipt: serde_json::Value,
}
impl ManagedVolumeCollected {
    pub fn from_provider(
        request: &ManagedVolumeRequest,
        receipt: serde_json::Value,
    ) -> Result<Self, ApiError> {
        reference(&receipt)?;
        Ok(Self {
            request_sha256: request.fingerprint()?,
            receipt,
        })
    }
    pub fn validate_for(&self, request: &ManagedVolumeRequest) -> Result<(), ApiError> {
        if self.request_sha256 != request.fingerprint()? {
            return Err(conflict("volume collection belongs to another creation"));
        }
        reference(&self.receipt)
    }
    pub fn receipt(&self) -> &serde_json::Value {
        &self.receipt
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> ManagedVolumeRequest {
        ManagedVolumeRequest {
            installation: Uuid::new_v4(),
            volume: Uuid::new_v4(),
            generation: Uuid::new_v4(),
            creation: Uuid::new_v4(),
            spec: ManagedVolumeSpec {
                profile: "native-volume-fixture".into(),
                capacity_bytes: MIN_MANAGED_VOLUME_BYTES,
            },
        }
    }

    #[test]
    fn volume_bounds_mount_components_and_complete_owner_identity_are_bound() {
        let original = request();
        let mut changed = original.clone();
        for capacity in [
            0,
            MIN_MANAGED_VOLUME_BYTES - 1,
            MIN_MANAGED_VOLUME_BYTES + 1,
            MAX_MANAGED_VOLUME_BYTES + 4096,
        ] {
            changed.spec.capacity_bytes = capacity;
            assert!(changed.validate().is_err());
        }
        changed = original.clone();
        changed.generation = changed.volume;
        assert!(changed.validate().is_err());
        let mut attachment = ManagedVolumeAttachment {
            attachment: Uuid::new_v4(),
            volume: original.clone(),
            reference_sha256: "a".repeat(64),
            target: Uuid::new_v4(),
            mount_name: "data_1".into(),
            read_only: false,
        };
        let hash = attachment.fingerprint().unwrap();
        attachment.read_only = true;
        assert_ne!(hash, attachment.fingerprint().unwrap());
        for mount in [
            "",
            "../data",
            "/host",
            "a/b",
            "a\\b",
            "_data",
            "data:stream",
        ] {
            attachment.mount_name = mount.into();
            assert!(attachment.validate().is_err());
        }
        attachment.mount_name = "data".into();
        attachment.target = original.installation;
        assert!(attachment.validate().is_err());
        let mut unknown = serde_json::to_value(&original).unwrap();
        unknown["host_path"] = "/etc".into();
        assert!(serde_json::from_value::<ManagedVolumeRequest>(unknown).is_err());
    }

    #[test]
    fn synthetic_provider_observations_bind_generation_reference_target_and_closure_kind() {
        let original = request();
        let reference = serde_json::json!({"synthetic_backing":original.generation});
        let ready = ManagedVolumeProvisioned::from_provider(&original, reference.clone()).unwrap();
        let mut changed = original.clone();
        changed.generation = Uuid::new_v4();
        assert!(ready.validate_for(&changed).is_err());
        let collected =
            ManagedVolumeCollected::from_provider(&original, reference.clone()).unwrap();
        assert!(collected.validate_for(&changed).is_err());
        let mut attachment = ManagedVolumeAttachment {
            attachment: Uuid::new_v4(),
            volume: original,
            reference_sha256: ManagedVolumeAttachment::reference_fingerprint(&reference).unwrap(),
            target: Uuid::new_v4(),
            mount_name: "data".into(),
            read_only: false,
        };
        let observation =
            ManagedVolumeAttachmentObservation::from_provider(&attachment, false, reference)
                .unwrap();
        assert!(observation.validate_for(&attachment, true).is_err());
        attachment.target = Uuid::new_v4();
        assert!(observation.validate_for(&attachment, false).is_err());
        assert!(ManagedVolumeProvisioned::from_provider(&changed, serde_json::json!({})).is_err());
        assert!(
            ManagedVolumeProvisioned::from_provider(
                &changed,
                serde_json::json!({"oversize":"a".repeat(65536)})
            )
            .is_err()
        );
    }
}
