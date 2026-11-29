//! Private future-use content references. Inspection is not fresh verification,
//! and a missing/failed reply is never a confirmed permanent closure.
use crate::RuntimeHandle;
use goldenhoop_protocol::{
    ApiError, CreateSandbox, ErrorCode, SnapshotKind, SnapshotManifest, TaskOwnershipInfo,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RootfsPinRequest {
    pub snapshot_id: Uuid,
    pub template: Uuid,
    pub version: Uuid,
    pub publication: Uuid,
    /// The catalog must compute this from its frozen normalized version spec.
    /// This private boundary binds the digest; it cannot normalize a public spec.
    pub version_sha256: String,
    pub source: RuntimeHandle,
    pub manifest: SnapshotManifest,
    pub reference: serde_json::Value,
    /// Public template publication binds native machine defaults as well as
    /// content. Absent only in the legacy private content-only pin format.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defaults: Option<Box<CreateSandbox>>,
}

fn conflict(message: &str) -> ApiError {
    ApiError::new(ErrorCode::Conflict, message)
}
fn sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
impl RootfsPinRequest {
    /// Pure identity validation, with no native dispatch or content reservation.
    pub fn validate_identity(&self) -> Result<(), ApiError> {
        if [
            self.snapshot_id,
            self.template,
            self.version,
            self.publication,
            self.source.sandbox_id,
        ]
        .iter()
        .any(Uuid::is_nil)
            || !sha256(&self.version_sha256)
            || self.source.profile.is_empty()
            || self.source.backend_ref.is_empty()
            || self.manifest.id != self.snapshot_id
            || self.manifest.format_version != 1
            || self.manifest.kind != SnapshotKind::Rootfs
            || self.manifest.source_sandbox_id != self.source.sandbox_id
            || self.manifest.driver != self.source.profile
            || self.manifest.architecture.is_empty()
            || self.manifest.image_digest.is_empty()
            || self.manifest.runtime_version.is_empty()
            || self.manifest.objects.len() != 1
            || !self
                .manifest
                .objects
                .get("disk")
                .and_then(|value| value.strip_prefix("sha256:"))
                .is_some_and(sha256)
            || self.reference.as_object().is_none_or(|r| r.is_empty())
            || self.defaults.as_ref().is_some_and(|defaults| {
                defaults.profile != self.source.profile
                    || defaults.image != self.manifest.image_digest
            })
        {
            return Err(conflict(
                "rootfs pin differs from its immutable version or source",
            ));
        }
        Ok(())
    }
    /// Includes the entire public manifest, private reference, source generation
    /// and publication identity. An operation cannot be retried with new intent.
    pub fn fingerprint(&self) -> Result<String, ApiError> {
        self.validate_identity()?;
        let mut digest = Sha256::new();
        digest.update(b"goldenhoop.runtime-rootfs-pin.v1\0");
        digest.update(
            serde_json::to_vec(self).map_err(|_| conflict("rootfs pin cannot be encoded"))?,
        );
        Ok(format!("{:x}", digest.finalize()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RootfsPinPhase {
    Held,
    Closed,
}

/// A trusted runtime's identity-bound observation. Deliberately not deserializable:
/// a saved successful verification must not become a fresh observation on restart.
#[derive(Debug, Clone)]
pub struct RootfsStartupEvidence {
    /// Includes the original generation, exact public content and private reference.
    pub request_sha256: String,
    /// Full protected kernel/init/agent/config boot contract, including prepared config.
    pub boot_sha256: String,
    pub task_ownership: TaskOwnershipInfo,
}
impl RootfsStartupEvidence {
    pub fn validate_for(&self, request: &RootfsPinRequest) -> Result<(), ApiError> {
        if self.request_sha256 != request.fingerprint()? || !sha256(&self.boot_sha256) {
            return Err(conflict(
                "startup task evidence differs from original captured content",
            ));
        }
        self.task_ownership.require_independent()
    }
}

/// Fresh native verification and captured startup evidence are separate claims.
#[derive(Debug, Clone)]
pub struct RootfsPinObservation {
    pub request_sha256: String,
    pub manifest: SnapshotManifest,
    pub phase: RootfsPinPhase,
    pub content_verified: bool,
    pub startup: Option<RootfsStartupEvidence>,
    pub receipt: serde_json::Value,
}
impl RootfsPinObservation {
    pub fn validate_for(&self, request: &RootfsPinRequest) -> Result<(), ApiError> {
        if let Some(startup) = &self.startup {
            startup.validate_for(request)?;
            if self.phase == RootfsPinPhase::Closed {
                return Err(conflict("closed content cannot grant startup authority"));
            }
        }
        if self.request_sha256 != request.fingerprint()?
            || serde_json::to_value(&self.manifest)
                .map_err(|_| conflict("rootfs pin observation cannot be encoded"))?
                != serde_json::to_value(&request.manifest)
                    .map_err(|_| conflict("rootfs pin manifest cannot be encoded"))?
            || self.phase == RootfsPinPhase::Closed && self.content_verified
            || self.receipt.as_object().is_none_or(|r| r.is_empty())
        {
            return Err(conflict(
                "rootfs pin observation differs from the original publication",
            ));
        }
        Ok(())
    }
    pub fn require_startup(&self, request: &RootfsPinRequest) -> Result<(), ApiError> {
        self.require_verified_held(request)?;
        self.startup
            .as_ref()
            .ok_or_else(|| {
                ApiError::new(
                    ErrorCode::UnsupportedCapability,
                    "original captured content has no observed independent startup task contract",
                )
            })?
            .validate_for(request)
    }
    /// Catalog Ready publication requires this fresh verified Held observation.
    /// Ordinary inspection or a late dispatch finding Closed cannot publish it.
    pub fn require_verified_held(&self, request: &RootfsPinRequest) -> Result<(), ApiError> {
        self.validate_for(request)?;
        if self.phase != RootfsPinPhase::Held || !self.content_verified {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "rootfs pin has no fresh verified hold",
            ));
        }
        Ok(())
    }
    /// Releasing a catalog source reservation requires positive permanent closure.
    /// A transport error or missing pin cannot satisfy this acknowledgement.
    pub fn require_closed(&self, request: &RootfsPinRequest) -> Result<(), ApiError> {
        self.validate_for(request)?;
        if self.phase != RootfsPinPhase::Closed {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "rootfs pin closure is unconfirmed",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
