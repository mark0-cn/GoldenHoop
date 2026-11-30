//! Translate public volume receipts into the original CSI backing and leases.
use goldenhoop_runtime::volumes::{
    MAX_MANAGED_VOLUME_BYTES, MIN_MANAGED_VOLUME_BYTES, ManagedVolumeCollected,
    ManagedVolumeProvisioned,
};
use serde_json::{Value, json};

use super::*;
use crate::{
    DurableKubeVolumes, KubernetesVolumeBacking, KubernetesVolumeIntent, KubernetesVolumeMount,
    KubernetesVolumePhase, VolumeError,
};

mod probe;

pub(super) struct VolumeAccess {
    provider: DurableKubeVolumes,
    pub(super) limits: ManagedVolumeLimits,
}

impl VolumeAccess {
    pub(super) fn new(
        provider: DurableKubeVolumes,
        limits: ManagedVolumeLimits,
    ) -> Result<Self, ApiError> {
        if !(1..=4096).contains(&limits.count)
            || !(MIN_MANAGED_VOLUME_BYTES..=u64::from(limits.count) * MAX_MANAGED_VOLUME_BYTES)
                .contains(&limits.capacity_bytes)
            || !limits.capacity_bytes.is_multiple_of(4096)
        {
            return Err(invalid("invalid Kubernetes managed volume quota"));
        }
        Ok(Self { provider, limits })
    }

    fn intent(&self, request: &ManagedVolumeRequest) -> Result<KubernetesVolumeIntent, ApiError> {
        request.validate()?;
        if request.installation != self.provider.scope().installation_id
            || request.spec.profile != KUBERNETES_GVISOR
            || request.creation == probe::CREATION
        {
            return Err(volume_conflict());
        }
        Ok(KubernetesVolumeIntent {
            installation_id: request.installation,
            volume_id: request.volume,
            generation: request.generation,
            creation: request.creation,
            capacity_bytes: request.spec.capacity_bytes,
        })
    }

    fn reference(&self, backing: &KubernetesVolumeBacking) -> Value {
        let scope = self.provider.scope();
        json!({
            "kind": "goldenhoop-kubernetes-csi-v1",
            "installation_id": scope.installation_id,
            "namespace_uid": scope.namespace_uid,
            "storage_class_uid": scope.storage_class_uid,
            "driver_uid": scope.mount_driver_uid,
            "original": backing,
        })
    }

    pub(super) async fn advance(
        &self,
        request: &ManagedVolumeRequest,
        action: ManagedVolumeAction,
    ) -> Result<ManagedVolumeObservation, ApiError> {
        use KubernetesVolumePhase as Phase;
        let intent = self.intent(request)?;
        match action {
            ManagedVolumeAction::Provision => {
                self.provider.prepare(&intent).await.map_err(volume_error)?;
            }
            ManagedVolumeAction::Reconcile => {
                if self
                    .provider
                    .original(&intent)
                    .await
                    .map_err(volume_error)?
                    .is_none()
                {
                    // An absent provider decision cannot spend the public dispatch again.
                    return Ok(ManagedVolumeObservation::Pending);
                }
            }
            ManagedVolumeAction::Collect => {
                self.provider
                    .request_collection(&intent)
                    .await
                    .map_err(volume_error)?;
            }
        }
        let row = self
            .provider
            .reconcile(&intent)
            .await
            .map_err(volume_error)?;
        if matches!(action, ManagedVolumeAction::Collect) {
            if !matches!(row.phase, Phase::Collected | Phase::Withdrawn) {
                return Ok(ManagedVolumeObservation::Pending);
            }
            let receipt = json!({
                "volume": request.volume,
                "generation": request.generation,
                "creation": request.creation,
                "state": row.phase,
                "original": row.backing.as_ref().map(|backing| self.reference(backing)),
            });
            return Ok(ManagedVolumeObservation::Collected(
                ManagedVolumeCollected::from_provider(request, receipt)?,
            ));
        }
        if row.phase == Phase::Ready && !row.stop_requested {
            let backing = row.backing.as_ref().ok_or_else(volume_unavailable)?;
            return Ok(ManagedVolumeObservation::Ready(
                ManagedVolumeProvisioned::from_provider(request, self.reference(backing))?,
            ));
        }
        Ok(ManagedVolumeObservation::Pending)
    }

    async fn projected(
        &self,
        attachment: &ManagedVolumeAttachment,
    ) -> Result<KubernetesVolumeMount, ApiError> {
        attachment.validate()?;
        let intent = self.intent(&attachment.volume)?;
        let mount = self
            .provider
            .prepare_mount(
                &intent,
                attachment.attachment,
                attachment.mount_name.clone(),
                attachment.read_only,
            )
            .await
            .map_err(volume_error)?;
        if !self.matches_mount(attachment, &mount)? {
            return Err(volume_conflict());
        }
        Ok(mount)
    }

    fn matches_mount(
        &self,
        attachment: &ManagedVolumeAttachment,
        mount: &KubernetesVolumeMount,
    ) -> Result<bool, ApiError> {
        let backing = KubernetesVolumeBacking {
            claim_uid: mount.claim_uid,
            persistent_volume: mount.persistent_volume.clone(),
            persistent_volume_uid: mount.persistent_volume_uid,
        };
        Ok(self.intent(&attachment.volume)? == mount.volume
            && attachment.attachment == mount.attachment_id
            && attachment.mount_name == mount.mount_name
            && attachment.read_only == mount.read_only
            && attachment.reference_sha256
                == ManagedVolumeAttachment::reference_fingerprint(&self.reference(&backing))?)
    }

    fn original_mount<'a>(
        &self,
        row: &'a DurableReservation,
        attachment: &ManagedVolumeAttachment,
    ) -> Result<&'a KubernetesVolumeMount, ApiError> {
        attachment.validate()?;
        if row.key.sandbox_id != attachment.target {
            return Err(volume_conflict());
        }
        let mount = row
            .volume_mounts()
            .iter()
            .find(|mount| mount.attachment_id == attachment.attachment)
            .ok_or_else(volume_conflict)?;
        if !self.matches_mount(attachment, mount)? {
            return Err(volume_conflict());
        }
        Ok(mount)
    }
}

impl KubernetesDriver {
    pub(super) fn volume_access(&self) -> Result<&VolumeAccess, ApiError> {
        self.volumes
            .as_ref()
            .ok_or_else(managed_volumes_unsupported)
    }

    pub async fn create_with_volumes(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        attachments: &[ManagedVolumeAttachment],
    ) -> Result<RuntimeHandle, ApiError> {
        self.validate_launch_request(request)?;
        let volumes = self.volume_access()?;
        if attachments.is_empty() || attachments.len() != request.volumes.len() {
            return Err(invalid(
                "complete original Kubernetes volume bindings are required",
            ));
        }
        let mut projected = Vec::with_capacity(attachments.len());
        for mount in &request.volumes {
            let attachment = attachments
                .iter()
                .find(|a| {
                    a.target == sandbox.id
                        && a.volume.volume == mount.volume_id
                        && a.mount_name == mount.mount_name
                        && a.read_only == mount.read_only
                })
                .ok_or_else(volume_conflict)?;
            projected.push(volumes.projected(attachment).await?);
        }
        Box::pin(self.launch(sandbox, request, projected)).await
    }

    pub(super) async fn observe_managed_mounts(
        &self,
        handle: &RuntimeHandle,
        attachments: &[ManagedVolumeAttachment],
    ) -> Result<Vec<ManagedVolumeAttachmentObservation>, ApiError> {
        let volumes = self.volume_access()?;
        let row = self.require_handle(handle).await?;
        if row.phase != DurablePhase::Bound
            || row.stop_requested
            || attachments.is_empty()
            || row.volume_mounts().len() != attachments.len()
        {
            return Err(volume_unavailable());
        }
        let mut seen = std::collections::BTreeSet::new();
        for attachment in attachments {
            if !seen.insert(attachment.attachment) {
                return Err(volume_conflict());
            }
            volumes.original_mount(&row, attachment)?;
        }
        let observed = self.journal.observe(row.key).await.map_err(journal_error)?;
        let (_, native) = active(&observed).ok_or_else(volume_unavailable)?;
        self.router
            .confirm_running_volume_mounts(&observed.receipt, native)
            .await
            .map_err(|_| volume_unavailable())?;
        attachments
            .iter()
            .map(|request| {
                ManagedVolumeAttachmentObservation::from_provider(
                    request,
                    false,
                    json!({
                        "attachment": request.attachment,
                        "sandbox": request.target,
                        "allocation_uid": observed.receipt.allocation_uid,
                        "pod_uid": native.pod_uid,
                        "present": true,
                    }),
                )
            })
            .collect()
    }

    pub(super) async fn confirm_managed_mount_closed(
        &self,
        attachment: &ManagedVolumeAttachment,
    ) -> Result<ManagedVolumeAttachmentObservation, ApiError> {
        attachment.validate()?;
        let volumes = self.volume_access()?;
        let key = public_key(attachment.target);
        let original = self.journal.get(key).await.map_err(journal_error)?;
        let proof = match original {
            Some(row) => {
                let mount = volumes.original_mount(&row, attachment)?;
                if !matches!(
                    row.phase,
                    DurablePhase::Acknowledged | DurablePhase::Withdrawn
                ) || !self
                    .journal
                    .native_volume_released(key, mount)
                    .await
                    .map_err(journal_error)?
                {
                    return Err(volume_unavailable());
                }
                json!({
                    "attachment": attachment.attachment,
                    "sandbox": key.sandbox_id,
                    "dispatch_withdrawn": row.phase == DurablePhase::Withdrawn,
                    "allocation_uid": row.receipt.as_ref().map(|r| &r.allocation_uid),
                    "pod_uid": row.collection.as_ref().and_then(|c| c.status.as_ref()).
                        and_then(|s| s.pod_uid.as_deref()),
                    "closed": true,
                })
            }
            None => {
                let intent = volumes.intent(&attachment.volume)?;
                let backing = volumes
                    .provider
                    .record(&intent)
                    .await
                    .map_err(volume_error)?
                    .backing
                    .ok_or_else(volume_unavailable)?;
                if attachment.reference_sha256
                    != ManagedVolumeAttachment::reference_fingerprint(&volumes.reference(&backing))?
                    || !self
                        .journal
                        .unopened_was_fenced(key)
                        .await
                        .map_err(journal_error)?
                {
                    return Err(volume_unavailable());
                }
                json!({
                    "attachment": attachment.attachment,
                    "sandbox": key.sandbox_id,
                    "dispatch_withdrawn": true,
                    "closed": true,
                })
            }
        };
        ManagedVolumeAttachmentObservation::from_provider(attachment, true, proof)
    }
}

fn volume_conflict() -> ApiError {
    ApiError::new(
        ErrorCode::Conflict,
        "original Kubernetes managed volume identity differs",
    )
}

fn volume_unavailable() -> ApiError {
    ApiError::new(
        ErrorCode::BackendUnavailable,
        "original Kubernetes managed volume observation is incomplete",
    )
}

fn volume_error(error: VolumeError) -> ApiError {
    match error {
        VolumeError::Intent => invalid("invalid Kubernetes managed volume intent"),
        VolumeError::Conflict | VolumeError::Ownership => volume_conflict(),
        _ => volume_unavailable(),
    }
}
