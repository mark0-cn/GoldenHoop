//! Reconcile the original immutable publication or close key. Native IO never
//! runs inside a SQLite transaction and cannot grant source-VM launch authority.
use super::*;
use goldenhoop_store::{StoredTemplateVersion, TemplateVersionPhase};

#[cfg(test)]
mod tests;

impl Worker {
    /// Templates validate the live backend together with this worker's probed
    /// storage service, just as ordinary sandbox admission does. Backend state
    /// remains authoritative for every runtime capability.
    pub(super) fn template_runtime_profile(&self, mut profile: RuntimeProfile) -> RuntimeProfile {
        profile.capabilities.remove(&Capability::Artifacts);
        if profile.availability == Availability::Available
            && profile.capabilities.contains(&Capability::Files)
            && self.registration.profiles.iter().any(|registered| {
                registered.id == profile.id
                    && registered.availability == Availability::Available
                    && registered.capabilities.contains(&Capability::Artifacts)
            })
        {
            profile.capabilities.insert(Capability::Artifacts);
        }
        profile
    }

    pub(super) async fn schedule_template_work(
        self: &Arc<Self>,
        tasks: &mut JoinSet<()>,
        offset: &mut usize,
    ) -> Result<(), ApiError> {
        let mut work = self.store.pending_template_ids().await?;
        if !work.is_empty() {
            let start = *offset % work.len();
            work.rotate_left(start);
            *offset = offset.wrapping_add(1);
        }
        for id in work {
            if self.store.worker_role() != goldenhoop_store::WorkerRole::Exclusive
                && !self
                    .store
                    .worker_role()
                    .accepts(&self.store.template_version(id).await?.pin.source.profile)
            {
                continue;
            }
            let Ok(template_permit) = self.template_concurrency.clone().try_acquire_owned() else {
                break;
            };
            let Ok(guard) = self.lock(id).await.try_lock_owned() else {
                continue;
            };
            let worker = self.clone();
            tasks.spawn(async move {
                let (_guard, _template_permit) = (guard, template_permit);
                if let Err(error) = worker.reconcile_template(id).await {
                    report("template_reconciliation_failed", &error);
                }
            });
        }
        Ok(())
    }

    async fn close_template_pin(&self, value: &StoredTemplateVersion) -> Result<(), ApiError> {
        if !self
            .store
            .template_version_can_close(value.pin.version)
            .await?
        {
            return Ok(());
        }
        let driver = self.drivers.get(&value.pin.source.profile).ok_or_else(|| {
            ApiError::new(
                ErrorCode::BackendUnavailable,
                "original template source driver is unavailable",
            )
        })?;
        let observed = driver
            .operations()
            .rootfs_pins()?
            .close_rootfs_pin(&value.pin)
            .await?;
        observed.require_closed(&value.pin)?;
        self.store
            .template_version_closed(value.pin.version, &observed)
            .await
    }

    /// Caller holds this version's worker lock. Inspection is reconciliation,
    /// never fresh verification; exact pin_rootfs revalidation retains the same
    /// native version/publication key and cannot create a second content object.
    pub(super) async fn reconcile_template(&self, version: Uuid) -> Result<(), ApiError> {
        let outcome = self.reconcile_template_inner(version).await;
        if let Err(error) = &outcome
            && let Err(persist) = self
                .store
                .template_reconciliation_error(version, error)
                .await
        {
            report("template_error_persist_failed", &persist);
        }
        outcome
    }
    async fn reconcile_template_inner(&self, version: Uuid) -> Result<(), ApiError> {
        let mut value = self.store.template_version(version).await?;
        if matches!(
            value.phase,
            TemplateVersionPhase::Ready | TemplateVersionPhase::Closed
        ) {
            return Ok(());
        }
        if value.phase == TemplateVersionPhase::Retiring {
            return self.close_template_pin(&value).await;
        }
        let driver = self.drivers.get(&value.pin.source.profile).ok_or_else(|| {
            ApiError::new(
                ErrorCode::BackendUnavailable,
                "original template source driver is unavailable",
            )
        })?;
        let preflight = async {
            value.definition.validate()?;
            if value.pin.defaults.is_none() {
                return Err(ApiError::new(
                    ErrorCode::UnsupportedCapability,
                    "legacy content-only version has no bound machine defaults",
                ));
            }
            let profile = self.template_runtime_profile(driver.profile_snapshot().await);
            require_capability(&profile, Capability::RootfsSnapshot)?;
            if value.definition.definition.startup.is_some() {
                require_capability(&profile, Capability::TemplateStartup)?;
            }
            goldenhoop_core::validate_create(&profile, &value.definition.definition.defaults)?;
            let pins = driver.operations().rootfs_pins()?;
            pins.validate_rootfs_pin(&value.pin)?;
            Ok(pins)
        }
        .await;
        let pins = match preflight {
            Ok(pins) => pins,
            Err(error) => {
                if error.code == ErrorCode::BackendUnavailable || error.retryable {
                    return Err(error);
                }
                self.store
                    .fail_template_publication(version, &error)
                    .await?;
                value = self.store.template_version(version).await?;
                return self.close_template_pin(&value).await;
            }
        };
        value = self.store.begin_template_publication(version).await?;
        if value.phase == TemplateVersionPhase::Retiring {
            return self.close_template_pin(&value).await;
        }
        // A previously dispatched hold may already have a permanent closure.
        // Never treat NotFound as a closure, or an inspected Held as verified.
        match pins.inspect_rootfs_pin(&value.pin).await {
            Ok(observed) => {
                observed.validate_for(&value.pin)?;
                if observed.content_verified {
                    return Err(ApiError::new(
                        ErrorCode::Conflict,
                        "template inspection incorrectly grants fresh verification",
                    ));
                }
                if observed.phase == RootfsPinPhase::Closed {
                    self.store
                        .fail_template_publication(
                            version,
                            &ApiError::new(
                                ErrorCode::Conflict,
                                "original template pin is permanently closed",
                            ),
                        )
                        .await?;
                    self.store
                        .template_version_closed(version, &observed)
                        .await?;
                    return Ok(());
                }
            }
            Err(error) if error.code == ErrorCode::NotFound => {}
            Err(error) => return Err(error),
        }
        let observed = match pins.pin_rootfs(&value.pin).await {
            Ok(observed) => observed,
            Err(error) => {
                if matches!(
                    error.code,
                    ErrorCode::InvalidRequest
                        | ErrorCode::UnsupportedCapability
                        | ErrorCode::Conflict
                        | ErrorCode::InvalidState
                        | ErrorCode::QuotaExceeded
                ) {
                    self.store
                        .fail_template_publication(version, &error)
                        .await?;
                }
                return Err(error);
            }
        };
        observed.validate_for(&value.pin)?;
        if value.definition.definition.startup.is_some()
            && let Err(error) = observed.require_startup(&value.pin)
        {
            self.store
                .fail_template_publication(version, &error)
                .await?;
            let latest = self.store.template_version(version).await?;
            return self.close_template_pin(&latest).await;
        }
        if observed.phase == RootfsPinPhase::Closed {
            self.store
                .fail_template_publication(
                    version,
                    &ApiError::new(
                        ErrorCode::Conflict,
                        "original template pin is permanently closed",
                    ),
                )
                .await?;
            return self.store.template_version_closed(version, &observed).await;
        }
        match self
            .store
            .template_publication_ready(version, &observed)
            .await
        {
            Ok(latest) if latest.phase == TemplateVersionPhase::Retiring => {
                self.close_template_pin(&latest).await
            }
            Ok(_) => Ok(()),
            Err(error) => {
                // A cancellation committed during verification keeps its own
                // close intent. A late Held reply cannot reopen the version.
                let latest = self.store.template_version(version).await?;
                match latest.phase {
                    TemplateVersionPhase::Retiring => self.close_template_pin(&latest).await,
                    TemplateVersionPhase::Closed => Ok(()),
                    _ => Err(error),
                }
            }
        }
    }
}
