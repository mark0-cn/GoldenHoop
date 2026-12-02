//! Optional operations are returned as complete groups. A configured operation
//! is not evidence of a healthy runtime or permission to admit a new workload.
use super::*;
use volumes::{
    ManagedVolumeAction, ManagedVolumeAttachment, ManagedVolumeAttachmentObservation,
    ManagedVolumeLimits, ManagedVolumeObservation, ManagedVolumeRequest,
};

/// Operations implemented and configured by this driver instance. A missing
/// group has no fallback. Cleanup must retain its original reservation until
/// that provider returns and positively confirms closure.
#[derive(Default)]
pub struct RuntimeOperations<'a> {
    pub managed_volumes: Option<&'a dyn ManagedVolumeOps>,
    pub rootfs_pins: Option<&'a dyn RootfsPinOps>,
    pub rootfs_capture: Option<&'a dyn RootfsCaptureOps>,
    pub rootfs_restore: Option<&'a dyn RootfsRestoreOps>,
    pub memory_capture: Option<&'a dyn MemoryCaptureOps>,
    pub memory_restore: Option<&'a dyn MemoryRestoreOps>,
}

fn unsupported(operation: &str) -> ApiError {
    ApiError::new(
        ErrorCode::UnsupportedCapability,
        format!("{operation} is not configured for this runtime"),
    )
}

impl<'a> RuntimeOperations<'a> {
    pub fn managed_volumes(&self) -> Result<&'a dyn ManagedVolumeOps, ApiError> {
        self.managed_volumes
            .ok_or_else(volumes::managed_volumes_unsupported)
    }
    pub fn rootfs_pins(&self) -> Result<&'a dyn RootfsPinOps, ApiError> {
        self.rootfs_pins.ok_or_else(|| unsupported("rootfs pins"))
    }
    pub fn rootfs_capture(&self) -> Result<&'a dyn RootfsCaptureOps, ApiError> {
        self.rootfs_capture
            .ok_or_else(|| unsupported("rootfs capture"))
    }
    pub fn rootfs_restore(&self) -> Result<&'a dyn RootfsRestoreOps, ApiError> {
        self.rootfs_restore
            .ok_or_else(|| unsupported("rootfs restore"))
    }
    pub fn memory_capture(&self) -> Result<&'a dyn MemoryCaptureOps, ApiError> {
        self.memory_capture
            .ok_or_else(|| unsupported("memory capture"))
    }
    pub fn memory_restore(&self) -> Result<&'a dyn MemoryRestoreOps, ApiError> {
        self.memory_restore
            .ok_or_else(|| unsupported("memory restore"))
    }
}

/// Manage backing volumes and verify attachment or closure against the original bindings.
/// The provider reports its limits; the control plane owns quota reservations.
#[async_trait]
pub trait ManagedVolumeOps: Send + Sync {
    async fn managed_volume_limits(&self) -> Result<ManagedVolumeLimits, ApiError>;
    async fn managed_volume(
        &self,
        request: &ManagedVolumeRequest,
        action: ManagedVolumeAction,
    ) -> Result<ManagedVolumeObservation, ApiError>;
    async fn observe_volume_mounts(
        &self,
        handle: &RuntimeHandle,
        attachments: &[ManagedVolumeAttachment],
    ) -> Result<Vec<ManagedVolumeAttachmentObservation>, ApiError>;
    async fn collect_volume_mount(
        &self,
        attachment: &ManagedVolumeAttachment,
    ) -> Result<ManagedVolumeAttachmentObservation, ApiError>;
}

/// Hold template content across source collection without launching another guest.
#[async_trait]
pub trait RootfsPinOps: Send + Sync {
    /// Check defaults before recording durable dispatch, without taking a hold.
    fn validate_rootfs_pin(&self, request: &RootfsPinRequest) -> Result<(), ApiError>;
    /// Hold the original content and verify its bytes. A lost reply does not release the hold.
    async fn pin_rootfs(
        &self,
        request: &RootfsPinRequest,
    ) -> Result<RootfsPinObservation, ApiError>;
    /// Inspection does not grant a hold or verify the content again.
    async fn inspect_rootfs_pin(
        &self,
        request: &RootfsPinRequest,
    ) -> Result<RootfsPinObservation, ApiError>;
    /// Permanently close the exact identity, even before its first dispatch.
    async fn close_rootfs_pin(
        &self,
        request: &RootfsPinRequest,
    ) -> Result<RootfsPinObservation, ApiError>;
}

/// Capture a disk image from its bound source. After dispatch, polling an existing
/// capture must not create another job.
#[async_trait]
pub trait RootfsCaptureOps: Send + Sync {
    /// Pure preflight: never reserve quota or change the source.
    fn validate_rootfs_capture(&self, request: &RootfsCaptureRequest) -> Result<(), ApiError>;
    async fn capture_rootfs(
        &self,
        request: &RootfsCaptureRequest,
    ) -> Result<RootfsCaptureObservation, ApiError>;
    async fn inspect_rootfs_capture(
        &self,
        request: &RootfsCaptureRequest,
    ) -> Result<RootfsCaptureObservation, ApiError>;
    /// Confirm content and quota are gone, and late dispatch cannot reserve this ID.
    async fn collect_rootfs_capture(
        &self,
        request: &RootfsCaptureRequest,
    ) -> Result<RootfsCaptureObservation, ApiError>;
}

/// Materialize the original retained content as an independent target. Only a
/// confirmed collection releases the target's reservation.
#[async_trait]
pub trait RootfsRestoreOps: Send + Sync {
    fn validate_rootfs_restore(&self, request: &RootfsRestoreRequest) -> Result<(), ApiError>;
    async fn restore_rootfs(
        &self,
        request: &RootfsRestoreRequest,
    ) -> Result<RootfsRestoreObservation, ApiError>;
    async fn collect_rootfs_restore(&self, request: &RootfsRestoreRequest) -> Result<(), ApiError>;
}

/// Capture one bound generation's memory and disk, preserving its source fence
/// until the capture outcome is known.
#[async_trait]
pub trait MemoryCaptureOps: Send + Sync {
    /// Pure preflight before marking the request dispatched.
    fn validate_memory_capture(&self, request: &MemoryCaptureRequest) -> Result<(), ApiError>;
    async fn capture_memory(
        &self,
        request: &MemoryCaptureRequest,
    ) -> Result<MemoryCaptureObservation, ApiError>;
    /// Inspection grants no new capture authority, including after a lost reply.
    async fn inspect_memory_capture(
        &self,
        request: &MemoryCaptureRequest,
    ) -> Result<MemoryCaptureObservation, ApiError>;
    async fn collect_memory_capture(
        &self,
        request: &MemoryCaptureRequest,
    ) -> Result<MemoryCaptureObservation, ApiError>;
}

/// Resume captured machine state in the specified target generation.
#[async_trait]
pub trait MemoryRestoreOps: Send + Sync {
    /// Pure preflight: never reserve or start a VM.
    fn validate_memory_restore(&self, request: &MemoryRestoreRequest) -> Result<(), ApiError>;
    /// Only this immutable target may be retried. A spent target must not relaunch.
    async fn restore_memory(
        &self,
        request: &MemoryRestoreRequest,
    ) -> Result<RuntimeHandle, ApiError>;
    /// Require positive collection and durable refusal of late restores, even before reservation.
    async fn collect_memory_restore(&self, request: &MemoryRestoreRequest) -> Result<(), ApiError>;
}
