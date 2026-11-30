//! Distinguish a definitively closed original boot from an absent lookup.
use super::*;
use goldenhoop_runtime::volumes::ManagedVolumeAttachment;

impl NativeEngine {
    pub(in crate::lifecycle) async fn observe_initial_boot_closure(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        attachments: Vec<ManagedVolumeAttachment>,
    ) -> std::result::Result<Option<InitialBootClosure>, ApiError> {
        self.initial_boot_closure(sandbox, request, attachments)
            .await
            .map_err(|error| {
                error
                    .downcast_ref::<ApiError>()
                    .cloned()
                    .unwrap_or_else(|| unavailable(error))
            })
    }

    async fn initial_boot_closure(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        mut attachments: Vec<ManagedVolumeAttachment>,
    ) -> Result<Option<InitialBootClosure>> {
        let lock = self.vm_lock(sandbox.id).await;
        let _guard = lock.lock().await;
        if !self.inner.cfg.record_path(sandbox.id).try_exists()? {
            return Ok(None);
        }
        let mut record = self.load(sandbox.id)?;
        if !matches!(record.phase.as_str(), "vm_collected" | "collected")
            || record.rootfs_boot.is_some()
            || record.restore.is_some()
            || record.profile_probe_context_sha256.is_some()
        {
            return Ok(None);
        }
        let conflicts =
            || ApiError::new(ErrorCode::Conflict, "original native boot intent differs");
        let base = request_digest(request)?;
        let digest = match &record.volume_boot {
            Some(binding) => {
                attachments.sort_by(|a, b| a.mount_name.cmp(&b.mount_name));
                if binding.requests != attachments {
                    return Err(conflicts().into());
                }
                // The recorded store and original restored references are part
                // of the digest. Never re-admit a backing or reopen an image.
                binding.digest(&base)?
            }
            None if attachments.is_empty() => base,
            None => return Err(conflicts().into()),
        };
        if request.profile != PROFILE
            || sandbox.profile != PROFILE
            || sandbox.image != request.image
            || sandbox.resources != request.resources
            || record.resources != request.resources
            || record.owner.expires_at != sandbox.expires_at
            || (sandbox.expires_at - sandbox.created_at).to_std().ok()
                != Some(Duration::from_secs(request.ttl_seconds))
            || record.owner.request_sha256 != digest
            || record
                .selected_image
                .as_ref()
                .is_some_and(|image| image.reference.to_string() != request.image)
        {
            return Err(conflicts().into());
        }
        if record.phase == "vm_collected" {
            self.settle_collected(&record).await?;
            record = self.load(sandbox.id)?;
        }
        if record.phase != "collected" || !self.physical_absence(&record)? {
            return Err(invalid("original native boot collection is unconfirmed").into());
        }
        Ok(Some(InitialBootClosure {
            handle: self.handle(&record),
            ever_ready: record.ever_ready,
        }))
    }
}
