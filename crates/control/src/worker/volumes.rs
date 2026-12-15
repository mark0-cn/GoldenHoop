//! Durable intent dispatch, provider observation and public volume projection.
use super::*;
use goldenhoop_runtime::volumes::{
    ManagedVolumeAction, ManagedVolumeAttachment, ManagedVolumeObservation, ManagedVolumeSpec,
};
use goldenhoop_store::ManagedVolumeQuota;

pub(super) async fn create(
    State(worker): State<Arc<Worker>>,
    ApiJson(call): ApiJson<crate::InternalVolumeCall>,
) -> Result<Json<Volume>, HttpError> {
    Ok(Json(
        worker
            .admit_volume(call.request, &call.idempotency_key)
            .await?,
    ))
}

impl Worker {
    pub(super) async fn start_workload(
        &self,
        stored: &StoredSandbox,
        driver: &dyn WorkerDriver,
        mounts: Vec<ManagedVolumeAttachment>,
    ) -> Result<RuntimeHandle, ApiError> {
        let request = self.runtime_request(stored)?;
        if request.volumes.is_empty() {
            if !mounts.is_empty() {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "unexpected native volume boot bindings",
                ));
            }
            return driver
                .create_workload(&self.store, &self.artifacts, &stored.sandbox, &request)
                .await;
        }
        driver
            .create_workload_with_volumes(
                &self.store,
                &self.artifacts,
                &stored.sandbox,
                &request,
                mounts,
            )
            .await
    }

    pub(super) async fn start_volume_bindings(
        &self,
        stored: &StoredSandbox,
    ) -> Result<Vec<ManagedVolumeAttachment>, ApiError> {
        if stored.request.volumes.is_empty() {
            Ok(Vec::new())
        } else {
            self.store
                .begin_sandbox_volume_boot(stored.sandbox.id)
                .await
        }
    }

    pub(super) async fn verify_workload_mounts(
        &self,
        stored: &StoredSandbox,
        driver: &dyn WorkerDriver,
    ) -> Result<(), ApiError> {
        if stored.request.volumes.is_empty() || stored.ever_running {
            return Ok(());
        }
        let handle = stored.handle.as_ref().ok_or_else(|| {
            ApiError::new(
                ErrorCode::BackendUnavailable,
                "original volume workload handle is absent",
            )
        })?;
        let attachments = self
            .store
            .sandbox_volume_attachments(stored.sandbox.id)
            .await?;
        if attachments.len() != stored.request.volumes.len()
            || attachments.iter().any(|v| !v.dispatched || v.closed)
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "original volume workload is not completely bound",
            ));
        }
        let original = attachments
            .into_iter()
            .map(|v| v.request)
            .collect::<Vec<_>>();
        let proofs = driver
            .operations()
            .managed_volumes()?
            .observe_volume_mounts(handle, &original)
            .await?;
        self.store
            .acknowledge_sandbox_volume_boot(stored.sandbox.id, &stored.request, &proofs)
            .await
    }

    pub(super) async fn close_workload_mounts(
        &self,
        stored: &StoredSandbox,
        driver: &dyn WorkerDriver,
    ) -> Result<(), ApiError> {
        if !stored.request.volumes.is_empty() {
            for attachment in self
                .store
                .close_sandbox_volume_mounts(stored.sandbox.id)
                .await?
            {
                let proof = driver
                    .operations()
                    .managed_volumes()?
                    .collect_volume_mount(&attachment)
                    .await?;
                self.store
                    .managed_volume_attachment_collected(attachment.attachment, &proof)
                    .await?;
            }
        }
        Ok(())
    }

    async fn admit_volume(&self, request: CreateVolume, key: &str) -> Result<Volume, ApiError> {
        let spec = ManagedVolumeSpec::from(request);
        if let Some(previous) = self.store.prior_managed_volume(&spec, key).await? {
            return Ok(previous.public());
        }
        let profile = self
            .registration
            .profiles
            .iter()
            .find(|p| p.id == spec.profile)
            .ok_or_else(goldenhoop_runtime::volumes::managed_volumes_unsupported)?;
        require_capability(profile, Capability::ManagedVolumes)?;
        if profile.availability != Availability::Available {
            return Err(ApiError::new(
                ErrorCode::BackendUnavailable,
                "managed volume profile is unavailable",
            ));
        }
        let provider = self
            .drivers
            .get(&spec.profile)
            .ok_or_else(goldenhoop_runtime::volumes::managed_volumes_unsupported)?;
        let limit = provider
            .operations()
            .managed_volumes()?
            .managed_volume_limits()
            .await?;
        Ok(self
            .store
            .create_managed_volume(
                &spec,
                ManagedVolumeQuota {
                    count: limit.count,
                    capacity_bytes: limit.capacity_bytes,
                },
                key,
            )
            .await?
            .public())
    }

    pub(super) async fn schedule_volume_work(
        self: &Arc<Self>,
        tasks: &mut JoinSet<()>,
        slots: &Arc<Semaphore>,
        cursor: &mut Option<Uuid>,
    ) -> Result<(), ApiError> {
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            return Ok(());
        };
        let Some(id) = self.store.next_managed_volume_work(*cursor).await? else {
            *cursor = None;
            return Ok(());
        };
        *cursor = Some(id);
        let Ok(guard) = self.lock(id).await.try_lock_owned() else {
            return Ok(());
        };
        let worker = self.clone();
        tasks.spawn(async move {
            let _original = (permit, guard);
            if let Err(error) = worker.reconcile_volume(id).await {
                report("volume_reconciliation_unconfirmed", &error);
            }
        });
        Ok(())
    }

    async fn reconcile_volume(&self, id: Uuid) -> Result<(), ApiError> {
        let stored = self.store.managed_volume(id).await?;
        if !self
            .store
            .worker_role()
            .accepts(&stored.request.spec.profile)
            || !stored.reserved
            || stored.phase == VolumeState::Ready
        {
            return Ok(());
        }
        let provider = self
            .drivers
            .get(&stored.request.spec.profile)
            .ok_or_else(goldenhoop_runtime::volumes::managed_volumes_unsupported)?;
        let provider = provider.operations().managed_volumes()?;
        if stored.delete_requested {
            let request = if stored.delete_dispatched {
                stored.request
            } else if let Some(original) = self.store.begin_managed_volume_collection(id).await? {
                original
            } else {
                return Ok(());
            };
            return match provider
                .managed_volume(&request, ManagedVolumeAction::Collect)
                .await?
            {
                ManagedVolumeObservation::Collected(receipt) => {
                    self.store.managed_volume_collected(id, &receipt).await
                }
                _ => Err(ApiError::new(
                    ErrorCode::BackendUnavailable,
                    "original volume collection is unconfirmed",
                )),
            };
        }
        let (request, action) = if stored.dispatched {
            (stored.request, ManagedVolumeAction::Reconcile)
        } else if let Some(original) = self.store.begin_managed_volume_creation(id).await? {
            (original, ManagedVolumeAction::Provision)
        } else {
            return Ok(());
        };
        match provider.managed_volume(&request, action).await {
            Ok(ManagedVolumeObservation::Ready(receipt)) => {
                self.store.managed_volume_ready(id, &receipt).await
            }
            Ok(ManagedVolumeObservation::Pending) => self.store.managed_volume_unknown(id).await,
            Ok(ManagedVolumeObservation::Collected(_)) => Err(ApiError::new(
                ErrorCode::BackendUnavailable,
                "unexpected volume closure observation",
            )),
            Err(error) => {
                self.store.managed_volume_unknown(id).await?;
                Err(error)
            }
        }
    }
}
