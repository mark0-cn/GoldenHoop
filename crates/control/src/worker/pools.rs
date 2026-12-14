use super::*;

impl Worker {
    pub(super) async fn refill_warm_pools(&self) -> Result<(), ApiError> {
        let work = self.store.sandbox_pool_work().await?;
        let needs_samples = work.iter().any(|(_, template)| {
            template.profile == "kubernetes-gvisor"
                && template.metadata.contains_key("goldenhoop.pool.min_idle")
        });
        let inventory = if needs_samples {
            Some(crate::api::nodes::warm_inventory().await)
        } else {
            None
        };
        for (pool, template) in work {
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
            let burst = inventory
                .as_ref()
                .filter(|_| template.profile == "kubernetes-gvisor")
                .and_then(|nodes| nodes.warm_burst_slots(&template.resources));
            self.store
                .refill_sandbox_pool_with_capacity(pool, self.registration.id, validation, burst)
                .await?;
        }
        Ok(())
    }
}
