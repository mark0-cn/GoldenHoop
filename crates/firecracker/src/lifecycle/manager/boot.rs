//! Project boot, checkpoint and root filesystem requests into manager calls.
use super::*;

impl FirecrackerDriver {
    /// Root-only configured native-volume boot. Capability publication remains
    /// subject to the separate real backend gate.
    pub async fn create_with_volumes(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        attachments: Vec<goldenhoop_runtime::volumes::ManagedVolumeAttachment>,
    ) -> std::result::Result<RuntimeHandle, ApiError> {
        self.call(DriverCall::CreateWithVolumes {
            sandbox: sandbox.clone(),
            request: request.clone(),
            attachments,
        })
        .await
    }
    /// Observe physical collection of the original, exact ordinary boot intent.
    pub async fn observe_initial_boot_closure(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        attachments: Vec<goldenhoop_runtime::volumes::ManagedVolumeAttachment>,
    ) -> std::result::Result<Option<InitialBootClosure>, ApiError> {
        self.call(DriverCall::ObserveInitialBootClosure {
            sandbox: sandbox.clone(),
            request: request.clone(),
            attachments,
        })
        .await
    }
    pub async fn fixed_boot_handle(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
    ) -> std::result::Result<Option<RuntimeHandle>, ApiError> {
        self.call(DriverCall::FixedBootHandle {
            sandbox: sandbox.clone(),
            request: request.clone(),
        })
        .await
    }
    pub async fn collect_fixed_boot(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
    ) -> std::result::Result<crate::lifecycle::FixedBootClosure, ApiError> {
        self.call(DriverCall::CollectFixedBoot {
            sandbox: sandbox.clone(),
            request: request.clone(),
        })
        .await
    }
    pub async fn rootfs_reconcile(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        self.call(DriverCall::RootfsReconcile {
            handle: handle.clone(),
            capture,
        })
        .await
    }

    pub(super) async fn rootfs_original_observation(
        &self,
        request: &RootfsCaptureRequest,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        let value = match self.rootfs_read(&request.handle, request.id, false).await {
            Ok(value) => value,
            Err(error) if error.code == ErrorCode::NotFound => {
                return self.rootfs_reconcile(&request.handle, request.id).await;
            }
            Err(error) => return Err(error),
        };
        if value["source_released"] != true {
            self.rootfs_reconcile(&request.handle, request.id).await
        } else {
            Ok(value)
        }
    }
    pub async fn rootfs_validate(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        self.call(DriverCall::RootfsValidate {
            handle: handle.clone(),
            capture,
        })
        .await
    }
    pub async fn rootfs_capture(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        self.call(DriverCall::RootfsCapture {
            handle: handle.clone(),
            capture,
        })
        .await
    }
    pub async fn rootfs_read(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
        collect: bool,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        self.call(if collect {
            DriverCall::RootfsCollect {
                handle: handle.clone(),
                capture,
            }
        } else {
            DriverCall::RootfsInspect {
                handle: handle.clone(),
                capture,
            }
        })
        .await
    }

    pub async fn checkpoint_restore(
        &self,
        restore: &ManagedRestoreRequest,
    ) -> std::result::Result<RuntimeHandle, ApiError> {
        self.call(DriverCall::CheckpointRestore {
            restore: Box::new(restore.clone()),
        })
        .await
    }
    pub async fn rootfs_boot(
        &self,
        boot: &RootfsBootRequest,
    ) -> std::result::Result<RuntimeHandle, ApiError> {
        self.call(DriverCall::RootfsBoot {
            boot: Box::new(boot.clone()),
        })
        .await
    }
    pub async fn rootfs_content_pin(
        &self,
        pin: &crate::rootfs::storage::RootfsContentPin,
    ) -> std::result::Result<crate::rootfs::storage::RootfsContentPinStatus, ApiError> {
        self.call(DriverCall::RootfsPin {
            pin: Box::new(pin.clone()),
        })
        .await
    }
    pub async fn rootfs_content_pin_inspect(
        &self,
        pin: &crate::rootfs::storage::RootfsContentPin,
    ) -> std::result::Result<crate::rootfs::storage::RootfsContentPinStatus, ApiError> {
        self.call(DriverCall::RootfsPinInspect {
            pin: Box::new(pin.clone()),
        })
        .await
    }
    pub async fn rootfs_content_pin_close(
        &self,
        pin: &crate::rootfs::storage::RootfsContentPin,
    ) -> std::result::Result<crate::rootfs::storage::RootfsContentPinStatus, ApiError> {
        self.call(DriverCall::RootfsPinClose {
            pin: Box::new(pin.clone()),
        })
        .await
    }
    pub fn prepared_image_policy(&self) -> Option<&PreparedImagePolicy> {
        self.cfg.prepared_images.as_ref()
    }
    pub async fn rootfs_boot_observation(
        &self,
        boot: &RootfsBootRequest,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        self.call(DriverCall::RootfsBootObservation {
            boot: Box::new(boot.clone()),
        })
        .await
    }
    pub async fn rootfs_boot_collect(
        &self,
        boot: &RootfsBootRequest,
    ) -> std::result::Result<(), ApiError> {
        self.call(DriverCall::RootfsBootCollect {
            boot: Box::new(boot.clone()),
        })
        .await
    }
    pub async fn checkpoint_restore_collect(
        &self,
        restore: &ManagedRestoreRequest,
    ) -> std::result::Result<(), ApiError> {
        self.call(DriverCall::CheckpointRestoreCollect {
            restore: Box::new(restore.clone()),
        })
        .await
    }
    pub async fn create_prepared(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        image: goldenhoop_images::ReadyImageInfo,
        file: File,
    ) -> std::result::Result<RuntimeHandle, ApiError> {
        self.create_prepared_with_volumes(sandbox, request, image, file, Vec::new())
            .await
    }

    pub async fn create_prepared_with_volumes(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        image: goldenhoop_images::ReadyImageInfo,
        file: File,
        attachments: Vec<goldenhoop_runtime::volumes::ManagedVolumeAttachment>,
    ) -> std::result::Result<RuntimeHandle, ApiError> {
        let policy = self.cfg.prepared_images.as_ref().ok_or_else(|| {
            ApiError::new(
                ErrorCode::UnsupportedCapability,
                "native prepared images are not configured",
            )
        })?;
        policy.validate_info(&image).map_err(|_| {
            ApiError::new(ErrorCode::InvalidRequest, "prepared image policy differs")
        })?;
        if sandbox.image != request.image || request.image != image.reference.to_string() {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "prepared image request differs",
            ));
        }
        let value = self
            .exchange(
                Operation::CreatePrepared {
                    create: Box::new(PreparedCreate {
                        sandbox: sandbox.clone(),
                        request: request.clone(),
                        image,
                        attachments,
                    }),
                },
                Duration::from_secs(150),
                Some(&file),
            )
            .await?;
        serde_json::from_value(value).map_err(|_| unavailable())
    }

    pub async fn checkpoint_capture(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        self.call(DriverCall::CheckpointCapture {
            handle: handle.clone(),
            capture,
        })
        .await
    }
    pub async fn checkpoint_inspect(
        &self,
        capture: Uuid,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        self.call(DriverCall::CheckpointInspect { capture }).await
    }
    pub async fn checkpoint_collect(
        &self,
        capture: Uuid,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        self.call(DriverCall::CheckpointCollect { capture }).await
    }
    pub async fn checkpoint_inspect_bound(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        self.call(DriverCall::CheckpointInspectBound {
            handle: handle.clone(),
            capture,
        })
        .await
    }
    pub async fn checkpoint_capture_observed(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        self.call(DriverCall::CheckpointCaptureObserved {
            handle: handle.clone(),
            capture,
        })
        .await
    }
    pub async fn checkpoint_reconcile_bound(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        self.call(DriverCall::CheckpointReconcileBound {
            handle: handle.clone(),
            capture,
        })
        .await
    }
    pub async fn checkpoint_collect_bound(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        self.call(DriverCall::CheckpointCollectBound {
            handle: handle.clone(),
            capture,
        })
        .await
    }
}
