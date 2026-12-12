//! Validate publication and restore receipts for managed volumes.
use super::*;

impl FirecrackerDriver {
    pub(in crate::lifecycle) async fn volume_provider_rpc(
        &self,
        call: DriverCall,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        self.call(call).await
    }

    pub async fn volume_snapshot_capture(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
        allow_new: bool,
    ) -> std::result::Result<crate::volumes::snapshot::VolumeSnapshotStatus, ApiError> {
        let handle = handle.clone();
        self.call(if allow_new {
            DriverCall::VolumeSnapshotCapture { handle, capture }
        } else {
            DriverCall::VolumeSnapshotReconcile { handle, capture }
        })
        .await
    }

    pub async fn volume_snapshot_read(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
        collect: bool,
    ) -> std::result::Result<crate::volumes::snapshot::VolumeSnapshotStatus, ApiError> {
        let handle = handle.clone();
        self.call(if collect {
            DriverCall::VolumeSnapshotCollect { handle, capture }
        } else {
            DriverCall::VolumeSnapshotInspect { handle, capture }
        })
        .await
    }
    pub async fn volume_snapshot_restore(
        &self,
        source: Option<RuntimeHandle>,
        request: crate::volumes::snapshot::VolumeRestoreRequest,
    ) -> std::result::Result<crate::volumes::snapshot::VolumeRestoreStatus, ApiError> {
        self.call(match source {
            Some(handle) => DriverCall::VolumeSnapshotRestore { handle, request },
            None => DriverCall::VolumeSnapshotRestoreReconcile { request },
        })
        .await
    }

    pub(in crate::lifecycle) async fn volume_snapshot_publication(
        &self,
        request: &VolumeCaptureRequest,
        expected_store: Option<Uuid>,
    ) -> std::result::Result<VolumePublication, ApiError> {
        let request_sha256 = request.fingerprint()?;
        if request.installation != self.cfg.installation_id {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "volume capture installation differs",
            ));
        }
        let value: VolumePublication = self
            .call(DriverCall::VolumeSnapshotPublication {
                request: request.clone(),
                expected_store,
            })
            .await?;
        if value.request_sha256 != request_sha256
            || value.store.is_nil()
            || expected_store.is_some_and(|store| store != value.store)
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "native volume publication request differs",
            ));
        }
        Ok(value)
    }

    pub async fn inspect_volume_capture_ready(
        &self,
        binding: &VolumeCaptureBinding,
    ) -> std::result::Result<VolumeCaptureReady, ApiError> {
        binding.validate()?;
        let value = self
            .volume_snapshot_publication(&binding.request, Some(binding.store))
            .await?;
        VolumeCaptureReady::from_provider(binding, value.reference, value.artifacts, value.runtime)
    }

    pub async fn bind_volume_capture(
        &self,
        request: &VolumeCaptureRequest,
    ) -> std::result::Result<VolumeCaptureBinding, ApiError> {
        request.validate()?;
        let binding: VolumeCaptureBinding = self
            .call(DriverCall::VolumeSnapshotBind {
                request: request.clone(),
            })
            .await?;
        binding.validate()?;
        if binding.request != *request || request.installation != self.cfg.installation_id {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "native volume capture binding differs",
            ));
        }
        Ok(binding)
    }

    pub async fn close_unstarted_volume_capture(
        &self,
        binding: &VolumeCaptureBinding,
    ) -> std::result::Result<Option<VolumeCaptureRefusalReceipt>, ApiError> {
        binding.validate()?;
        let receipt: Option<VolumeCaptureRefusalReceipt> = self
            .call(DriverCall::VolumeSnapshotCloseUnstarted {
                binding: binding.clone(),
            })
            .await?;
        if let Some(receipt) = &receipt {
            receipt.validate_for(binding)?;
        }
        Ok(receipt)
    }

    pub(in crate::lifecycle) async fn volume_snapshot_drive(
        &self,
        binding: &VolumeCaptureBinding,
        action: VolumeCaptureAction,
    ) -> std::result::Result<VolumeDrive, ApiError> {
        binding.validate()?;
        let progress: VolumeDrive = self
            .call(DriverCall::VolumeSnapshotDrive {
                binding: binding.clone(),
                action,
            })
            .await?;
        if progress.store != binding.store
            || progress.request_sha256 != binding.request.fingerprint()?
            || binding.request.installation != self.cfg.installation_id
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "native volume progress differs from its original dispatch",
            ));
        }
        match &progress.outcome {
            VolumeDriveOutcome::Status(status) if status.capture == binding.request.capture => {}
            VolumeDriveOutcome::Refused(receipt) if action == VolumeCaptureAction::Reconcile => {
                receipt.validate_for(binding)?;
            }
            _ => {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "native volume progress differs from its original operation",
                ));
            }
        }
        Ok(progress)
    }

    pub async fn advance_volume_capture(
        &self,
        binding: &VolumeCaptureBinding,
        action: VolumeCaptureAction,
    ) -> std::result::Result<VolumeCaptureObservation, ApiError> {
        use VolumeCaptureState as State;
        use VolumeSnapshotPhase as Phase;
        let progress = self.volume_snapshot_drive(binding, action).await?;
        let state = match progress.outcome {
            VolumeDriveOutcome::Refused(receipt) => State::Refused(receipt),
            VolumeDriveOutcome::Status(status) => match status.phase {
                Phase::Ready if status.source_released && status.reference.is_some() => {
                    let ready = self.inspect_volume_capture_ready(binding).await?;
                    if status.reference.as_ref() != Some(ready.reference()) {
                        return Err(ApiError::new(
                            ErrorCode::Conflict,
                            "original volume publication changed during inspection",
                        ));
                    }
                    State::Ready(ready)
                }
                Phase::Collected if status.source_released && status.reference.is_none() => {
                    State::Collected
                }
                Phase::Ready | Phase::Collected => {
                    return Err(ApiError::new(
                        ErrorCode::Conflict,
                        "native volume progress lacks its release or publication proof",
                    ));
                }
                Phase::Failed | Phase::Collecting => State::Failed {
                    source_released: status.source_released,
                },
                Phase::Reserved | Phase::Capturing | Phase::Publishing | Phase::Captured => {
                    State::Pending
                }
            },
        };
        VolumeCaptureObservation::from_provider(binding, state)
    }

    pub async fn bind_volume_restore(
        &self,
        capture: &VolumeCaptureBinding,
        reference: &VolumeSnapshotReference,
    ) -> std::result::Result<VolumeRestoreSource, ApiError> {
        let value: VolumeRestoreSource = self
            .call(DriverCall::VolumeRestoreBind {
                capture: capture.clone(),
                reference: reference.clone(),
            })
            .await?;
        value.validate()?;
        if value.capture != *capture
            || value.reference != *reference
            || reference.installation != self.cfg.installation_id
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "native volume restore admission differs",
            ));
        }
        Ok(value)
    }

    pub(in crate::lifecycle) async fn volume_restore_drive(
        &self,
        binding: &VolumeRestoreBinding,
        action: VolumeRestoreAction,
    ) -> std::result::Result<VolumeRestoreDrive, ApiError> {
        let hash = binding.fingerprint()?;
        let drive: VolumeRestoreDrive = self
            .call(DriverCall::VolumeRestoreDrive {
                binding: Box::new(binding.clone()),
                action,
            })
            .await?;
        if drive.binding_sha256 != hash
            || binding.source.reference.installation != self.cfg.installation_id
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "native restore observation differs from dispatch",
            ));
        }
        Ok(drive)
    }

    pub async fn advance_volume_restore(
        &self,
        binding: &VolumeRestoreBinding,
        action: VolumeRestoreAction,
    ) -> std::result::Result<VolumeRestoreObservation, ApiError> {
        use goldenhoop_runtime::volumes::{ManagedVolumeCollected, ManagedVolumeProvisioned};
        let wrong = || {
            ApiError::new(
                ErrorCode::Conflict,
                "native restore observation crosses its original group",
            )
        };
        match self.volume_restore_drive(binding, action).await?.outcome {
            BoundVolumeRestoreOutcome::Pending => Ok(VolumeRestoreObservation::Pending),
            BoundVolumeRestoreOutcome::Refused { receipt }
                if action == VolumeRestoreAction::Reconcile =>
            {
                receipt.validate_for(binding)?;
                Ok(VolumeRestoreObservation::Refused(receipt))
            }
            BoundVolumeRestoreOutcome::Imported { references } => {
                if references.len() != binding.slots.len() {
                    return Err(wrong());
                }
                let proofs = references
                    .iter()
                    .zip(&binding.slots)
                    .enumerate()
                    .map(|(index, (reference, slot))| {
                        reference.validate_for(&slot.volume)?;
                        if !reference.matches_restore(binding, index) {
                            return Err(wrong());
                        }
                        ManagedVolumeProvisioned::from_provider(&slot.volume, reference.value()?)
                    })
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                Ok(VolumeRestoreObservation::Imported(
                    VolumeRestoreImported::from_provider(binding, proofs)?,
                ))
            }
            BoundVolumeRestoreOutcome::Retired { receipts } => {
                if receipts.len() != binding.slots.len() {
                    return Err(wrong());
                }
                let proofs = receipts
                    .into_iter()
                    .zip(&binding.slots)
                    .map(|(receipt, slot)| {
                        if receipt["format"] != 1
                            || receipt["store"] != binding.source.destination.to_string()
                            || receipt["restore"] != binding.restore.to_string()
                            || receipt["volume"] != slot.volume.volume.to_string()
                            || receipt["generation"] != slot.volume.generation.to_string()
                            || receipt["backing_absent"] != true
                            || receipt["all_native_leases_closed"] != true
                        {
                            return Err(wrong());
                        }
                        ManagedVolumeCollected::from_provider(&slot.volume, receipt)
                    })
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                Ok(VolumeRestoreObservation::Retired(
                    VolumeRestoreRetired::from_provider(binding, proofs)?,
                ))
            }
            _ => Err(wrong()),
        }
    }
}

#[async_trait]
impl ManagedVolumeOps for FirecrackerDriver {
    async fn managed_volume_limits(
        &self,
    ) -> std::result::Result<goldenhoop_runtime::volumes::ManagedVolumeLimits, ApiError> {
        self.call(DriverCall::ManagedVolumeLimits).await
    }
    async fn managed_volume(
        &self,
        request: &goldenhoop_runtime::volumes::ManagedVolumeRequest,
        action: goldenhoop_runtime::volumes::ManagedVolumeAction,
    ) -> std::result::Result<goldenhoop_runtime::volumes::ManagedVolumeObservation, ApiError> {
        use crate::lifecycle::driver::managed_volumes::VolumeReply as R;
        use goldenhoop_runtime::volumes::{
            ManagedVolumeAction as A, ManagedVolumeCollected, ManagedVolumeObservation as O,
            ManagedVolumeProvisioned,
        };
        request.validate()?;
        let reply: R = self
            .call(DriverCall::ManagedVolume {
                request: request.clone(),
                action,
            })
            .await?;
        match (action, reply) {
            (A::Reconcile, R::Pending) => Ok(O::Pending),
            (A::Provision | A::Reconcile, R::Ready { reference }) => {
                let native: crate::volumes::NativeVolumeReference =
                    serde_json::from_value(reference.clone())
                        .map_err(|error| unconfirmed("managed_volume_reference", error))?;
                native.validate_for(request)?;
                Ok(O::Ready(ManagedVolumeProvisioned::from_provider(
                    request, reference,
                )?))
            }
            (A::Collect, R::Collected { receipt })
                if receipt["volume"] == request.volume.to_string()
                    && receipt["generation"] == request.generation.to_string()
                    && receipt["backing_absent"] == true
                    && receipt["all_native_leases_closed"] == true =>
            {
                Ok(O::Collected(ManagedVolumeCollected::from_provider(
                    request, receipt,
                )?))
            }
            _ => Err(unavailable()),
        }
    }
    async fn observe_volume_mounts(
        &self,
        handle: &RuntimeHandle,
        attachments: &[goldenhoop_runtime::volumes::ManagedVolumeAttachment],
    ) -> std::result::Result<
        Vec<goldenhoop_runtime::volumes::ManagedVolumeAttachmentObservation>,
        ApiError,
    > {
        use goldenhoop_runtime::volumes::ManagedVolumeAttachmentObservation;
        let receipts: Vec<serde_json::Value> = self
            .call(DriverCall::ObserveVolumeMounts {
                handle: handle.clone(),
                attachments: attachments.to_vec(),
            })
            .await?;
        if receipts.len() != attachments.len() {
            return Err(unavailable());
        }
        attachments
            .iter()
            .zip(receipts)
            .map(|(attachment, receipt)| {
                if receipt["attachment"] != attachment.attachment.to_string()
                    || receipt["sandbox"] != handle.sandbox_id.to_string()
                    || receipt["request_sha256"] != attachment.fingerprint()?
                    || receipt["present"] != true
                {
                    return Err(unavailable());
                }
                ManagedVolumeAttachmentObservation::from_provider(attachment, false, receipt)
            })
            .collect()
    }
    async fn collect_volume_mount(
        &self,
        attachment: &goldenhoop_runtime::volumes::ManagedVolumeAttachment,
    ) -> std::result::Result<
        goldenhoop_runtime::volumes::ManagedVolumeAttachmentObservation,
        ApiError,
    > {
        let receipt: serde_json::Value = self
            .call(DriverCall::CollectVolumeMount {
                attachment: attachment.clone(),
            })
            .await?;
        if receipt["attachment"] != attachment.attachment.to_string()
            || receipt["sandbox"] != attachment.target.to_string()
            || receipt["request_sha256"] != attachment.fingerprint()?
            || receipt["closed"] != true
        {
            return Err(unavailable());
        }
        goldenhoop_runtime::volumes::ManagedVolumeAttachmentObservation::from_provider(
            attachment, true, receipt,
        )
    }
}
