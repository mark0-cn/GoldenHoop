//! Shared work transport with an explicit boundary for Docker-only protection.
use super::*;
mod protected_network;
use async_trait::async_trait;
use goldenhoop_runtime::volume_snapshots::{
    VolumeCaptureAction, VolumeCaptureBinding, VolumeCaptureObservation, VolumeCaptureRequest,
    VolumeRestoreAction, VolumeRestoreBinding, VolumeRestoreObservation, VolumeRestoreSource,
    VolumeSnapshotReference,
};
use goldenhoop_runtime::volumes::ManagedVolumeAttachment;
pub(super) use protected_network::ProtectedNetwork;
use std::path::PathBuf;

#[cfg(target_os = "linux")]
fn image_admission_error(error: ApiError) -> ApiError {
    if error.code == ErrorCode::Conflict {
        // No native create request has been sent at this point. An unready,
        // collected or changed image refuses this create; it must not turn
        // into an Unknown reservation that later starts a different workload.
        ApiError::new(
            ErrorCode::InvalidRequest,
            "prepared image is not currently admissible",
        )
    } else {
        error
    }
}

pub struct RuntimeSetup {
    pub agent_image: Option<String>,
    pub kernel_probe_image: Option<String>,
    pub allow_runc_development: bool,
    pub firecracker_config: Option<PathBuf>,
    pub kubernetes_config: Option<PathBuf>,
}

#[async_trait]
pub(super) trait DesktopBackend: Send + Sync {
    async fn connect_proxy(
        &self,
        _handle: &RuntimeHandle,
    ) -> Result<Box<dyn crate::desktop_relay::DesktopIo>, ApiError> {
        Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "desktop proxy unavailable",
        ))
    }

    async fn connect_desktop(
        &self,
        handle: &RuntimeHandle,
    ) -> Result<Box<dyn crate::desktop_relay::DesktopIo>, ApiError>;
}

#[cfg(target_os = "linux")]
#[async_trait]
impl DesktopBackend for goldenhoop_firecracker::lifecycle::FirecrackerDriver {
    async fn connect_proxy(
        &self,
        handle: &RuntimeHandle,
    ) -> Result<Box<dyn crate::desktop_relay::DesktopIo>, ApiError> {
        Ok(Box::new(self.open_desktop_proxy(handle).await?))
    }

    async fn connect_desktop(
        &self,
        handle: &RuntimeHandle,
    ) -> Result<Box<dyn crate::desktop_relay::DesktopIo>, ApiError> {
        Ok(Box::new(self.open_desktop(handle).await?))
    }
}

#[async_trait]
pub(super) trait WorkerDriver: SandboxRuntime {
    fn copy_provider(&self) -> Option<&crate::qemu::Registry> {
        None
    }
    /// Return true only with positive evidence that the guest voluntarily
    /// powered off. This never substitutes for an execution result.
    async fn guest_powered_off(&self, _: &RuntimeHandle) -> Result<bool, ApiError> {
        Ok(false)
    }

    async fn resize_workspace(
        &self,
        _handle: &RuntimeHandle,
        _request: WorkspaceResize,
    ) -> Result<WorkspaceCapacity, ApiError> {
        Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "this runtime has no live workspace sizing",
        ))
    }
    fn desktop_backend(&self) -> Option<&dyn DesktopBackend> {
        None
    }
    fn validate_warm_template(&self, _request: &CreateSandbox) -> Result<(), ApiError> {
        Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "this runtime does not support warm sandbox pools",
        ))
    }

    /// A durable reservation may be acknowledged before the guest is ready.
    fn create_requires_observation(&self) -> bool {
        false
    }

    async fn recover_runtime(&self, sandbox_id: Uuid) -> Result<Option<RuntimeHandle>, ApiError> {
        Ok(self
            .discover()
            .await?
            .into_iter()
            .find(|handle| handle.sandbox_id == sandbox_id))
    }

    async fn fence_unopened_runtime(&self, _sandbox_id: Uuid) -> Result<(), ApiError> {
        Ok(())
    }

    async fn create_workload(
        &self,
        _store: &Store,
        _blobs: &goldenhoop_artifacts::BlobStore,
        sandbox: &Sandbox,
        request: &CreateSandbox,
    ) -> Result<RuntimeHandle, ApiError> {
        if !request.volumes.is_empty() {
            return Err(goldenhoop_runtime::volumes::managed_volumes_unsupported());
        }
        self.create(sandbox, request).await
    }
    async fn create_workload_with_volumes(
        &self,
        _store: &Store,
        _blobs: &goldenhoop_artifacts::BlobStore,
        _sandbox: &Sandbox,
        _request: &CreateSandbox,
        _attachments: Vec<ManagedVolumeAttachment>,
    ) -> Result<RuntimeHandle, ApiError> {
        Err(goldenhoop_runtime::volumes::managed_volumes_unsupported())
    }
    async fn observe_initial_boot_closure(
        &self,
        _sandbox: &Sandbox,
        _request: &CreateSandbox,
        _attachments: Vec<ManagedVolumeAttachment>,
    ) -> Result<Option<InitialBootClosure>, ApiError> {
        Ok(None)
    }
    async fn bind_volume_capture(
        &self,
        _request: &VolumeCaptureRequest,
    ) -> Result<VolumeCaptureBinding, ApiError> {
        Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "this backend has no verified volume snapshot store",
        ))
    }
    async fn advance_volume_capture(
        &self,
        _binding: &VolumeCaptureBinding,
        _action: VolumeCaptureAction,
    ) -> Result<VolumeCaptureObservation, ApiError> {
        Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "this backend has no verified volume snapshot store",
        ))
    }
    async fn bind_volume_restore(
        &self,
        _capture: &VolumeCaptureBinding,
        _reference: &VolumeSnapshotReference,
    ) -> Result<VolumeRestoreSource, ApiError> {
        Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "this backend has no verified volume restore store",
        ))
    }
    async fn advance_volume_restore(
        &self,
        _binding: &VolumeRestoreBinding,
        _action: VolumeRestoreAction,
    ) -> Result<VolumeRestoreObservation, ApiError> {
        Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "this backend has no verified volume restore store",
        ))
    }
    async fn profile_snapshot(&self) -> RuntimeProfile;
    async fn reap_expired(&self) -> Result<Vec<Uuid>, ApiError>;
    fn protected_network(&self) -> Result<&dyn ProtectedNetwork, ApiError> {
        Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "this backend has no verified protected network path",
        ))
    }
}

#[async_trait]
impl WorkerDriver for DockerDriver {
    fn validate_warm_template(&self, request: &CreateSandbox) -> Result<(), ApiError> {
        if request.resources.pids < 16 || request.resources.memory_bytes < 64 * 1024 * 1024 {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "a Docker standby requires at least 64 MiB and 16 PIDs",
            ));
        }
        Ok(())
    }

    async fn profile_snapshot(&self) -> RuntimeProfile {
        DockerDriver::profile_snapshot(self).await
    }
    async fn reap_expired(&self) -> Result<Vec<Uuid>, ApiError> {
        DockerDriver::reap_expired(self).await
    }
    fn protected_network(&self) -> Result<&dyn ProtectedNetwork, ApiError> {
        Ok(self)
    }
}

#[cfg(all(target_os = "linux", feature = "kubernetes"))]
#[async_trait]
impl WorkerDriver for goldenhoop_kubernetes::KubernetesDriver {
    async fn resize_workspace(
        &self,
        handle: &RuntimeHandle,
        request: WorkspaceResize,
    ) -> Result<WorkspaceCapacity, ApiError> {
        self.workspace_capacity(handle, request.workspace_mib).await
    }
    fn validate_warm_template(&self, request: &CreateSandbox) -> Result<(), ApiError> {
        self.validate_launch_request(request)
    }

    fn create_requires_observation(&self) -> bool {
        true
    }

    async fn recover_runtime(&self, sandbox_id: Uuid) -> Result<Option<RuntimeHandle>, ApiError> {
        self.recover(sandbox_id).await
    }

    async fn fence_unopened_runtime(&self, sandbox_id: Uuid) -> Result<(), ApiError> {
        self.collect_unopened(sandbox_id).await
    }

    async fn create_workload_with_volumes(
        &self,
        _store: &Store,
        _blobs: &goldenhoop_artifacts::BlobStore,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        attachments: Vec<ManagedVolumeAttachment>,
    ) -> Result<RuntimeHandle, ApiError> {
        Box::pin(self.create_with_volumes(sandbox, request, &attachments)).await
    }

    async fn profile_snapshot(&self) -> RuntimeProfile {
        self.snapshot()
    }

    async fn reap_expired(&self) -> Result<Vec<Uuid>, ApiError> {
        self.reap_expired().await
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", feature = "kubernetes"))]
#[async_trait]
impl WorkerDriver for goldenhoop_kubernetes::KubernetesFirecrackerDriver {
    fn create_requires_observation(&self) -> bool {
        true
    }

    async fn recover_runtime(&self, sandbox_id: Uuid) -> Result<Option<RuntimeHandle>, ApiError> {
        self.recover(sandbox_id).await
    }

    async fn fence_unopened_runtime(&self, sandbox_id: Uuid) -> Result<(), ApiError> {
        self.collect_unopened(sandbox_id).await
    }

    async fn profile_snapshot(&self) -> RuntimeProfile {
        self.snapshot()
    }

    async fn reap_expired(&self) -> Result<Vec<Uuid>, ApiError> {
        self.reap_expired().await
    }
}

#[cfg(target_os = "linux")]
#[async_trait]
impl WorkerDriver for goldenhoop_firecracker::lifecycle::FirecrackerDriver {
    fn validate_warm_template(&self, request: &CreateSandbox) -> Result<(), ApiError> {
        self.validate_desktop_standby(request)
    }

    fn desktop_backend(&self) -> Option<&dyn DesktopBackend> {
        Some(self)
    }
    async fn observe_initial_boot_closure(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        attachments: Vec<ManagedVolumeAttachment>,
    ) -> Result<Option<InitialBootClosure>, ApiError> {
        self.observe_initial_boot_closure(sandbox, request, attachments)
            .await
    }
    async fn bind_volume_restore(
        &self,
        capture: &VolumeCaptureBinding,
        reference: &VolumeSnapshotReference,
    ) -> Result<VolumeRestoreSource, ApiError> {
        self.bind_volume_restore(capture, reference).await
    }
    async fn advance_volume_restore(
        &self,
        binding: &VolumeRestoreBinding,
        action: VolumeRestoreAction,
    ) -> Result<VolumeRestoreObservation, ApiError> {
        self.advance_volume_restore(binding, action).await
    }
    async fn bind_volume_capture(
        &self,
        request: &VolumeCaptureRequest,
    ) -> Result<VolumeCaptureBinding, ApiError> {
        self.bind_volume_capture(request).await
    }
    async fn advance_volume_capture(
        &self,
        binding: &VolumeCaptureBinding,
        action: VolumeCaptureAction,
    ) -> Result<VolumeCaptureObservation, ApiError> {
        self.advance_volume_capture(binding, action).await
    }
    async fn create_workload(
        &self,
        store: &Store,
        blobs: &goldenhoop_artifacts::BlobStore,
        sandbox: &Sandbox,
        request: &CreateSandbox,
    ) -> Result<RuntimeHandle, ApiError> {
        if !request.volumes.is_empty() {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "original volume boot bindings are required",
            ));
        }
        self.create_workload_with_volumes(store, blobs, sandbox, request, Vec::new())
            .await
    }
    async fn create_workload_with_volumes(
        &self,
        store: &Store,
        blobs: &goldenhoop_artifacts::BlobStore,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        attachments: Vec<ManagedVolumeAttachment>,
    ) -> Result<RuntimeHandle, ApiError> {
        // Existing generations carry their selected manifest and independent
        // writable disk. Recovery must not require the original image job to
        // remain Ready or its source blobs to remain stored.
        if !request.image.starts_with("prepared:")
            || self
                .discover()
                .await?
                .iter()
                .any(|handle| handle.sandbox_id == sandbox.id)
        {
            return if attachments.is_empty() {
                self.create(sandbox, request).await
            } else {
                self.create_with_volumes(sandbox, request, attachments)
                    .await
            };
        }
        let reference = request
            .image
            .parse::<goldenhoop_images::PreparedImageReference>()?;
        let policy = self.prepared_image_policy().ok_or_else(|| {
            ApiError::new(
                ErrorCode::UnsupportedCapability,
                "native prepared images are not configured",
            )
        })?;
        policy.staging_directory().map_err(|_| {
            ApiError::new(
                ErrorCode::BackendUnavailable,
                "native prepared image staging is not actually bounded",
            )
        })?;
        let preparer = goldenhoop_images::prepare::ImagePreparer::connect(
            store.clone(),
            blobs.clone(),
            policy.allow_runc_development,
        )
        .await?;
        let info = preparer
            .inspect_ready(reference.id, &policy.inventory)
            .await
            .map_err(image_admission_error)?;
        if info.reference != reference {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "prepared image generation or manifest differs",
            ));
        }
        policy.validate_info(&info).map_err(|_| {
            ApiError::new(
                ErrorCode::InvalidRequest,
                "prepared image violates the configured guest policy or disk bounds",
            )
        })?;
        let copy = preparer
            .materialize_ready(&reference, &policy.inventory, &policy.staging_root)
            .await
            .map_err(image_admission_error)?;
        if copy.installation_id() != store.installation_id() {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "prepared image installation differs",
            ));
        }
        let (info, file) = copy.into_parts();
        self.create_prepared_with_volumes(sandbox, request, info, file, attachments)
            .await
    }
    async fn profile_snapshot(&self) -> RuntimeProfile {
        goldenhoop_firecracker::lifecycle::FirecrackerDriver::profile_snapshot(self).await
    }
    async fn reap_expired(&self) -> Result<Vec<Uuid>, ApiError> {
        goldenhoop_firecracker::lifecycle::FirecrackerDriver::reap_expired(self).await
    }
}

#[async_trait]
impl DesktopBackend for crate::qemu::Driver {
    async fn connect_desktop(
        &self,
        handle: &RuntimeHandle,
    ) -> Result<Box<dyn crate::desktop_relay::DesktopIo>, ApiError> {
        Ok(Box::new(self.vnc(handle).await?))
    }
}
#[async_trait]
impl WorkerDriver for crate::qemu::Driver {
    fn copy_provider(&self) -> Option<&crate::qemu::Registry> {
        self.copies()
    }
    async fn guest_powered_off(&self, h: &RuntimeHandle) -> Result<bool, ApiError> {
        self.confirmed_shutdown(h).await
    }
    fn desktop_backend(&self) -> Option<&dyn DesktopBackend> {
        Some(self)
    }
    fn validate_warm_template(&self, r: &CreateSandbox) -> Result<(), ApiError> {
        self.warm(r)
    }
    fn create_requires_observation(&self) -> bool {
        true
    }
    async fn recover_runtime(&self, id: Uuid) -> Result<Option<RuntimeHandle>, ApiError> {
        self.recover(id)
    }
    async fn fence_unopened_runtime(&self, id: Uuid) -> Result<(), ApiError> {
        if let Some(handle) = self.recover(id)? {
            self.remove(&handle).await?;
        }
        Ok(())
    }
    async fn profile_snapshot(&self) -> RuntimeProfile {
        self.probe().await
    }
    async fn reap_expired(&self) -> Result<Vec<Uuid>, ApiError> {
        Ok(vec![])
    }
}
