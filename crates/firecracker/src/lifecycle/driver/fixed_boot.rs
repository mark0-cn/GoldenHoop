//! A root-only observer and stop fence for fixed-image node workloads.
use super::*;

impl NativeEngine {
    fn fixed_boot_digest(&self, sandbox: &Sandbox, request: &CreateSandbox) -> Result<String> {
        let cfg = &self.inner.cfg;
        let valid_binding = request.metadata.len() == 1
            && request
                .metadata
                .get(FIXED_BOOT_BINDING_KEY)
                .is_some_and(|value| {
                    value.len() == 64
                        && value
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                });
        if !valid_binding
            || sandbox.metadata != request.metadata
            || sandbox.id.is_nil()
            || sandbox.profile != PROFILE
            || request.profile != PROFILE
            || sandbox.image != cfg.image
            || request.image != cfg.image
            || sandbox.resources != request.resources
            || sandbox.desired_state != DesiredState::Running
            || sandbox.created_at > Utc::now()
            || request.ttl_seconds == 0
            || request.ttl_seconds > cfg.max_ttl_seconds
            || (sandbox.expires_at - sandbox.created_at).to_std().ok()
                != Some(Duration::from_secs(request.ttl_seconds))
            || request.network != NetworkPolicy::default()
            || request.child_budget.is_some()
            || request.feature_limit.is_some()
            || !request.volumes.is_empty()
            || cfg.prepared_images.is_some()
            || cfg.checkpoints.is_some()
            || cfg.rootfs.is_some()
            || cfg.native_volumes.is_some()
            || validate_resources(&request.resources, &cfg.max_resources).is_err()
        {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "invalid fixed native boot intent",
            )
            .into());
        }
        request_digest(request)
    }

    fn fixed_boot_record(&self, sandbox: &Sandbox, digest: &str) -> Result<Option<VmJournal>> {
        let cfg = &self.inner.cfg;
        if !cfg.record_path(sandbox.id).try_exists()? {
            return Ok(None);
        }
        let record = self.load(sandbox.id)?;
        if record.owner.request_sha256 != digest
            || record.owner.expires_at != sandbox.expires_at
            || record.resources != sandbox.resources
            || record.restore.is_some()
            || record.rootfs_boot.is_some()
            || record.volume_boot.is_some()
            || record.selected_image.is_some()
            || record.profile_probe_context_sha256.is_some()
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "fixed native boot belongs to another intent",
            )
            .into());
        }
        Ok(Some(record))
    }

    pub(in crate::lifecycle) async fn fixed_boot_handle(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
    ) -> std::result::Result<Option<RuntimeHandle>, ApiError> {
        let lock = self.vm_lock(sandbox.id).await;
        let _guard = lock.lock().await;
        let result = self.fixed_boot_digest(sandbox, request).and_then(|digest| {
            self.fixed_boot_record(sandbox, &digest)
                .map(|record| record.map(|record| self.handle(&record)))
        });
        result.map_err(boot_error)
    }

    pub(in crate::lifecycle) async fn collect_fixed_boot(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
    ) -> std::result::Result<FixedBootClosure, ApiError> {
        let lock = self.vm_lock(sandbox.id).await;
        let _guard = lock.lock().await;
        let work: Result<FixedBootClosure> = async {
            let digest = self.fixed_boot_digest(sandbox, request)?;
            let Some(record) = self.fixed_boot_record(sandbox, &digest)? else {
                let mut fence = Sha256::new();
                fence.update(b"goldenhoop.fixed-initial-boot.v1\0");
                fence.update(digest.as_bytes());
                fence.update(sandbox.expires_at.to_rfc3339().as_bytes());
                self.fence_unstarted_fixed_boot(sandbox.id, format!("{:x}", fence.finalize()))
                    .await?;
                return Ok(FixedBootClosure::UnstartedFenced);
            };
            self.remove_owned(&record).await?;
            let current = self.load(sandbox.id)?;
            if current.owner != record.owner
                || current.phase != "collected"
                || !self.physical_absence(&current)?
            {
                return Err(
                    invalid("original fixed native boot collection remains unconfirmed").into(),
                );
            }
            Ok(FixedBootClosure::NativeCollected {
                closure: InitialBootClosure {
                    handle: self.handle(&current),
                    ever_ready: current.ever_ready,
                },
            })
        }
        .await;
        work.map_err(boot_error)
    }
}

fn boot_error(error: Box<dyn std::error::Error + Send + Sync>) -> ApiError {
    error
        .downcast_ref::<ApiError>()
        .cloned()
        .unwrap_or_else(|| unavailable(error))
}
