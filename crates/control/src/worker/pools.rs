use super::*;

impl Worker {
    pub(super) async fn refill_warm_pools(&self) -> Result<(), ApiError> {
        for (pool, template) in self.store.sandbox_pool_work().await? {
            let validation = self
                .drivers
                .get(&template.profile)
                .ok_or_else(|| {
                    ApiError::new(
                        ErrorCode::BackendUnavailable,
                        "sandbox pool driver is absent",
                    )
                })
                .and_then(|driver| driver.validate_warm_template(&template));
            self.store
                .refill_sandbox_pool(pool, self.registration.id, validation)
                .await?;
        }
        Ok(())
    }
}
