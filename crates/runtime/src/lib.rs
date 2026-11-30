//! Provisioning boundary. Command/file behavior is shared through the sandbox agent.
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use goldenhoop_protocol::*;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

mod rootfs_pins;
mod rootfs_snapshots;
mod snapshots;
pub use rootfs_pins::{
    RootfsPinObservation, RootfsPinPhase, RootfsPinRequest, RootfsStartupEvidence,
};
pub use rootfs_snapshots::{
    RootfsCaptureObservation, RootfsCaptureRequest, RootfsCaptureState, RootfsMaterialization,
    RootfsRestoreObservation, RootfsRestoreRequest,
};
pub use snapshots::{
    MemoryCaptureObservation, MemoryCaptureRequest, MemoryCaptureState, MemoryRestoreRequest,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeHandle {
    pub sandbox_id: Uuid,
    pub profile: String,
    pub backend_ref: String,
}

/// Private runtime evidence for a collected generation whose create is unsettled.
/// A missing lookup or an unclassified create error cannot produce this proof.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InitialBootClosure {
    pub handle: RuntimeHandle,
    pub ever_ready: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservedState {
    Starting,
    Running,
    Paused,
    Exited,
    Missing,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeObservation {
    pub state: ObservedState,
    pub exit_code: Option<i64>,
    pub oom_killed: Option<bool>,
    pub observed_at: DateTime<Utc>,
}

#[async_trait]
pub trait RuntimeDriver: Send + Sync {
    async fn managed_volume_limits(&self) -> Result<volumes::ManagedVolumeLimits, ApiError> {
        Err(volumes::managed_volumes_unsupported())
    }

    async fn managed_volume(
        &self,
        _request: &volumes::ManagedVolumeRequest,
        _action: volumes::ManagedVolumeAction,
    ) -> Result<volumes::ManagedVolumeObservation, ApiError> {
        Err(volumes::managed_volumes_unsupported())
    }

    async fn observe_volume_mounts(
        &self,
        _handle: &RuntimeHandle,
        _attachments: &[volumes::ManagedVolumeAttachment],
    ) -> Result<Vec<volumes::ManagedVolumeAttachmentObservation>, ApiError> {
        Err(volumes::managed_volumes_unsupported())
    }

    async fn collect_volume_mount(
        &self,
        _attachment: &volumes::ManagedVolumeAttachment,
    ) -> Result<volumes::ManagedVolumeAttachmentObservation, ApiError> {
        Err(volumes::managed_volumes_unsupported())
    }

    /// Private configured support, never a public template capability.
    fn supports_rootfs_pins(&self) -> bool {
        false
    }
    /// Pure preflight before the catalog records durable native dispatch.
    fn validate_rootfs_pin(&self, request: &RootfsPinRequest) -> Result<(), ApiError> {
        request.validate_identity()?;
        if !self.supports_rootfs_pins() {
            return Err(ApiError::new(
                ErrorCode::UnsupportedCapability,
                "rootfs content pins are not implemented by this driver",
            ));
        }
        Ok(())
    }
    /// Hold the original content before yielding, then verify actual bytes.
    /// An unknown result retains source usage until exact reconciliation/closure.
    async fn pin_rootfs(
        &self,
        _request: &RootfsPinRequest,
    ) -> Result<RootfsPinObservation, ApiError> {
        Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "rootfs content pins are not implemented by this driver",
        ))
    }
    /// Grants neither a new hold nor fresh content verification.
    async fn inspect_rootfs_pin(
        &self,
        _request: &RootfsPinRequest,
    ) -> Result<RootfsPinObservation, ApiError> {
        Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "rootfs content pin inspection is not implemented by this driver",
        ))
    }
    /// Permanently close the exact identity, even before its first dispatch.
    async fn close_rootfs_pin(
        &self,
        _request: &RootfsPinRequest,
    ) -> Result<RootfsPinObservation, ApiError> {
        Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "rootfs content pin closure is not implemented by this driver",
        ))
    }
    fn supports_rootfs_capture(&self) -> bool {
        false
    }
    fn supports_rootfs_restore(&self) -> bool {
        false
    }
    fn validate_rootfs_capture(&self, request: &RootfsCaptureRequest) -> Result<(), ApiError> {
        request.validate_identity()?;
        if !self.supports_rootfs_capture() {
            return Err(ApiError::new(
                ErrorCode::UnsupportedCapability,
                "rootfs capture is not implemented by this driver",
            ));
        }
        Ok(())
    }
    fn validate_rootfs_restore(&self, request: &RootfsRestoreRequest) -> Result<(), ApiError> {
        request.validate_identity()?;
        if !self.supports_rootfs_restore() {
            return Err(ApiError::new(
                ErrorCode::UnsupportedCapability,
                "rootfs restoration is not implemented by this driver",
            ));
        }
        Ok(())
    }
    async fn capture_rootfs(
        &self,
        _request: &RootfsCaptureRequest,
    ) -> Result<RootfsCaptureObservation, ApiError> {
        Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "rootfs capture is not implemented by this driver",
        ))
    }
    async fn inspect_rootfs_capture(
        &self,
        _request: &RootfsCaptureRequest,
    ) -> Result<RootfsCaptureObservation, ApiError> {
        Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "rootfs capture inspection is not implemented by this driver",
        ))
    }
    /// Confirm original content/quota absence and durable refusal of any late
    /// dispatch, even if this ID never acknowledged a reservation.
    async fn collect_rootfs_capture(
        &self,
        _request: &RootfsCaptureRequest,
    ) -> Result<RootfsCaptureObservation, ApiError> {
        Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "rootfs capture collection is not implemented by this driver",
        ))
    }
    async fn restore_rootfs(
        &self,
        _request: &RootfsRestoreRequest,
    ) -> Result<RootfsRestoreObservation, ApiError> {
        Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "rootfs restoration is not implemented by this driver",
        ))
    }
    async fn collect_rootfs_restore(
        &self,
        _request: &RootfsRestoreRequest,
    ) -> Result<(), ApiError> {
        Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "rootfs restoration collection is not implemented by this driver",
        ))
    }
    fn supports_memory_restore(&self) -> bool {
        false
    }
    /// Pure validation; never reserves a VM or changes runtime state.
    fn validate_memory_restore(&self, request: &MemoryRestoreRequest) -> Result<(), ApiError> {
        request.validate_identity()?;
        if !self.supports_memory_restore() {
            return Err(ApiError::new(
                ErrorCode::UnsupportedCapability,
                "memory restoration is not implemented by this driver",
            ));
        }
        Ok(())
    }
    /// Idempotent only for this immutable target. An old target must not relaunch.
    async fn restore_memory(
        &self,
        _request: &MemoryRestoreRequest,
    ) -> Result<RuntimeHandle, ApiError> {
        Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "memory restoration is not implemented by this driver",
        ))
    }
    /// Return only after positive collection AND durable rejection of any late
    /// restore request for this target, including the pre-reservation window.
    async fn collect_memory_restore(
        &self,
        _request: &MemoryRestoreRequest,
    ) -> Result<(), ApiError> {
        Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "memory restoration collection is not implemented by this driver",
        ))
    }
    /// Compiled/configured private support only. This never advertises a public
    /// MemorySnapshot capability; profile probing and public acceptance do that.
    fn supports_memory_capture(&self) -> bool {
        false
    }
    /// Pure preflight before the durable dispatch marker; no backend effects.
    fn validate_memory_capture(&self, request: &MemoryCaptureRequest) -> Result<(), ApiError> {
        request.validate_identity()?;
        if !self.supports_memory_capture() {
            return Err(ApiError::new(
                ErrorCode::UnsupportedCapability,
                "memory capture is not implemented by this driver",
            ));
        }
        Ok(())
    }
    async fn capture_memory(
        &self,
        _request: &MemoryCaptureRequest,
    ) -> Result<MemoryCaptureObservation, ApiError> {
        Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "memory capture is not implemented by this driver",
        ))
    }
    /// Inspection grants no new capture authority, including after a lost reply.
    async fn inspect_memory_capture(
        &self,
        _request: &MemoryCaptureRequest,
    ) -> Result<MemoryCaptureObservation, ApiError> {
        Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "memory capture inspection is not implemented by this driver",
        ))
    }
    async fn collect_memory_capture(
        &self,
        _request: &MemoryCaptureRequest,
    ) -> Result<MemoryCaptureObservation, ApiError> {
        Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "memory capture collection is not implemented by this driver",
        ))
    }
    /// Inspect actual runtime and host; do not report configured intent as support.
    async fn probe(&self) -> RuntimeProfile;
    async fn create(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
    ) -> Result<RuntimeHandle, ApiError>;
    async fn inspect(&self, handle: &RuntimeHandle) -> Result<RuntimeObservation, ApiError>;
    /// Return only after the runtime confirms the owned resource is absent.
    async fn remove(&self, handle: &RuntimeHandle) -> Result<(), ApiError>;
    /// Recover only resources bearing this installation's ownership label.
    async fn discover(&self) -> Result<Vec<RuntimeHandle>, ApiError>;

    async fn diagnostics(&self, _handle: &RuntimeHandle) -> Result<RuntimeDiagnostics, ApiError> {
        Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "runtime diagnostics are not implemented by this driver",
        ))
    }

    async fn pause(&self, _handle: &RuntimeHandle) -> Result<(), ApiError> {
        Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "pause is not implemented by this driver",
        ))
    }
    async fn resume(&self, _handle: &RuntimeHandle) -> Result<(), ApiError> {
        Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "resume is not implemented by this driver",
        ))
    }
}

/// The worker's private transport, never a public workload-controlled endpoint.
#[async_trait]
pub trait AgentTransport: Send + Sync {
    async fn rpc(
        &self,
        handle: &RuntimeHandle,
        request: &AgentRequest,
    ) -> Result<AgentResponse, ApiError>;
    /// Preserve a definite agent rejection separately from transport uncertainty.
    async fn rpc_reply(
        &self,
        handle: &RuntimeHandle,
        request: &AgentRequest,
    ) -> Result<AgentReply, ApiError> {
        self.rpc(handle, request).await.map(AgentReply::Success)
    }
}

pub trait SandboxRuntime: RuntimeDriver + AgentTransport {}
impl<T: RuntimeDriver + AgentTransport> SandboxRuntime for T {}
pub mod volume_snapshots;
pub mod volumes;
