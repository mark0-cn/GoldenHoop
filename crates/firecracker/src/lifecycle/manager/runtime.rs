//! Expose verified root filesystem and memory capabilities through the runtime traits.
use super::*;

#[async_trait]
impl RootfsPinOps for FirecrackerDriver {
    fn validate_rootfs_pin(&self, request: &RootfsPinRequest) -> std::result::Result<(), ApiError> {
        crate::lifecycle::rootfs_pins::validate_defaults(&self.cfg, request)
    }
    async fn pin_rootfs(
        &self,
        request: &RootfsPinRequest,
    ) -> std::result::Result<RootfsPinObservation, ApiError> {
        self.validate_rootfs_pin(request)?;
        let pin = crate::lifecycle::rootfs_pins::native_pin(&self.cfg, request)?;
        let value = self
            .call(DriverCall::RootfsPin { pin: Box::new(pin) })
            .await?;
        crate::lifecycle::rootfs_pins::project(
            &self.cfg,
            request,
            crate::lifecycle::rootfs_pins::Action::Verify,
            value,
        )
    }
    async fn inspect_rootfs_pin(
        &self,
        request: &RootfsPinRequest,
    ) -> std::result::Result<RootfsPinObservation, ApiError> {
        let pin = crate::lifecycle::rootfs_pins::native_pin(&self.cfg, request)?;
        let value = self
            .call(DriverCall::RootfsPinInspect { pin: Box::new(pin) })
            .await?;
        crate::lifecycle::rootfs_pins::project(
            &self.cfg,
            request,
            crate::lifecycle::rootfs_pins::Action::Inspect,
            value,
        )
    }
    async fn close_rootfs_pin(
        &self,
        request: &RootfsPinRequest,
    ) -> std::result::Result<RootfsPinObservation, ApiError> {
        let pin = crate::lifecycle::rootfs_pins::native_pin(&self.cfg, request)?;
        let value = self
            .call(DriverCall::RootfsPinClose { pin: Box::new(pin) })
            .await?;
        crate::lifecycle::rootfs_pins::project(
            &self.cfg,
            request,
            crate::lifecycle::rootfs_pins::Action::Close,
            value,
        )
    }
}

#[async_trait]
impl RootfsCaptureOps for FirecrackerDriver {
    fn validate_rootfs_capture(
        &self,
        request: &RootfsCaptureRequest,
    ) -> std::result::Result<(), ApiError> {
        crate::lifecycle::rootfs_snapshots::validate(&self.cfg, request)
    }
    async fn capture_rootfs(
        &self,
        request: &RootfsCaptureRequest,
    ) -> std::result::Result<RootfsCaptureObservation, ApiError> {
        self.validate_rootfs_capture(request)?;
        let value = self.rootfs_capture(&request.handle, request.id).await?;
        crate::lifecycle::rootfs_snapshots::project(&self.cfg, request, value)
    }
    async fn inspect_rootfs_capture(
        &self,
        request: &RootfsCaptureRequest,
    ) -> std::result::Result<RootfsCaptureObservation, ApiError> {
        request.validate_identity()?;
        let value = self.rootfs_original_observation(request).await?;
        let mut observation =
            crate::lifecycle::rootfs_snapshots::project(&self.cfg, request, value.clone())?;
        if value["phase"] == "captured"
            && observation.source_released
            && value["producer_settled"] == true
            && !matches!(observation.state, RootfsCaptureState::Failed(_))
        {
            if let Err(error) = self.rootfs_validate(&request.handle, request.id).await {
                let reason = ApiError::new(
                    error.code,
                    "original rootfs inspection is unconfirmed; retain its operation and content",
                );
                observation.state = if matches!(
                    error.code,
                    ErrorCode::Conflict
                        | ErrorCode::InvalidState
                        | ErrorCode::UnsupportedCapability
                        | ErrorCode::Forbidden
                ) {
                    RootfsCaptureState::Failed(reason)
                } else {
                    RootfsCaptureState::Unknown(reason)
                };
                return Ok(observation);
            }
            let value = self.rootfs_read(&request.handle, request.id, false).await?;
            return crate::lifecycle::rootfs_snapshots::project(&self.cfg, request, value);
        }
        Ok(observation)
    }
    async fn collect_rootfs_capture(
        &self,
        request: &RootfsCaptureRequest,
    ) -> std::result::Result<RootfsCaptureObservation, ApiError> {
        request.validate_identity()?;
        let value = self.rootfs_original_observation(request).await?;
        let mut observation =
            crate::lifecycle::rootfs_snapshots::project(&self.cfg, request, value.clone())?;
        if !observation.source_released {
            return Ok(observation);
        }
        // Collect only an existing inspector job; deleting uninspected content
        // never grants authority to start a new inspection.
        if value
            .get("inspector")
            .is_some_and(|i| !i.is_null() && i["phase"] != "collected")
            && let Err(error) = self.rootfs_validate(&request.handle, request.id).await
        {
            observation.state = RootfsCaptureState::Unknown(ApiError::new(
                error.code,
                "original rootfs inspector collection remains unconfirmed",
            ));
            return Ok(observation);
        }
        match self.rootfs_read(&request.handle, request.id, true).await {
            Ok(value) => crate::lifecycle::rootfs_snapshots::project(&self.cfg, request, value),
            Err(error) => {
                observation.state = RootfsCaptureState::Unknown(ApiError::new(
                    error.code,
                    "original rootfs content or reference collection remains unconfirmed",
                ));
                Ok(observation)
            }
        }
    }
}

#[async_trait]
impl RootfsRestoreOps for FirecrackerDriver {
    fn validate_rootfs_restore(
        &self,
        request: &RootfsRestoreRequest,
    ) -> std::result::Result<(), ApiError> {
        crate::lifecycle::rootfs_snapshots::restore_request(&self.cfg, request).map(|_| ())
    }
    async fn restore_rootfs(
        &self,
        request: &RootfsRestoreRequest,
    ) -> std::result::Result<RootfsRestoreObservation, ApiError> {
        let boot = crate::lifecycle::rootfs_snapshots::restore_request(&self.cfg, request)?;
        let handle: RuntimeHandle = self
            .call(DriverCall::RootfsBoot {
                boot: Box::new(boot.clone()),
            })
            .await?;
        let value = self
            .call(DriverCall::RootfsBootObservation {
                boot: Box::new(boot),
            })
            .await?;
        crate::lifecycle::rootfs_snapshots::project_restore(&self.cfg, request, &handle, value)
    }
    async fn collect_rootfs_restore(
        &self,
        request: &RootfsRestoreRequest,
    ) -> std::result::Result<(), ApiError> {
        let boot = crate::lifecycle::rootfs_snapshots::restore_request(&self.cfg, request)?;
        self.call(DriverCall::RootfsBootCollect {
            boot: Box::new(boot),
        })
        .await
    }
}

#[async_trait]
impl MemoryCaptureOps for FirecrackerDriver {
    fn validate_memory_capture(
        &self,
        request: &MemoryCaptureRequest,
    ) -> std::result::Result<(), ApiError> {
        crate::lifecycle::snapshots::validate(&self.cfg, request)
    }
    async fn capture_memory(
        &self,
        request: &MemoryCaptureRequest,
    ) -> std::result::Result<MemoryCaptureObservation, ApiError> {
        self.validate_memory_capture(request)?;
        let value = self
            .checkpoint_capture_observed(&request.handle, request.id)
            .await?;
        crate::lifecycle::snapshots::project(&self.cfg, request, value)
    }
    async fn inspect_memory_capture(
        &self,
        request: &MemoryCaptureRequest,
    ) -> std::result::Result<MemoryCaptureObservation, ApiError> {
        let value = match self
            .checkpoint_inspect_bound(&request.handle, request.id)
            .await
        {
            Ok(value) => value,
            Err(error) if error.code == ErrorCode::NotFound => {
                self.checkpoint_reconcile_bound(&request.handle, request.id)
                    .await?
            }
            Err(error) => return Err(error),
        };
        crate::lifecycle::snapshots::project(&self.cfg, request, value)
    }
    async fn collect_memory_capture(
        &self,
        request: &MemoryCaptureRequest,
    ) -> std::result::Result<MemoryCaptureObservation, ApiError> {
        request.validate_identity()?;
        let value = match self
            .checkpoint_collect_bound(&request.handle, request.id)
            .await
        {
            Ok(value) => value,
            Err(error) if error.code == ErrorCode::NotFound => {
                self.checkpoint_reconcile_bound(&request.handle, request.id)
                    .await?
            }
            Err(error) => return Err(error),
        };
        crate::lifecycle::snapshots::project(&self.cfg, request, value)
    }
}

#[async_trait]
impl MemoryRestoreOps for FirecrackerDriver {
    fn validate_memory_restore(
        &self,
        request: &MemoryRestoreRequest,
    ) -> std::result::Result<(), ApiError> {
        crate::lifecycle::snapshots::restore_request(&self.cfg, request).map(|_| ())
    }
    async fn restore_memory(
        &self,
        request: &MemoryRestoreRequest,
    ) -> std::result::Result<RuntimeHandle, ApiError> {
        self.checkpoint_restore(&crate::lifecycle::snapshots::restore_request(
            &self.cfg, request,
        )?)
        .await
    }
    async fn collect_memory_restore(
        &self,
        request: &MemoryRestoreRequest,
    ) -> std::result::Result<(), ApiError> {
        self.checkpoint_restore_collect(&crate::lifecycle::snapshots::restore_request(
            &self.cfg, request,
        )?)
        .await
    }
}

#[async_trait]
impl RuntimeDriver for FirecrackerDriver {
    fn operations(&self) -> RuntimeOperations<'_> {
        let rootfs = self
            .cfg
            .rootfs
            .as_ref()
            .is_some_and(|config| config.inspector_image.is_some());
        RuntimeOperations {
            managed_volumes: self.cfg.native_volumes.is_some().then_some(self),
            rootfs_pins: rootfs.then_some(self),
            rootfs_capture: rootfs.then_some(self),
            rootfs_restore: rootfs.then_some(self),
            memory_capture: self.cfg.checkpoints.is_some().then_some(self),
            memory_restore: self.cfg.checkpoints.is_some().then_some(self),
        }
    }

    async fn probe(&self) -> RuntimeProfile {
        let result: std::result::Result<RuntimeProfile, ApiError> =
            self.call(DriverCall::Probe).await;
        let mut profile = result.unwrap_or_else(|_| {
            let mut value = crate::lifecycle::driver::profile(&self.cfg);
            value.availability = Availability::Unavailable;
            value.reason = Some("native manager or actual lifecycle probe is unavailable".into());
            value
        });
        if self.cfg.desktop_rootfs_sha256.is_some()
            && profile.availability == Availability::Available
            && profile.capabilities.contains(&Capability::MemorySnapshot)
        {
            profile.capabilities.insert(Capability::WarmPool);
        }
        *self.profile.write().await = profile.clone();
        profile
    }
    async fn create(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
    ) -> std::result::Result<RuntimeHandle, ApiError> {
        self.call(DriverCall::Create {
            sandbox: sandbox.clone(),
            request: request.clone(),
        })
        .await
    }
    async fn inspect(
        &self,
        handle: &RuntimeHandle,
    ) -> std::result::Result<RuntimeObservation, ApiError> {
        self.call(DriverCall::Inspect {
            handle: handle.clone(),
        })
        .await
    }
    async fn remove(&self, handle: &RuntimeHandle) -> std::result::Result<(), ApiError> {
        self.call(DriverCall::Remove {
            handle: handle.clone(),
        })
        .await
    }
    async fn discover(&self) -> std::result::Result<Vec<RuntimeHandle>, ApiError> {
        self.call(DriverCall::Discover).await
    }
    async fn pause(&self, handle: &RuntimeHandle) -> std::result::Result<(), ApiError> {
        self.call(DriverCall::Pause {
            handle: handle.clone(),
        })
        .await
    }
    async fn resume(&self, handle: &RuntimeHandle) -> std::result::Result<(), ApiError> {
        self.call(DriverCall::Resume {
            handle: handle.clone(),
        })
        .await
    }
}
#[async_trait]
impl AgentTransport for FirecrackerDriver {
    async fn rpc(
        &self,
        handle: &RuntimeHandle,
        request: &AgentRequest,
    ) -> std::result::Result<AgentResponse, ApiError> {
        self.rpc_reply(handle, request).await?.into_result()
    }
    async fn rpc_reply(
        &self,
        handle: &RuntimeHandle,
        request: &AgentRequest,
    ) -> std::result::Result<AgentReply, ApiError> {
        self.call(DriverCall::Rpc {
            handle: handle.clone(),
            request: request.clone(),
        })
        .await
    }
}
