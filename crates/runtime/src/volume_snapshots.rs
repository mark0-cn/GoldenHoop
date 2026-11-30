//! Private volume snapshot bindings. The public manifest never carries a host
//! backing path, lease receipt, or native restore authority.
use crate::{
    RuntimeHandle,
    volumes::{
        ManagedVolumeAttachment, ManagedVolumeCollected, ManagedVolumeProvisioned,
        ManagedVolumeRequest,
    },
};
use goldenhoop_protocol::{ApiError, ErrorCode, MAX_SANDBOX_VOLUMES};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

fn conflict(message: &'static str) -> ApiError {
    ApiError::new(ErrorCode::Conflict, message)
}

fn valid_sha(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// The entire observed attachment set, in canonical mount-name order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeCaptureRequest {
    pub installation: Uuid,
    pub capture: Uuid,
    pub source: RuntimeHandle,
    pub attachments: Vec<ManagedVolumeAttachment>,
}

impl VolumeCaptureRequest {
    pub fn validate(&self) -> Result<(), ApiError> {
        let mut ids = BTreeSet::from([self.installation, self.capture, self.source.sandbox_id]);
        if ids.len() != 3
            || ids.contains(&Uuid::nil())
            || self.source.profile.is_empty()
            || self.source.profile.len() > 128
            || self.source.backend_ref.is_empty()
            || self.source.backend_ref.len() > 1024
            || !(1..=MAX_SANDBOX_VOLUMES).contains(&self.attachments.len())
        {
            return Err(conflict(
                "volume capture source or attachment count differs",
            ));
        }
        let mut previous = None;
        for attachment in &self.attachments {
            attachment.validate()?;
            if attachment.target != self.source.sandbox_id
                || attachment.volume.installation != self.installation
                || attachment.volume.spec.profile != self.source.profile
                || previous.is_some_and(|old| old >= attachment.mount_name.as_str())
                || ![
                    attachment.attachment,
                    attachment.volume.volume,
                    attachment.volume.generation,
                    attachment.volume.creation,
                ]
                .into_iter()
                .all(|id| ids.insert(id))
            {
                return Err(conflict(
                    "volume capture attachment differs from its source",
                ));
            }
            previous = Some(attachment.mount_name.as_str());
        }
        Ok(())
    }

    pub fn fingerprint(&self) -> Result<String, ApiError> {
        self.validate()?;
        let bytes =
            serde_json::to_vec(self).map_err(|_| conflict("volume capture cannot encode"))?;
        let mut hash = Sha256::new();
        hash.update(b"goldenhoop.volume-capture.request.v1\0");
        hash.update(bytes);
        Ok(format!("{:x}", hash.finalize()))
    }
}

/// Before dispatch, the worker binds the original request to the protected
/// snapshot store that will own it. Reconciliation cannot adopt a replacement.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeCaptureBinding {
    pub request: VolumeCaptureRequest,
    pub store: Uuid,
}

impl VolumeCaptureBinding {
    pub fn validate(&self) -> Result<(), ApiError> {
        self.request.validate()?;
        if self.store.is_nil()
            || [
                self.request.installation,
                self.request.capture,
                self.request.source.sandbox_id,
            ]
            .contains(&self.store)
        {
            return Err(conflict("original volume snapshot store identity differs"));
        }
        Ok(())
    }
}

/// This wire/disk receipt is private. It is issued only after publishing the
/// exclusive closed claim for this ID, never on a missing lookup by itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeCaptureRefusalReceipt {
    pub format: u16,
    pub installation: Uuid,
    pub capture: Uuid,
    pub store: Uuid,
    pub request_sha256: String,
}

impl VolumeCaptureRefusalReceipt {
    pub fn for_binding(binding: &VolumeCaptureBinding) -> Result<Self, ApiError> {
        binding.validate()?;
        Ok(Self {
            format: 1,
            installation: binding.request.installation,
            capture: binding.request.capture,
            store: binding.store,
            request_sha256: binding.request.fingerprint()?,
        })
    }

    pub fn validate_for(&self, binding: &VolumeCaptureBinding) -> Result<(), ApiError> {
        if self != &Self::for_binding(binding)? {
            return Err(conflict(
                "volume capture refusal crosses its original dispatch",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VolumeCaptureAction {
    Start,
    Reconcile,
    Collect,
}

#[derive(Clone, Debug)]
pub enum VolumeCaptureState {
    Pending,
    Ready(VolumeCaptureReady),
    Refused(VolumeCaptureRefusalReceipt),
    Failed { source_released: bool },
    Collected,
}

/// A private observation from the authenticated manager, never from a public
/// request body. The SQLite consumer verifies the same dispatch again.
#[derive(Clone, Debug)]
pub struct VolumeCaptureObservation {
    capture: Uuid,
    store: Uuid,
    request_sha256: String,
    state: VolumeCaptureState,
}

impl VolumeCaptureObservation {
    pub fn from_provider(
        binding: &VolumeCaptureBinding,
        state: VolumeCaptureState,
    ) -> Result<Self, ApiError> {
        binding.validate()?;
        if let VolumeCaptureState::Ready(evidence) = &state {
            evidence.validate_for(binding)?;
        }
        if let VolumeCaptureState::Refused(receipt) = &state {
            receipt.validate_for(binding)?;
        }
        Ok(Self {
            capture: binding.request.capture,
            store: binding.store,
            request_sha256: binding.request.fingerprint()?,
            state,
        })
    }

    pub fn validate_for(&self, binding: &VolumeCaptureBinding) -> Result<(), ApiError> {
        binding.validate()?;
        if self.capture != binding.request.capture
            || self.store != binding.store
            || self.request_sha256 != binding.request.fingerprint()?
        {
            return Err(conflict(
                "volume capture progress differs from its dispatch",
            ));
        }
        Ok(())
    }

    pub fn capture(&self) -> Uuid {
        self.capture
    }

    pub fn state(&self) -> &VolumeCaptureState {
        &self.state
    }
}

/// A private pointer to the same installation's immutable native publication.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeSnapshotReference {
    pub installation: Uuid,
    pub capture: Uuid,
    pub manifest_sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeCaptureArtifact {
    pub attachment: Uuid,
    pub id: Uuid,
    pub sha256: String,
    pub size_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeCaptureRuntime {
    pub architecture: String,
    pub version: String,
}

impl VolumeCaptureRuntime {
    fn validate(&self) -> Result<(), ApiError> {
        if [&self.architecture, &self.version]
            .into_iter()
            .all(|value| {
                !value.is_empty()
                    && value.len() <= 64
                    && value.bytes().all(|byte| byte.is_ascii_graphic())
            })
        {
            Ok(())
        } else {
            Err(conflict("invalid volume capture runtime provenance"))
        }
    }
}

/// Construct only after an authenticated driver verifies all the original
/// published objects and the original source hold is released. A deserialized
/// reference alone cannot grant Ready or release a source fence.
#[derive(Clone, Debug)]
pub struct VolumeCaptureReady {
    store: Uuid,
    request_sha256: String,
    reference: VolumeSnapshotReference,
    artifacts: Vec<VolumeCaptureArtifact>,
    runtime: VolumeCaptureRuntime,
}

impl VolumeCaptureReady {
    pub fn from_provider(
        binding: &VolumeCaptureBinding,
        reference: VolumeSnapshotReference,
        artifacts: Vec<VolumeCaptureArtifact>,
        runtime: VolumeCaptureRuntime,
    ) -> Result<Self, ApiError> {
        binding.validate()?;
        runtime.validate()?;
        let request = &binding.request;
        let request_sha256 = request.fingerprint()?;
        let mut ids = BTreeSet::from([
            binding.store,
            request.installation,
            request.capture,
            request.source.sandbox_id,
        ]);
        for original in &request.attachments {
            ids.extend([
                original.attachment,
                original.volume.volume,
                original.volume.generation,
                original.volume.creation,
            ]);
        }
        if reference.installation != request.installation
            || reference.capture != request.capture
            || !valid_sha(&reference.manifest_sha256)
            || artifacts.len() != request.attachments.len()
            || artifacts
                .iter()
                .zip(&request.attachments)
                .any(|(artifact, original)| {
                    artifact.attachment != original.attachment
                        || artifact.id.is_nil()
                        || !ids.insert(artifact.id)
                        || !valid_sha(&artifact.sha256)
                        || artifact.size_bytes != original.volume.spec.capacity_bytes
                })
        {
            return Err(conflict(
                "volume capture publication differs from the original set",
            ));
        }
        Ok(Self {
            store: binding.store,
            request_sha256,
            reference,
            artifacts,
            runtime,
        })
    }

    pub fn reference(&self) -> &VolumeSnapshotReference {
        &self.reference
    }

    pub fn runtime(&self) -> &VolumeCaptureRuntime {
        &self.runtime
    }

    pub fn public_objects(
        &self,
        binding: &VolumeCaptureBinding,
    ) -> Result<BTreeMap<String, String>, ApiError> {
        self.validate_for(binding)?;
        Ok(binding
            .request
            .attachments
            .iter()
            .zip(&self.artifacts)
            .map(|(attachment, artifact)| {
                (
                    format!("volume:{}", attachment.mount_name),
                    format!("sha256:{}", artifact.sha256),
                )
            })
            .collect())
    }

    fn validate_for(&self, binding: &VolumeCaptureBinding) -> Result<(), ApiError> {
        binding.validate()?;
        if self.store != binding.store || self.request_sha256 != binding.request.fingerprint()? {
            return Err(conflict(
                "volume capture evidence belongs to a different dispatch",
            ));
        }
        Ok(())
    }
}

/// Authenticated admission for a restore. The artifact store and destination
/// volume store are separate authorities; neither can be rediscovered on retry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeRestoreSource {
    pub capture: VolumeCaptureBinding,
    pub reference: VolumeSnapshotReference,
    pub destination: Uuid,
}

impl VolumeRestoreSource {
    pub fn validate(&self) -> Result<(), ApiError> {
        self.capture.validate()?;
        let capture = &self.capture.request;
        if self.reference.installation != capture.installation
            || self.reference.capture != capture.capture
            || !valid_sha(&self.reference.manifest_sha256)
            || [
                Uuid::nil(),
                capture.installation,
                capture.capture,
                capture.source.sandbox_id,
                self.capture.store,
            ]
            .contains(&self.destination)
        {
            return Err(conflict(
                "volume restore source or destination store differs",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeRestoreSlot {
    pub volume: ManagedVolumeRequest,
    pub attachment: Uuid,
}

/// Authorizes one cold import into a fresh sandbox. Slots follow the exact
/// ordered source mount group; caller-supplied backings cannot enter this set.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeRestoreBinding {
    pub source: VolumeRestoreSource,
    pub restore: Uuid,
    pub target: Uuid,
    pub slots: Vec<VolumeRestoreSlot>,
}

impl VolumeRestoreBinding {
    pub fn validate(&self) -> Result<(), ApiError> {
        self.source.validate()?;
        let capture = &self.source.capture.request;
        let mut identities = BTreeSet::from([
            Uuid::nil(),
            capture.installation,
            capture.capture,
            capture.source.sandbox_id,
            self.source.capture.store,
            self.source.destination,
        ]);
        for source in &capture.attachments {
            identities.extend([
                source.attachment,
                source.volume.volume,
                source.volume.generation,
                source.volume.creation,
            ]);
        }
        if !identities.insert(self.restore)
            || !identities.insert(self.target)
            || self.slots.len() != capture.attachments.len()
        {
            return Err(conflict(
                "volume restore does not have its fresh target and slots",
            ));
        }
        for (slot, original) in self.slots.iter().zip(&capture.attachments) {
            slot.volume.validate()?;
            if slot.volume.installation != capture.installation
                || slot.volume.spec != original.volume.spec
                || ![
                    slot.attachment,
                    slot.volume.volume,
                    slot.volume.generation,
                    slot.volume.creation,
                ]
                .into_iter()
                .all(|id| identities.insert(id))
            {
                return Err(conflict(
                    "volume restore slot differs from the original group",
                ));
            }
        }
        Ok(())
    }

    pub fn fingerprint(&self) -> Result<String, ApiError> {
        self.validate()?;
        let bytes = serde_json::to_vec(self)
            .map_err(|_| conflict("volume restore binding cannot encode"))?;
        let mut hash = Sha256::new();
        hash.update(b"goldenhoop.volume-restore.binding.v1\0");
        hash.update(bytes);
        Ok(format!("{:x}", hash.finalize()))
    }
}

/// Only a provider that observes the entire independent import may construct
/// this receipt. A partial set or a stored reference is not import completion.
#[derive(Clone, Debug)]
pub struct VolumeRestoreImported {
    target: Uuid,
    binding_sha256: String,
    volumes: Vec<ManagedVolumeProvisioned>,
}

impl VolumeRestoreImported {
    pub fn from_provider(
        binding: &VolumeRestoreBinding,
        volumes: Vec<ManagedVolumeProvisioned>,
    ) -> Result<Self, ApiError> {
        let value = Self {
            target: binding.target,
            binding_sha256: binding.fingerprint()?,
            volumes,
        };
        value.validate_for(binding)?;
        Ok(value)
    }

    pub fn validate_for(&self, binding: &VolumeRestoreBinding) -> Result<(), ApiError> {
        if self.target != binding.target
            || self.binding_sha256 != binding.fingerprint()?
            || self.volumes.len() != binding.slots.len()
        {
            return Err(conflict(
                "import receipt differs from its complete restore binding",
            ));
        }
        let mut references = BTreeSet::new();
        for (evidence, slot) in self.volumes.iter().zip(&binding.slots) {
            evidence.validate_for(&slot.volume)?;
            if !references.insert(ManagedVolumeAttachment::reference_fingerprint(
                evidence.reference(),
            )?) {
                return Err(conflict("restored volumes share a backing receipt"));
            }
        }
        Ok(())
    }

    pub fn target(&self) -> Uuid {
        self.target
    }

    pub fn volumes(&self) -> &[ManagedVolumeProvisioned] {
        &self.volumes
    }
}

/// Durable proof that the exact restore ID was closed before native import.
/// The provider must permanently exclude any later attempt to claim that ID.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeRestoreRefusalReceipt {
    pub format: u16,
    pub installation: Uuid,
    pub restore: Uuid,
    pub target: Uuid,
    pub store: Uuid,
    pub binding_sha256: String,
}

impl VolumeRestoreRefusalReceipt {
    pub fn for_binding(binding: &VolumeRestoreBinding) -> Result<Self, ApiError> {
        Ok(Self {
            format: 1,
            installation: binding.source.reference.installation,
            restore: binding.restore,
            target: binding.target,
            store: binding.source.destination,
            binding_sha256: binding.fingerprint()?,
        })
    }

    pub fn validate_for(&self, binding: &VolumeRestoreBinding) -> Result<(), ApiError> {
        if self != &Self::for_binding(binding)? {
            return Err(conflict(
                "volume restore refusal differs from its original binding",
            ));
        }
        Ok(())
    }
}

/// Positive physical closure for each member of a restore that started and
/// failed, bound to the same whole-group admission.
#[derive(Clone, Debug)]
pub struct VolumeRestoreRetired {
    target: Uuid,
    binding_sha256: String,
    volumes: Vec<ManagedVolumeCollected>,
}

impl VolumeRestoreRetired {
    pub fn from_provider(
        binding: &VolumeRestoreBinding,
        volumes: Vec<ManagedVolumeCollected>,
    ) -> Result<Self, ApiError> {
        let value = Self {
            target: binding.target,
            binding_sha256: binding.fingerprint()?,
            volumes,
        };
        value.validate_for(binding)?;
        Ok(value)
    }

    pub fn validate_for(&self, binding: &VolumeRestoreBinding) -> Result<(), ApiError> {
        if self.target != binding.target
            || self.binding_sha256 != binding.fingerprint()?
            || self.volumes.len() != binding.slots.len()
        {
            return Err(conflict(
                "volume restore cleanup differs from its original group",
            ));
        }
        for (proof, member) in self.volumes.iter().zip(&binding.slots) {
            proof.validate_for(&member.volume)?;
        }
        Ok(())
    }

    pub fn target(&self) -> Uuid {
        self.target
    }

    pub fn volumes(&self) -> &[ManagedVolumeCollected] {
        &self.volumes
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VolumeRestoreAction {
    Start,
    Reconcile,
}

#[derive(Clone, Debug)]
pub enum VolumeRestoreObservation {
    Pending,
    Imported(VolumeRestoreImported),
    Refused(VolumeRestoreRefusalReceipt),
    Retired(VolumeRestoreRetired),
}
