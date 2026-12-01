//! Private filesystem snapshot observations. A disk copy grants no retained
//! execution IDs or memory continuation, and its source may continue running.
use crate::RuntimeHandle;
use chrono::{DateTime, Utc};
use goldenhoop_protocol::{
    ApiError, CreateSandbox, ErrorCode, Sandbox, SnapshotKind, SnapshotManifest,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct RootfsCaptureRequest {
    pub id: Uuid,
    pub source: Sandbox,
    pub handle: RuntimeHandle,
    pub created_at: DateTime<Utc>,
}
impl RootfsCaptureRequest {
    pub fn validate_identity(&self) -> Result<(), ApiError> {
        if self.id.is_nil()
            || self.source.id.is_nil()
            || self.source.id != self.handle.sandbox_id
            || self.source.profile != self.handle.profile
            || self.handle.backend_ref.is_empty()
        {
            return Err(conflict(
                "rootfs capture differs from its original source identity",
            ));
        }
        Ok(())
    }
}
#[derive(Debug, Clone)]
pub struct RootfsCaptureObservation {
    pub id: Uuid,
    pub source: RuntimeHandle,
    /// Only an actual original-source recovery/never-dispatched closure can
    /// release the worker's source fence, including after a failed inspection.
    pub source_released: bool,
    pub state: RootfsCaptureState,
}
#[derive(Debug, Clone)]
pub enum RootfsCaptureState {
    Pending,
    Unknown(ApiError),
    Ready {
        manifest: Box<SnapshotManifest>,
        reference: serde_json::Value,
    },
    Failed(ApiError),
    Refused {
        reason: ApiError,
        receipt: serde_json::Value,
    },
    Collected,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RootfsRestoreRequest {
    pub snapshot_id: Uuid,
    pub restoration: Uuid,
    pub source: RuntimeHandle,
    pub target: Sandbox,
    pub request: CreateSandbox,
    pub manifest: SnapshotManifest,
    pub reference: serde_json::Value,
}
fn conflict(message: &str) -> ApiError {
    ApiError::new(ErrorCode::Conflict, message)
}
impl RootfsRestoreRequest {
    pub fn validate_identity(&self) -> Result<(), ApiError> {
        if [
            self.snapshot_id,
            self.restoration,
            self.source.sandbox_id,
            self.target.id,
        ]
        .iter()
        .any(Uuid::is_nil)
            || self.source.sandbox_id == self.target.id
            || self.source.profile != self.target.profile
            || self.source.backend_ref.is_empty()
            || self.target.profile != self.request.profile
            || self.target.image != self.request.image
            || self.target.resources != self.request.resources
            || self.manifest.id != self.snapshot_id
            || self.manifest.format_version != 1
            || self.manifest.kind != SnapshotKind::Rootfs
            || self.manifest.source_sandbox_id != self.source.sandbox_id
            || self.manifest.driver != self.source.profile
            || self.manifest.image_digest != self.target.image
            || self.manifest.objects.len() != 1
            || !self.manifest.objects.get("disk").is_some_and(|value| {
                value.strip_prefix("sha256:").is_some_and(|sha| {
                    sha.len() == 64
                        && sha
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                })
            })
            || self.reference.as_object().is_none_or(|r| r.is_empty())
        {
            return Err(conflict(
                "rootfs restoration differs from its immutable source or target",
            ));
        }
        Ok(())
    }
    /// Bind the private reference and the complete original target intent.
    /// Unlike a memory continuation, resources need not equal source resources.
    pub fn fingerprint(&self) -> Result<String, ApiError> {
        self.validate_identity()?;
        let mut digest = Sha256::new();
        digest.update(b"goldenhoop.runtime-rootfs-restoration.v1\0");
        digest.update(
            serde_json::to_vec(self)
                .map_err(|_| conflict("rootfs restoration cannot be encoded"))?,
        );
        Ok(format!("{:x}", digest.finalize()))
    }
}
/// A trusted backend's identity-bound independent-copy acknowledgement. Public
/// clients cannot submit this as authority. Target VM cleanup remains separate.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RootfsMaterialization {
    pub snapshot_id: Uuid,
    pub restoration: Uuid,
    pub source: RuntimeHandle,
    pub target: RuntimeHandle,
    pub request_sha256: String,
    pub receipt: serde_json::Value,
}
impl RootfsMaterialization {
    pub fn validate_for(&self, request: &RootfsRestoreRequest) -> Result<(), ApiError> {
        request.validate_identity()?;
        if self.snapshot_id != request.snapshot_id
            || self.restoration != request.restoration
            || self.source != request.source
            || self.target.sandbox_id != request.target.id
            || self.target.profile != request.target.profile
            || self.target.backend_ref.is_empty()
            || self.request_sha256 != request.fingerprint()?
            || !self.receipt.is_object()
            || self.receipt.as_object().is_none_or(|v| v.is_empty())
        {
            return Err(conflict(
                "rootfs copy acknowledgement differs from the original operation",
            ));
        }
        Ok(())
    }
}
#[derive(Debug, Clone)]
pub struct RootfsRestoreObservation {
    pub handle: RuntimeHandle,
    pub materialization: RootfsMaterialization,
}
impl RootfsRestoreObservation {
    pub fn validate_for(&self, request: &RootfsRestoreRequest) -> Result<(), ApiError> {
        self.materialization.validate_for(request)?;
        if self.handle != self.materialization.target {
            return Err(conflict("rootfs copy and running target handles differ"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goldenhoop_protocol::{CleanupState, DesiredState, SandboxState};
    fn request() -> RootfsRestoreRequest {
        let now = Utc::now();
        let mut create = CreateSandbox::new("native-test", "sha256:rootfs-base");
        create.resources.pids = 32;
        create.ttl_seconds = 60;
        let source = RuntimeHandle {
            sandbox_id: Uuid::new_v4(),
            profile: create.profile.clone(),
            backend_ref: "original-source-generation".into(),
        };
        let target = Sandbox {
            gpu_count: create.gpu_count,
            id: Uuid::new_v4(),
            profile: create.profile.clone(),
            image: create.image.clone(),
            state: SandboxState::Pending,
            desired_state: DesiredState::Running,
            cleanup: CleanupState::Pending,
            created_at: now,
            expires_at: now + chrono::Duration::seconds(60),
            observed_at: None,
            resources: create.resources.clone(),
            metadata: Default::default(),
            reason: None,
        };
        let id = Uuid::new_v4();
        let manifest = SnapshotManifest {
            format_version: 1,
            id,
            source_sandbox_id: source.sandbox_id,
            kind: SnapshotKind::Rootfs,
            driver: source.profile.clone(),
            architecture: "x86_64".into(),
            image_digest: target.image.clone(),
            objects: std::collections::BTreeMap::from([(
                "disk".into(),
                format!("sha256:{}", "d".repeat(64)),
            )]),
            runtime_version: "fixture-only".into(),
            created_at: now,
        };
        RootfsRestoreRequest {
            snapshot_id: id,
            restoration: Uuid::new_v4(),
            source,
            target,
            request: create,
            manifest,
            reference: serde_json::json!({"capture":id,"manifest_sha256":"a".repeat(64)}),
        }
    }
    #[test]
    fn rootfs_restore_identity_rejects_memory_artifacts_and_foreign_target_binding() {
        let request = request();
        request.validate_identity().unwrap();
        let mut wrong = request.clone();
        wrong.manifest.kind = SnapshotKind::MemoryAndDisk;
        assert_eq!(
            wrong.validate_identity().unwrap_err().code,
            ErrorCode::Conflict
        );
        let mut wrong = request.clone();
        wrong.target.id = wrong.source.sandbox_id;
        assert!(wrong.validate_identity().is_err());
        let mut wrong = request.clone();
        wrong
            .manifest
            .objects
            .insert("memory".into(), format!("sha256:{}", "a".repeat(64)));
        assert!(wrong.validate_identity().is_err());
        let mut changed = request.clone();
        changed.request.resources.pids = 64;
        changed.target.resources.pids = 64;
        changed.validate_identity().unwrap();
        assert_ne!(
            changed.fingerprint().unwrap(),
            request.fingerprint().unwrap()
        );
    }
    #[test]
    fn copy_acknowledgement_cannot_rebind_to_another_reference_operation_or_runtime() {
        let request = request();
        let handle = RuntimeHandle {
            sandbox_id: request.target.id,
            profile: request.target.profile.clone(),
            backend_ref: "original-target-generation".into(),
        };
        let observed = RootfsRestoreObservation {
            handle: handle.clone(),
            materialization: RootfsMaterialization {
                snapshot_id: request.snapshot_id,
                restoration: request.restoration,
                source: request.source.clone(),
                target: handle,
                request_sha256: request.fingerprint().unwrap(),
                receipt: serde_json::json!({"scope":"synthetic binding test only; no copy evidence"}),
            },
        };
        observed.validate_for(&request).unwrap();
        let mut changed = request.clone();
        changed.reference["manifest_sha256"] = serde_json::json!("b".repeat(64));
        assert!(observed.validate_for(&changed).is_err());
        let mut changed = request.clone();
        changed.restoration = Uuid::new_v4();
        assert!(observed.validate_for(&changed).is_err());
        let mut changed = observed;
        changed.handle.backend_ref = "another-target-generation".into();
        assert!(changed.validate_for(&request).is_err());
    }
}
