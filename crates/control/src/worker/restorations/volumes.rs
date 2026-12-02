//! Restore import owns the new group until the original boot or collection.
use super::*;
use goldenhoop_runtime::volume_snapshots::{VolumeRestoreAction, VolumeRestoreObservation};
use goldenhoop_store::{
    ManagedVolumePhase, ManagedVolumeQuota, StoredVolumeRestoration,
    VolumeRestorationPhase as Phase,
};

impl Worker {
    pub(super) async fn admit_volume_restoration(
        &self,
        id: Uuid,
        profile: &RuntimeProfile,
        request: &RestoreSnapshot,
        key: &str,
        driver: &dyn WorkerDriver,
    ) -> Result<SnapshotRestored, ApiError> {
        require_capability(profile, Capability::ManagedVolumes)?;
        let (capture, reference) = self.store.volume_restore_source(id).await?;
        let provider = driver.bind_volume_restore(&capture, &reference).await?;
        let limits = driver
            .operations()
            .managed_volumes()?
            .managed_volume_limits()
            .await?;
        self.store
            .create_volume_restoration(
                profile,
                id,
                request,
                &provider,
                ManagedVolumeQuota {
                    count: limits.count,
                    capacity_bytes: limits.capacity_bytes,
                },
                key,
            )
            .await
    }

    pub(in crate::worker) async fn reconcile_volume_restoration(
        &self,
        stored: StoredSandbox,
        restoration: StoredVolumeRestoration,
        driver: &dyn WorkerDriver,
    ) -> Result<(), ApiError> {
        let id = stored.sandbox.id;
        match restoration.phase {
            Phase::Pending
                if self.store.effective_desired(id).await? == DesiredState::Terminated =>
            {
                // Persist the effective termination (including expiry) before
                // closing the only reservation which never granted a permit.
                if stored.sandbox.desired_state != DesiredState::Terminated {
                    self.store
                        .set_desired(
                            id,
                            DesiredState::Terminated,
                            &format!("volume-restore-expire-{id}"),
                        )
                        .await?;
                }
                self.store.discard_volume_restoration(id).await
            }
            Phase::Pending | Phase::Importing => {
                let (binding, first) = self.store.begin_volume_restoration(id).await?;
                let action = if first {
                    VolumeRestoreAction::Start
                } else {
                    VolumeRestoreAction::Reconcile
                };
                match driver.advance_volume_restore(&binding, action).await? {
                    VolumeRestoreObservation::Pending => Ok(()),
                    VolumeRestoreObservation::Imported(proof) => {
                        proof.validate_for(&binding)?;
                        self.store.record_volume_restore_import(&proof).await
                    }
                    VolumeRestoreObservation::Refused(receipt) if !first => {
                        receipt.validate_for(&binding)?;
                        self.store.record_volume_restore_refusal(&receipt).await
                    }
                    VolumeRestoreObservation::Retired(proof) => {
                        proof.validate_for(&binding)?;
                        self.store.record_volume_restore_retirement(&proof).await
                    }
                    VolumeRestoreObservation::Refused(_) => Err(ApiError::new(
                        ErrorCode::Conflict,
                        "first volume restore start returned a reconciliation-only closure",
                    )),
                }
            }
            Phase::Discarding => {
                for slot in &restoration.binding.slots {
                    let v = self.store.managed_volume(slot.volume.volume).await?;
                    if v.request != slot.volume {
                        return Err(ApiError::new(
                            ErrorCode::Conflict,
                            "restore disposal crossed a member binding",
                        ));
                    }
                    if v.phase != ManagedVolumePhase::Collected {
                        // Ordinary collection may now remove these exact
                        // backings; a pending member keeps the source pinned.
                        return Ok(());
                    }
                }
                self.store.discard_volume_restoration(id).await
            }
            Phase::Discarded => {
                let cancelled = self.store.effective_desired(id).await? == DesiredState::Terminated;
                self.stop(
                    stored,
                    driver,
                    "original restore outputs are closed",
                    if cancelled {
                        ExecutionState::Cancelled
                    } else {
                        ExecutionState::Failed
                    },
                )
                .await
            }
            Phase::Materialized | Phase::Active => Err(ApiError::new(
                ErrorCode::InvalidState,
                "materialized restore uses its original boot path",
            )),
        }
    }
}
