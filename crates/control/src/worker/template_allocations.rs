//! Admit one original frozen version only after its native hold is confirmed.
use super::*;
use goldenhoop_store::TemplateVersionPhase;

pub(super) async fn create(
    State(worker): State<Arc<Worker>>,
    ApiJson(call): ApiJson<crate::InternalTemplateAllocationCall>,
) -> Result<Json<TemplateAllocation>, HttpError> {
    let result = worker
        .admit_template_allocation(
            call.template_id,
            call.request.version_id,
            &call.idempotency_key,
        )
        .await;
    if let Err(error) = &result {
        // Host-side diagnostics retain the typed cause. Public allocation
        // projections continue to redact backend details and private references.
        report("template_allocation_admission_failed", error);
    }
    Ok(Json(result?))
}

impl Worker {
    pub(super) async fn admit_template_allocation(
        &self,
        template: Uuid,
        version: Uuid,
        key: &str,
    ) -> Result<TemplateAllocation, ApiError> {
        if let Some(value) = self
            .store
            .prior_template_allocation(template, version, key)
            .await?
        {
            return self
                .store
                .template_allocation_view(value.restoration.request.target.id)
                .await;
        }
        let _guard = self.lock(version).await.lock_owned().await;
        if let Some(value) = self
            .store
            .prior_template_allocation(template, version, key)
            .await?
        {
            return self
                .store
                .template_allocation_view(value.restoration.request.target.id)
                .await;
        }
        let value = self.store.template_version(version).await?;
        if value.pin.template != template {
            return Err(ApiError::new(
                ErrorCode::NotFound,
                "template version not found",
            ));
        }
        value.definition.validate()?;
        if value.pin.defaults.is_none() {
            return Err(ApiError::new(
                ErrorCode::UnsupportedCapability,
                "legacy versions have no validated defaults",
            ));
        }
        if value.phase != TemplateVersionPhase::Ready || !value.source_reserved {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "template version is not Ready",
            ));
        }
        let request = &value.definition.definition.defaults;
        let driver = self.drivers.get(&request.profile).ok_or_else(|| {
            ApiError::new(
                ErrorCode::BackendUnavailable,
                "original template driver is unavailable",
            )
        })?;
        let profile = self.template_runtime_profile(driver.profile_snapshot().await);
        require_capability(&profile, Capability::RootfsSnapshot)?;
        if value.definition.definition.startup.is_some() {
            require_capability(&profile, Capability::TemplateStartup)?;
        }
        goldenhoop_core::validate_create(&profile, request)?;
        let operations = driver.operations();
        let pins = operations
            .rootfs_pins
            .filter(|_| profile.availability == Availability::Available)
            .ok_or_else(|| {
                ApiError::new(
                    ErrorCode::BackendUnavailable,
                    "original template driver is unavailable",
                )
            })?;
        if !(1..=86400).contains(&request.ttl_seconds) {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "template target lifetime quota exceeded",
            ));
        }
        pins.validate_rootfs_pin(&value.pin)?;
        let now = Utc::now();
        let provisional = RootfsRestoreRequest {
            snapshot_id: value.pin.snapshot_id,
            restoration: Uuid::new_v4(),
            source: value.pin.source.clone(),
            target: Sandbox {
                gpu_count: request.gpu_count,
                id: Uuid::new_v4(),
                profile: request.profile.clone(),
                image: request.image.clone(),
                state: SandboxState::Pending,
                desired_state: DesiredState::Running,
                cleanup: CleanupState::Pending,
                created_at: now,
                expires_at: now + chrono::Duration::seconds(request.ttl_seconds as i64),
                observed_at: None,
                resources: request.resources.clone(),
                metadata: request.metadata.clone(),
                reason: None,
            },
            request: request.clone(),
            manifest: value.pin.manifest.clone(),
            reference: value.pin.reference.clone(),
        };
        operations
            .rootfs_restore()?
            .validate_rootfs_restore(&provisional)?;
        let inspected = pins
            .inspect_rootfs_pin(&value.pin)
            .await
            .inspect_err(|error| report("template_allocation_pin_inspection_failed", error))?;
        inspected.validate_for(&value.pin)?;
        if inspected.phase != RootfsPinPhase::Held || inspected.content_verified {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "original template pin is not held",
            ));
        }
        let verified = pins
            .pin_rootfs(&value.pin)
            .await
            .inspect_err(|error| report("template_allocation_pin_verification_failed", error))?;
        verified.validate_for(&value.pin)?;
        if value.definition.definition.startup.is_some() {
            verified.require_startup(&value.pin)?;
        }
        if verified.phase != RootfsPinPhase::Held || !verified.content_verified {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "original template content is not verified",
            ));
        }
        let target = self
            .store
            .create_template_allocation(template, version, &profile, key)
            .await?;
        self.store
            .template_allocation_view(target.restoration.request.target.id)
            .await
    }

    pub(super) async fn require_template_allocation_pin(
        &self,
        r: &goldenhoop_store::StoredRootfsRestoration,
        driver: &dyn WorkerDriver,
    ) -> Result<(), ApiError> {
        let Some(value) = self
            .store
            .template_allocation_if_any(r.request.target.id)
            .await?
        else {
            return Ok(());
        };
        if value.request_sha256 != r.request.fingerprint()? {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "original template target intent differs",
            ));
        }
        if !r.materialized {
            let version = self.store.template_version(value.version).await?;
            let observed = driver
                .operations()
                .rootfs_pins()?
                .inspect_rootfs_pin(&version.pin)
                .await?;
            observed.validate_for(&version.pin)?;
            if observed.phase != RootfsPinPhase::Held || observed.content_verified {
                return Err(ApiError::new(
                    ErrorCode::InvalidState,
                    "original template pin closed before independent target copy",
                ));
            }
        }
        Ok(())
    }
}
