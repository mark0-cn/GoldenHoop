//! Managed volume effects use the authenticated installation manager.
use super::*;
use crate::volumes::{NativeVolumePhase, NativeVolumeStore};
use goldenhoop_runtime::volumes::{
    ManagedVolumeAction, ManagedVolumeAttachment, ManagedVolumeLimits, ManagedVolumeRequest,
    managed_volumes_unsupported,
};

#[derive(Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case", deny_unknown_fields)]
pub(in crate::lifecycle) enum VolumeReply {
    Pending,
    Ready { reference: serde_json::Value },
    Collected { receipt: serde_json::Value },
}

pub(super) fn provider_error(error: Box<dyn std::error::Error + Send + Sync>) -> ApiError {
    error
        .downcast_ref::<ApiError>()
        .cloned()
        .unwrap_or_else(|| unavailable(error))
}

impl NativeEngine {
    pub(super) fn managed_store(&self) -> Result<NativeVolumeStore> {
        self.inner
            .cfg
            .native_volumes
            .as_ref()
            .ok_or_else(managed_volumes_unsupported)?
            .open(self.inner.cfg.installation_id)
    }

    pub(in crate::lifecycle) fn managed_volume_limits(
        &self,
    ) -> std::result::Result<ManagedVolumeLimits, ApiError> {
        self.managed_store().map_err(provider_error)?;
        let policy = &self
            .inner
            .cfg
            .native_volumes
            .as_ref()
            .ok_or_else(managed_volumes_unsupported)?
            .policy;
        Ok(ManagedVolumeLimits {
            count: policy.max_volumes,
            capacity_bytes: policy.max_bytes,
        })
    }

    pub(in crate::lifecycle) async fn managed_volume(
        &self,
        request: &ManagedVolumeRequest,
        action: ManagedVolumeAction,
    ) -> std::result::Result<VolumeReply, ApiError> {
        let result: Result<VolumeReply> = async {
            let store = self.managed_store()?;
            let permit = self.inner.volume_work.clone().lock_owned().await;
            let request = request.clone();
            // The formatter's fsync callbacks and non-Send local state belong
            // to the operation, not an asynchronous manager I/O worker.
            tokio::task::spawn_blocking(move || -> Result<VolumeReply> {
                let _permit = permit;
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?
                    .block_on(async {
                        Ok(match action {
                            ManagedVolumeAction::Provision => VolumeReply::Ready {
                                reference: store.provision(&request).await?.reference().clone(),
                            },
                            ManagedVolumeAction::Reconcile => {
                                if store.reconcile(&request).await?.phase
                                    != NativeVolumePhase::Ready
                                {
                                    VolumeReply::Pending
                                } else {
                                    VolumeReply::Ready {
                                        reference: store
                                            .observe_ready(&request)?
                                            .reference()
                                            .clone(),
                                    }
                                }
                            }
                            ManagedVolumeAction::Collect => VolumeReply::Collected {
                                receipt: store.collect(&request).await?.receipt().clone(),
                            },
                        })
                    })
            })
            .await?
        }
        .await;
        result.map_err(provider_error)
    }

    pub(in crate::lifecycle) async fn observe_volume_mounts(
        &self,
        handle: &RuntimeHandle,
        attachments: &[ManagedVolumeAttachment],
    ) -> std::result::Result<Vec<serde_json::Value>, ApiError> {
        let result: Result<Vec<serde_json::Value>> =
            async {
                let _guard = self.vm_lock(handle.sandbox_id).await.lock_owned().await;
                let record = self.for_handle(handle)?;
                let binding = record
                    .volume_boot
                    .as_ref()
                    .ok_or_else(|| invalid("original VM volume plan is absent"))?;
                if binding.requests.as_slice() != attachments {
                    return Err(invalid("original VM volume attachments differ").into());
                }
                // Includes the current VMM, exact mount inventory and guest plan.
                self.live_agent(&record).await?;
                let proofs = attachments.iter().map(|attachment| -> Result<_> {
                Ok(serde_json::json!({
                    "format": 1, "store": binding.store, "sandbox": handle.sandbox_id,
                    "generation": record.owner.generation, "attachment": attachment.attachment,
                    "request_sha256": attachment.fingerprint()?, "present": true,
                }))
            }).collect::<Result<Vec<_>>>()?;
                Ok(proofs)
            }
            .await;
        result.map_err(provider_error)
    }

    pub(in crate::lifecycle) fn collect_volume_mount(
        &self,
        request: &ManagedVolumeAttachment,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        let result: Result<_> = (|| {
            let store = self.managed_store()?;
            let closed = store.close_attachment(request)?;
            if !closed.closed || closed.request != *request {
                return Err(invalid("managed attachment closure remains unconfirmed").into());
            }
            Ok(serde_json::json!({
                "format": 1, "store": store.store_id(), "sandbox": request.target,
                "attachment": request.attachment, "request_sha256": request.fingerprint()?, "closed": true,
            }))
        })();
        result.map_err(provider_error)
    }
}
