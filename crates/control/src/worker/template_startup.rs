//! Startup launch observation is separate from application health and completion.
use super::*;
#[cfg(test)]
mod tests;

impl Worker {
    pub(super) async fn fail_template_startup(
        &self,
        handle: &RuntimeHandle,
        driver: &dyn WorkerDriver,
        reason: &str,
    ) -> Result<bool, ApiError> {
        let error = ApiError::new(ErrorCode::InvalidState, reason);
        if let Some(r) = self.store.rootfs_restoration(handle.sandbox_id).await? {
            if !r.active {
                self.store
                    .rootfs_restoration_failed(handle.sandbox_id, &error)
                    .await?;
            }
        } else if let Some(r) = self.store.restoration(handle.sandbox_id).await?
            && !r.active
        {
            self.store
                .restoration_failed(handle.sandbox_id, &error)
                .await?;
        }
        Box::pin(self.stop(
            self.store.sandbox(handle.sandbox_id).await?,
            driver,
            reason,
            ExecutionState::Failed,
        ))
        .await?;
        Ok(false)
    }

    pub(super) async fn sync_template_startup(
        &self,
        handle: &RuntimeHandle,
        driver: &dyn WorkerDriver,
    ) -> Result<bool, ApiError> {
        let Some(startup) = self.store.template_startup(handle.sandbox_id).await? else {
            return Ok(true);
        };
        let stored = self.store.execution(startup.execution).await?;
        if !Box::pin(self.sync_execution(handle, driver, stored)).await? {
            return Ok(false);
        }
        let current = self
            .store
            .template_startup(handle.sandbox_id)
            .await?
            .ok_or_else(|| {
                ApiError::new(ErrorCode::Conflict, "original startup binding disappeared")
            })?;
        let execution = self.store.execution(current.execution).await?.execution;
        Ok(current.acknowledged
            && execution.started_at == current.started_at
            && match execution.state {
                ExecutionState::Running => execution.cleanup == CleanupState::Pending,
                ExecutionState::Succeeded => {
                    execution.exit_code == Some(0) && execution.cleanup == CleanupState::Complete
                }
                _ => false,
            })
    }
}
