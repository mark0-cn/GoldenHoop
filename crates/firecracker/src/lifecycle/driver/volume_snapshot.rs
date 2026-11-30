//! Manager-owned private data snapshot. The VM lock excludes ordinary use and
//! the supervisor journal retains the fence if this manager stops.
use super::*;
use crate::volumes::snapshot::{
    VolumeRestoreRequest, VolumeRestoreStatus, VolumeSnapshotCapture, VolumeSnapshotCopyPolicy,
    VolumeSnapshotPhase, VolumeSnapshotStatus, VolumeSnapshotStore,
};
use goldenhoop_runtime::volume_snapshots::{
    VolumeCaptureArtifact, VolumeCaptureBinding, VolumeCaptureReady, VolumeCaptureRefusalReceipt,
    VolumeCaptureRequest,
};

fn known_error(error: Box<dyn std::error::Error + Send + Sync>) -> ApiError {
    error
        .downcast_ref::<ApiError>()
        .cloned()
        .unwrap_or_else(|| unavailable(error))
}

fn capture_id(capture: Uuid) -> Result<()> {
    if capture.is_nil() {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "volume snapshot capture ID is nil",
        )
        .into());
    }
    Ok(())
}

fn projected(
    mut status: VolumeSnapshotStatus,
    record: &VmJournal,
    hold: VolumeSnapshotHold,
) -> VolumeSnapshotStatus {
    // Acknowledging guest thaw is not the same as the supervisor releasing its
    // durable operation fence. A caller never receives Ready in between them.
    if record.volume_snapshot_hold == Some(hold) {
        status.source_released = false;
        status.reference = None;
        if status.phase == VolumeSnapshotPhase::Ready {
            status.phase = VolumeSnapshotPhase::Captured;
        }
    }
    status
}

fn bound_hold(
    record: &VmJournal,
    store: &VolumeSnapshotStore,
    capture: Uuid,
) -> Result<VolumeSnapshotHold> {
    let claim = VolumeSnapshotHold {
        store: store.store_id(),
        capture,
    };
    if record
        .volume_snapshot_hold
        .is_some_and(|active| active.capture == capture && active != claim)
    {
        return Err(invalid("volume snapshot store changed under the original source hold").into());
    }
    Ok(claim)
}

impl NativeEngine {
    fn original_worker_volume_source(&self, request: &VolumeCaptureRequest) -> Result<VmJournal> {
        request.validate()?;
        let record = self.for_handle(&request.source)?;
        if request.installation != self.inner.cfg.installation_id
            || record.volume_boot.as_ref().is_none_or(|binding| {
                binding.requests != request.attachments || binding.guest.is_none()
            })
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "volume capture source does not match the original observed mount set",
            )
            .into());
        }
        Ok(record)
    }

    pub(in crate::lifecycle) fn bind_volume_capture(
        &self,
        request: &VolumeCaptureRequest,
    ) -> std::result::Result<VolumeCaptureBinding, ApiError> {
        let result: Result<_> = (|| {
            self.original_worker_volume_source(request)?;
            // Install/probe provisions this store. Binding and reconciliation
            // cannot manufacture a new store after a missing or lost intent.
            let store = self.inner.cfg.volume_snapshot_store(false)?;
            let binding = VolumeCaptureBinding {
                request: request.clone(),
                store: store.store_id(),
            };
            binding.validate()?;
            Ok(binding)
        })();
        result.map_err(known_error)
    }

    pub(in crate::lifecycle) async fn close_unstarted_volume_capture(
        &self,
        binding: VolumeCaptureBinding,
    ) -> std::result::Result<Option<VolumeCaptureRefusalReceipt>, ApiError> {
        let result: Result<_> = async {
            binding.validate()?;
            let request = &binding.request;
            let guard = self
                .vm_lock(request.source.sandbox_id)
                .await
                .try_lock_owned()
                .map_err(|_| {
                    ApiError::new(
                        ErrorCode::BackendUnavailable,
                        "original volume capture source is busy",
                    )
                })?;
            let record = self.original_worker_volume_source(request)?;
            let store = self.inner.cfg.volume_snapshot_store(false)?;
            if store.store_id() != binding.store {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "original volume snapshot store was replaced",
                )
                .into());
            }
            if record
                .volume_snapshot_hold
                .is_some_and(|hold| hold.capture == request.capture)
            {
                return Err(ApiError::new(
                    ErrorCode::InvalidState,
                    "volume snapshot has an original hold and requires reconciliation",
                )
                .into());
            }
            let source = crate::checkpoint::CaptureIdentity {
                installation: record.owner.installation_id,
                sandbox: record.owner.sandbox_id,
                source_generation: record.owner.generation,
                capture: request.capture,
                request_sha256: record.owner.request_sha256.clone(),
            };
            let source_store = record
                .volume_boot
                .as_ref()
                .ok_or_else(|| invalid("original volume boot disappeared"))?
                .store;
            tokio::task::spawn_blocking(move || {
                let _original_source = guard;
                store.close_unstarted(&binding, source, source_store)
            })
            .await?
        }
        .await;
        result.map_err(known_error)
    }

    pub(super) fn close_collected_volume_snapshot(&self, record: &VmJournal) -> Result<()> {
        let Some(hold) = record.volume_snapshot_hold else {
            return Ok(());
        };
        if record.phase != "collected" || !self.physical_absence(record)? {
            return Err(invalid(
                "volume snapshot closing requires original physical VM collection",
            )
            .into());
        }
        let store = self.inner.cfg.volume_snapshot_store(false)?;
        if store.store_id() != hold.store {
            return Err(invalid("collected volume snapshot has a different original store").into());
        }
        let mut session = store.reopen_capture(hold.capture)?;
        record.bind_volume_snapshot(session.intent())?;
        session.close_collected_source(&session.intent().source.clone())?;
        let mut settled = self.load(record.owner.sandbox_id)?;
        if settled.owner != record.owner
            || settled.phase != "collected"
            || settled.volume_snapshot_hold != Some(hold)
        {
            return Err(
                invalid("collected volume snapshot VM journal changed during closure").into(),
            );
        }
        settled.volume_snapshot_hold = None;
        atomic_json(
            &self.inner.cfg.record_path(record.owner.sandbox_id),
            &settled,
        )
    }

    pub(in crate::lifecycle) async fn volume_snapshot_capture(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
        allow_new: bool,
    ) -> std::result::Result<VolumeSnapshotStatus, ApiError> {
        let result: Result<VolumeSnapshotStatus> = async {
            capture_id(capture)?;
            let before = self.for_handle(handle)?;
            if before.volume_boot.is_none() {
                return Err(ApiError::new(
                    ErrorCode::UnsupportedCapability,
                    "original VM has no configured data volumes",
                )
                .into());
            }
            let store = self
                .inner
                .cfg
                .volume_snapshot_store(allow_new && before.volume_snapshot_hold.is_none())?;
            let hold = bound_hold(&before, &store, capture)?;
            let original = store.intent(capture)?;
            if let Some(intent) = &original {
                before.bind_volume_snapshot(intent)?;
                let status = store.inspect(capture)?;
                // Observe the VM fence after the store phase. Once this copy
                // settles it cannot acquire a new hold under the same ID.
                if status.source_released
                    && self.for_handle(handle)?.volume_snapshot_hold != Some(hold)
                {
                    return Ok(status);
                }
            } else if !allow_new {
                return Err(ApiError::new(
                    ErrorCode::NotFound,
                    "volume snapshot original reservation is absent",
                )
                .into());
            }
            let guard = match self.vm_lock(handle.sandbox_id).await.try_lock_owned() {
                Ok(guard) => guard,
                Err(_) if original.is_some() => {
                    let status = store.inspect(capture)?;
                    return Ok(projected(status, &self.for_handle(handle)?, hold));
                }
                Err(_) => {
                    return Err(ApiError::new(
                        ErrorCode::BackendUnavailable,
                        "original source operation is busy",
                    )
                    .into());
                }
            };
            let mut record = self.for_handle(handle)?;
            if record.capture_hold.is_some()
                || record.rootfs_hold.is_some()
                || record
                    .volume_snapshot_hold
                    .is_some_and(|active| active != hold)
            {
                return Err(ApiError::new(
                    ErrorCode::InvalidState,
                    "source is fenced by another capture operation",
                )
                .into());
            }
            if record.phase == "collected" && record.volume_snapshot_hold == Some(hold) {
                self.close_collected_volume_snapshot(&record)?;
                record = self.for_handle(handle)?;
                return Ok(projected(store.inspect(capture)?, &record, hold));
            }
            // The early observation above is used only for read-only busy and
            // terminal results. Reload the reservation under the actual VM lock.
            let current = store.intent(capture)?;
            let fresh = current.is_none();
            if fresh && (!allow_new || record.volume_snapshot_hold.is_some()) {
                return Err(
                    invalid("volume snapshot original reservation cannot be replaced").into(),
                );
            }
            let permit = self
                .inner
                .capture_slot
                .clone()
                .try_acquire_owned()
                .map_err(|_| {
                    ApiError::new(
                        ErrorCode::QuotaExceeded,
                        "native capture worker is reserved",
                    )
                })?;
            let session = if let Some(intent) = current {
                record.bind_volume_snapshot(&intent)?;
                store.reopen_capture(capture)?
            } else {
                self.live_agent(&record).await?;
                let machine = Machine::recover(&self.inner.cfg, record.clone())?;
                store.reserve(machine.volume_snapshot_intent(capture).await?)?
            };
            let accepted = projected(session.status()?, &record, hold);
            let actor = self.clone();
            let source = handle.clone();
            let task = tokio::task::spawn_blocking(move || {
                let _original_source = (guard, permit);
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                runtime.block_on(actor.run_volume_snapshot(&source, hold, session, fresh))
            });
            self.inner
                .capture_tasks
                .lock()
                .map_err(|_| invalid("native capture registry poisoned"))?
                .push(task);
            Ok(accepted)
        }
        .await;
        result.map_err(known_error)
    }

    async fn run_volume_snapshot(
        &self,
        handle: &RuntimeHandle,
        hold: VolumeSnapshotHold,
        mut session: VolumeSnapshotCapture,
        fresh: bool,
    ) -> Result<()> {
        let mut record = self.for_handle(handle)?;
        record.bind_volume_snapshot(session.intent())?;
        if fresh {
            match self
                .supervisor_call(&record, SupervisorOperation::VolumeSnapshotHold(hold))
                .await
            {
                Ok(ObservedState::Running) => {}
                // No freeze was dispatched. A lost hold response is recovered
                // against the original journal, never by submitting a new hold.
                result => {
                    session.abandon()?;
                    return Err(result.err().unwrap_or_else(|| {
                        invalid("original volume snapshot hold is unconfirmed").into()
                    }));
                }
            }
            record = self.for_handle(handle)?;
            if record.volume_snapshot_hold != Some(hold) {
                return Err(invalid("volume snapshot supervisor hold was not observed").into());
            }
            let timeout = Duration::from_secs(
                self.inner
                    .cfg
                    .volume_snapshots
                    .as_ref()
                    .ok_or_else(|| invalid("original volume snapshot configuration is absent"))?
                    .copy_timeout_seconds,
            );
            let machine = Machine::recover(&self.inner.cfg, record.clone())?;
            if let Err(error) = machine
                .capture_volume_snapshot(hold, &mut session, timeout)
                .await
            {
                session.abandon_after(error.to_string())?;
            }
        } else if session.status()?.phase == VolumeSnapshotPhase::Reserved {
            // A recovered reservation never replays guest capture effects.
            session.abandon()?;
        }

        if record.volume_snapshot_hold != Some(hold) {
            if session.status()?.source_released {
                return Ok(());
            }
            return Err(invalid("volume snapshot lost the original source fence").into());
        }
        if !session.status()?.source_released {
            let machine = Machine::recover(&self.inner.cfg, record)?;
            machine
                .recover_volume_snapshot_source(hold, &mut session)
                .await?;
        }
        let record = self.for_handle(handle)?;
        if self
            .supervisor_call(&record, SupervisorOperation::VolumeSnapshotRelease(hold))
            .await?
            != ObservedState::Running
            || self.for_handle(handle)?.volume_snapshot_hold.is_some()
        {
            return Err(invalid("volume snapshot source hold release is unconfirmed").into());
        }
        Ok(())
    }

    pub(in crate::lifecycle) async fn volume_snapshot_read(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
        collect: bool,
    ) -> std::result::Result<VolumeSnapshotStatus, ApiError> {
        let result: Result<VolumeSnapshotStatus> = async {
            capture_id(capture)?;
            let store = self.inner.cfg.volume_snapshot_store(false)?;
            let _source = if collect {
                Some(
                    self.vm_lock(handle.sandbox_id)
                        .await
                        .try_lock_owned()
                        .map_err(|_| {
                            ApiError::new(
                                ErrorCode::BackendUnavailable,
                                "original source operation is busy",
                            )
                        })?,
                )
            } else {
                None
            };
            let record = self.for_handle(handle)?;
            let hold = bound_hold(&record, &store, capture)?;
            let intent = store
                .intent(capture)?
                .ok_or_else(|| ApiError::new(ErrorCode::NotFound, "volume snapshot not found"))?;
            record.bind_volume_snapshot(&intent)?;
            if collect {
                if record.volume_snapshot_hold == Some(hold) {
                    return Err(ApiError::new(
                        ErrorCode::InvalidState,
                        "volume snapshot original VM hold is not released",
                    )
                    .into());
                }
                return store.collect(capture);
            }
            let status = store.inspect(capture)?;
            Ok(projected(status, &self.for_handle(handle)?, hold))
        }
        .await;
        result.map_err(known_error)
    }

    /// Inspect the same authenticated source and the complete private object
    /// set. Native thaw bookkeeping alone cannot publish a worker receipt.
    pub(in crate::lifecycle) async fn volume_snapshot_publication(
        &self,
        request: &VolumeCaptureRequest,
    ) -> std::result::Result<super::super::manager::VolumePublication, ApiError> {
        let result: Result<_> = async {
            let request_sha256 = request.fingerprint()?;
            let cfg = &self.inner.cfg;
            let record = self.original_worker_volume_source(request)?;
            let observed = self
                .volume_snapshot_read(&request.source, request.capture, false)
                .await?;
            let reference = match observed.reference {
                Some(reference)
                    if observed.phase == VolumeSnapshotPhase::Ready && observed.source_released =>
                {
                    reference
                }
                _ => {
                    return Err(ApiError::new(
                        ErrorCode::InvalidState,
                        "original volume publication and source release are not both observed",
                    )
                    .into());
                }
            };
            let store = cfg.volume_snapshot_store(false)?;
            let lease = store.read(&reference)?;
            let manifest = lease.manifest();
            record.bind_volume_snapshot(&manifest.intent)?;
            if manifest.intent.slots.len() != request.attachments.len()
                || manifest.artifacts.len() != request.attachments.len()
                || manifest
                    .intent
                    .slots
                    .iter()
                    .zip(&request.attachments)
                    .any(|(slot, original)| slot.attachment != *original)
            {
                return Err(
                    invalid("native volume publication differs from every original slot").into(),
                );
            }
            let artifacts = manifest
                .intent
                .slots
                .iter()
                .zip(&manifest.artifacts)
                .map(|(slot, artifact)| {
                    if slot.artifact != artifact.id {
                        return Err(invalid(
                            "native volume publication object does not match its slot",
                        ));
                    }
                    Ok(VolumeCaptureArtifact {
                        attachment: slot.attachment.attachment,
                        id: artifact.id,
                        sha256: artifact.sha256.clone(),
                        size_bytes: artifact.size_bytes,
                    })
                })
                .collect::<std::result::Result<Vec<_>, _>>()?;
            VolumeCaptureReady::from_provider(request, reference.clone(), artifacts.clone())?;
            Ok(super::super::manager::VolumePublication {
                request_sha256,
                reference,
                artifacts,
            })
        }
        .await;
        result.map_err(known_error)
    }

    pub(in crate::lifecycle) async fn volume_snapshot_restore(
        &self,
        source: Option<&RuntimeHandle>,
        request: VolumeRestoreRequest,
    ) -> std::result::Result<VolumeRestoreStatus, ApiError> {
        let result: Result<VolumeRestoreStatus> = async {
            let cfg = &self.inner.cfg;
            let bytes = request.validate(cfg.installation_id)?;
            let timeout = Duration::from_secs(
                cfg.volume_snapshots
                    .as_ref()
                    .ok_or_else(|| {
                        ApiError::new(
                            ErrorCode::UnsupportedCapability,
                            "native volume snapshots are not configured",
                        )
                    })?
                    .copy_timeout_seconds,
            );
            let store = cfg
                .native_volumes
                .as_ref()
                .ok_or_else(|| {
                    ApiError::new(
                        ErrorCode::UnsupportedCapability,
                        "native volume restore store is not configured",
                    )
                })?
                .open(cfg.installation_id)?;
            let permit = self
                .inner
                .capture_slot
                .clone()
                .try_acquire_owned()
                .map_err(|_| {
                    ApiError::new(
                        ErrorCode::QuotaExceeded,
                        "native capture or restore worker is reserved",
                    )
                })?;
            let snapshot = if let Some(source) = source {
                let status = self
                    .volume_snapshot_read(source, request.snapshot.capture, false)
                    .await?;
                if status.phase != VolumeSnapshotPhase::Ready
                    || !status.source_released
                    || status.reference.as_ref() != Some(&request.snapshot)
                {
                    return Err(ApiError::new(
                        ErrorCode::InvalidState,
                        "original volume snapshot or source hold is unconfirmed",
                    )
                    .into());
                }
                Some(cfg.volume_snapshot_store(false)?)
            } else {
                None
            };
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                if let Some(snapshot) = snapshot {
                    let pin = snapshot.read(&request.snapshot)?;
                    store.restore_snapshot_set(
                        &request,
                        &pin,
                        VolumeSnapshotCopyPolicy {
                            max_bytes: bytes,
                            timeout,
                        },
                    )
                } else {
                    store.reconcile_snapshot_restore(&request, timeout)
                }
            })
            .await?
        }
        .await;
        result.map_err(known_error)
    }
}
