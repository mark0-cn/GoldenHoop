use super::*;
use crate::rootfs::storage::RootfsBootTarget;

impl NativeEngine {
    pub(in crate::lifecycle) async fn rootfs_boot_observation(
        &self,
        request: &RootfsBootRequest,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        let result:Result<serde_json::Value>=async {
            if !self.inner.cfg.record_path(request.sandbox.id).try_exists()? {
                return Err(ApiError::new(ErrorCode::NotFound,"original rootfs target journal is absent").into());
            }
            let binding=self.rootfs_boot_binding(request)?;
            let record=self.load(request.sandbox.id)?;
            let handle=native_handle(self.inner.cfg.installation_id,record.owner.sandbox_id,record.owner.generation);
            let observation=self.inspect(&handle).await?;
            if observation.state!=ObservedState::Running || !record.ever_ready {
                return Err(ApiError::new(ErrorCode::InvalidState,"original rootfs target is not an observed Ready VM").into());
            }
            let copy=self.inner.cfg.rootfs_store()?.boot_materialization(&binding.target)?
                .ok_or_else(||invalid("original independent rootfs copy acknowledgement is absent"))?;
            Ok(serde_json::json!({"handle":handle,"state":observation.state,"request_sha256":request.digest()?,
                "reference":binding.target.reference,"operation":binding.target.operation,"copy":copy}))
        }.await;
        result.map_err(|e| {
            e.downcast_ref::<ApiError>()
                .cloned()
                .unwrap_or_else(|| unavailable(e))
        })
    }
    pub(in crate::lifecycle) async fn rootfs_boot_collect(
        &self,
        request: &RootfsBootRequest,
    ) -> std::result::Result<(), ApiError> {
        let lock = self.vm_lock(request.sandbox.id).await;
        let _guard = lock.lock().await;
        let result: Result<()> = async {
            let cfg = &self.inner.cfg;
            request.digest()?;
            if request.reference.installation != cfg.installation_id
                || request.sandbox.profile != PROFILE
                || request.request.profile != PROFILE
                || request.sandbox.image != request.request.image
                || request.sandbox.resources != request.request.resources
            {
                return Err(invalid(
                    "rootfs target collection request differs from its frozen identity",
                )
                .into());
            }
            if self.rootfs_target_already_closed(request)? {
                return Ok(());
            }
            if !cfg.record_path(request.sandbox.id).try_exists()? {
                return self.close_unallocated_rootfs_target(request).await;
            }
            let binding = self.rootfs_boot_binding(request)?;
            let record = self.load(request.sandbox.id)?;
            if record
                .rootfs_boot
                .as_ref()
                .is_none_or(|b| b.target != binding.target)
            {
                return Err(invalid("rootfs target collector lost its original generation").into());
            }
            self.remove_owned(&record).await?;
            let current = self.load(request.sandbox.id)?;
            if current.owner != record.owner
                || serde_json::to_value(&current.rootfs_boot)?
                    != serde_json::to_value(&record.rootfs_boot)?
                || current.phase != "collected"
                || !self.physical_absence(&current)?
            {
                return Err(
                    invalid("original rootfs target physical collection is unconfirmed").into(),
                );
            }
            self.close_collected_rootfs_boot(&current).await?;
            Ok(())
        }
        .await;
        result.map_err(|e| {
            e.downcast_ref::<ApiError>()
                .cloned()
                .unwrap_or_else(|| unavailable(e))
        })
    }
    pub(in crate::lifecycle) async fn rootfs_boot(
        &self,
        request: &RootfsBootRequest,
    ) -> std::result::Result<RuntimeHandle, ApiError> {
        self.create_with_input(
            &request.sandbox,
            &request.request,
            None,
            None,
            Some(request),
            None,
        )
        .await
    }
    pub(super) fn rootfs_boot_binding(
        &self,
        request: &RootfsBootRequest,
    ) -> Result<RootfsBootBinding> {
        let digest = request.digest()?;
        let cfg = &self.inner.cfg;
        if cfg.record_path(request.sandbox.id).try_exists()? {
            let record = self.load(request.sandbox.id)?;
            let binding = record.rootfs_boot.as_ref().ok_or_else(|| {
                ApiError::new(
                    ErrorCode::Conflict,
                    "native target belongs to another boot kind",
                )
            })?;
            if record.owner.request_sha256 != digest
                || record.owner.expires_at != request.sandbox.expires_at
                || binding.target.reference != request.reference
                || binding.target.operation != request.operation
            {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "native rootfs target has a different immutable intent",
                )
                .into());
            }
            return Ok(binding.clone());
        }
        let store = cfg.rootfs_store()?;
        let preview: crate::rootfs::RootfsManifest =
            serde_json::from_value(store.inspect(request.reference.capture)?["manifest"].clone())?;
        let boot = cfg.rootfs_boot_contract_for_origin(&preview.intent.origin)?;
        let manifest = store.manifest_for_boot(&request.reference, &boot)?;
        if cfg.rootfs_image_name(&manifest.intent.origin)? != request.request.image {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "rootfs boot image differs from its captured origin",
            )
            .into());
        }
        let expected = native_handle(
            manifest.intent.source.installation,
            manifest.intent.source.sandbox,
            manifest.intent.source.source_generation,
        );
        if request
            .expected_source
            .as_ref()
            .is_some_and(|value| value != &expected)
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "rootfs captured source generation differs",
            )
            .into());
        }
        let generation = Uuid::new_v4();
        Ok(RootfsBootBinding {
            target: RootfsBootTarget::observe(
                request.reference.clone(),
                request.operation,
                request.sandbox.id,
                generation,
                digest,
                cfg.paths(generation)?.root,
            )?,
            manifest,
        })
    }
    pub(super) async fn rootfs_supervisor_input(
        &self,
        binding: &RootfsBootBinding,
    ) -> Result<File> {
        let store = self.inner.cfg.rootfs_store()?;
        let boot = self
            .inner
            .cfg
            .rootfs_boot_contract_for_origin(&binding.manifest.intent.origin)?;
        // This acknowledged mutation runs before yielding to a read-only worker;
        // dropping an IPC future cannot leave a late reservation writer.
        store.reserve_boot(binding.target.clone(), &boot)?;
        let permit = self
            .inner
            .capture_slot
            .clone()
            .try_acquire_owned()
            .map_err(|_| {
                ApiError::new(
                    ErrorCode::BackendUnavailable,
                    "rootfs source verification worker is reserved",
                )
            })?;
        let target = binding.target.clone();
        let reader = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            store.boot_reader(&target, &boot)
        })
        .await??;
        reader.supervisor_lock()
    }
    pub(super) async fn close_collected_rootfs_boot(&self, record: &VmJournal) -> Result<()> {
        let Some(binding) = &record.rootfs_boot else {
            return Ok(());
        };
        if !self.physical_absence(record)? {
            return Err(invalid("rootfs native target physical collection is unconfirmed").into());
        }
        let proof = CollectedRootfsBoot::observe(&self.inner.cfg, record)?;
        self.inner
            .cfg
            .rootfs_store()?
            .close_collected_boot(&binding.target, &proof)
    }
}
