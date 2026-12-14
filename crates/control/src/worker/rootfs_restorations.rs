//! Fresh disk boots bind their own acknowledged copy; no retained execution
//! reconciliation or ordinary-create fallback is permitted.
use super::*;
use goldenhoop_store::StoredRootfsRestoration;

impl Worker {
    pub(super) async fn reconcile_rootfs_restoration(
        &self,
        stored: StoredSandbox,
        r: StoredRootfsRestoration,
        driver: &dyn WorkerDriver,
    ) -> Result<(), ApiError> {
        let id = stored.sandbox.id;
        let operation = self.store.operation(r.request.restoration).await?;
        let failed = stored.sandbox.state == SandboxState::Failed
            || operation.state == OperationState::Failed;
        if r.collected
            || failed
            || operation.state == OperationState::Cancelled
            || self.store.effective_desired(id).await? == DesiredState::Terminated
        {
            return self
                .stop(
                    stored,
                    driver,
                    "rootfs restoration target closed before activation",
                    if failed {
                        ExecutionState::Failed
                    } else {
                        ExecutionState::Cancelled
                    },
                )
                .await;
        }
        let result: Result<(), ApiError> = async {
            self.require_template_allocation_pin(&r, driver).await?;
            self.store.begin_rootfs_restoration(id).await?;
            self.save(
                stored.clone(),
                SandboxState::Starting,
                CleanupState::Pending,
                None,
            )
            .await?;
            #[cfg(all(target_os = "linux", target_arch = "x86_64", feature = "kubernetes"))]
            self.require_placement(&stored.sandbox).await?;
            let observed = driver
                .operations()
                .rootfs_restore()?
                .restore_rootfs(&r.request)
                .await?;
            observed.validate_for(&r.request)?;
            self.store
                .record_rootfs_materialization(id, &observed)
                .await?;
            if !matches!(
                driver.rpc(&observed.handle, &AgentRequest::Ping).await?,
                AgentResponse::Pong {version} if !version.is_empty() && version.len()<=64
            ) {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "fresh rootfs target agent did not acknowledge ping",
                ));
            }
            if !Box::pin(self.sync_template_startup(&observed.handle, driver)).await? {
                return Ok(());
            }
            self.store
                .activate_rootfs_restoration(id, &observed.handle)
                .await
        }
        .await;
        if let Err(error) = result {
            let current = self.store.sandbox(id).await?;
            if self.store.effective_desired(id).await? == DesiredState::Terminated {
                return self
                    .stop(
                        current,
                        driver,
                        "rootfs restoration cancelled before activation",
                        ExecutionState::Cancelled,
                    )
                    .await;
            }
            if matches!(
                error.code,
                ErrorCode::InvalidRequest
                    | ErrorCode::InvalidState
                    | ErrorCode::UnsupportedCapability
                    | ErrorCode::Forbidden
                    | ErrorCode::Conflict
                    | ErrorCode::NotFound
            ) {
                self.store
                    .rootfs_restoration_failed(
                        id,
                        &ApiError::new(
                            error.code,
                            "original rootfs restoration was refused; target requires collection",
                        ),
                    )
                    .await?;
                return self
                    .stop(
                        self.store.sandbox(id).await?,
                        driver,
                        "rootfs restoration failed without replacing its target",
                        ExecutionState::Failed,
                    )
                    .await;
            }
            self.save(current,SandboxState::Unknown,CleanupState::Unknown,
                Some("rootfs restoration capacity or transport is unconfirmed; retain original target and references".into())).await?;
            report("rootfs_restoration_unconfirmed", &error);
        }
        Ok(())
    }
}
