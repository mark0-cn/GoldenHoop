use std::collections::BTreeSet;

use goldenhoop_protocol::{MAX_SANDBOX_VOLUMES, valid_volume_mount_name};
use k8s_openapi::api::{
    core::v1::{
        Container, PersistentVolume, PersistentVolumeClaim, PersistentVolumeClaimVolumeSource,
        PodSecurityContext, Volume, VolumeMount,
    },
    storage::v1::{CSIDriver, StorageClass},
};
use kube::{Api, Client, ResourceExt};

use crate::{ReconcileError, Scope};

use super::*;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KubernetesVolumeMount {
    pub attachment_id: Uuid,
    pub volume: KubernetesVolumeIntent,
    pub claim_uid: Uuid,
    #[schemars(length(min = 1, max = 253))]
    pub persistent_volume: String,
    pub persistent_volume_uid: Uuid,
    #[schemars(length(min = 1, max = 256))]
    pub csi_handle: String,
    #[schemars(length(min = 1, max = 48))]
    pub mount_name: String,
    pub read_only: bool,
}

impl KubernetesVolumeMount {
    pub(crate) fn workspace_path(&self) -> String {
        format!("/workspace/volumes/{}", self.mount_name)
    }
}

pub(crate) fn mount_set_valid(scope: &Scope, mounts: &[KubernetesVolumeMount]) -> bool {
    if mounts.is_empty() {
        return true;
    }
    let Some(storage) = scope.managed_volumes.as_ref() else {
        return false;
    };
    let mut originals = BTreeSet::new();
    let mut leases = BTreeSet::new();
    let mut places = BTreeSet::new();
    let mut backing = BTreeSet::new();
    mounts.len() <= MAX_SANDBOX_VOLUMES
        && mounts.iter().all(|m| {
            m.volume.validate(storage).is_ok()
                && !m.attachment_id.is_nil()
                && !m.claim_uid.is_nil()
                && !m.persistent_volume_uid.is_nil()
                && dns_name(&m.persistent_volume)
                && !m.csi_handle.is_empty()
                && m.csi_handle.len() <= 256
                && !m.csi_handle.chars().any(char::is_control)
                && valid_volume_mount_name(&m.mount_name)
                && originals.insert(m.volume.volume_id)
                && leases.insert(m.attachment_id)
                && places.insert(&m.mount_name)
                && backing.insert(&m.persistent_volume)
        })
}

pub(crate) fn project_mounts(
    workload: &mut Container,
    security: &mut PodSecurityContext,
    volumes: &mut Vec<Volume>,
    mounts: &[KubernetesVolumeMount],
) {
    if mounts.is_empty() {
        return;
    }
    security.fs_group = Some(1000);
    security.fs_group_change_policy = Some("OnRootMismatch".into());
    let projected = workload.volume_mounts.get_or_insert_with(Vec::new);
    for binding in mounts {
        let name = binding.volume.claim_name();
        // Kubernetes omits the false boolean in both fields on reads.
        let read_only = binding.read_only.then_some(true);
        volumes.push(Volume {
            name: name.clone(),
            persistent_volume_claim: Some(PersistentVolumeClaimVolumeSource {
                claim_name: name.clone(),
                read_only,
            }),
            ..Volume::default()
        });
        projected.push(VolumeMount {
            name,
            mount_path: binding.workspace_path(),
            read_only,
            ..VolumeMount::default()
        });
    }
}

pub(crate) async fn verify_mount_backings(
    client: &Client,
    scope: &Scope,
    mounts: &[KubernetesVolumeMount],
) -> Result<(), ReconcileError> {
    if mounts.is_empty() {
        return Ok(());
    }
    let cfg = scope
        .managed_volumes
        .as_ref()
        .ok_or(ReconcileError::VolumeUnverified)?;
    let cls = Api::<StorageClass>::all(client.clone())
        .get(&cfg.storage_class)
        .await?;
    if cls.uid().as_deref() != Some(cfg.storage_class_uid.to_string().as_str())
        || cls.metadata.deletion_timestamp.is_some()
        || cls.provisioner != cfg.provisioner
        || cls.reclaim_policy.as_deref() != Some("Delete")
    {
        return Err(ReconcileError::VolumeUnverified);
    }
    let driver = Api::<CSIDriver>::all(client.clone())
        .get(&cfg.provisioner)
        .await?;
    let driver_uid = cfg
        .mount_driver_uid
        .ok_or(ReconcileError::VolumeUnverified)?
        .to_string();
    if driver.uid().as_deref() != Some(driver_uid.as_str())
        || driver.metadata.deletion_timestamp.is_some()
        || driver.spec.attach_required != Some(false)
        || driver
            .spec
            .token_requests
            .as_ref()
            .is_some_and(|tokens| !tokens.is_empty())
    {
        return Err(ReconcileError::VolumeUnverified);
    }
    let claims = Api::<PersistentVolumeClaim>::namespaced(client.clone(), &scope.namespace);
    let volumes = Api::<PersistentVolume>::all(client.clone());
    for m in mounts {
        let name = m.volume.claim_name();
        let claim = claims.get(&name).await?;
        let id = m.claim_uid.to_string();
        let label_eq = |field: &str, uid: Uuid| claim.labels().get(field) == Some(&uid.to_string());
        if claim.uid().as_deref() != Some(id.as_str())
            || claim.metadata.deletion_timestamp.is_some()
            || !claim.owner_references().is_empty()
            || !claim.finalizers().iter().any(|f| f == HOLD)
            || !label_eq(INSTALLATION, scope.installation_id)
            || !label_eq(NAMESPACE, cfg.namespace_uid)
            || !label_eq(VOLUME, m.volume.volume_id)
            || !label_eq(GENERATION, m.volume.generation)
            || !label_eq(CREATION, m.volume.creation)
            || !claim.spec.as_ref().is_some_and(|s| {
                s.storage_class_name.as_deref() == Some(cfg.storage_class.as_str())
                    && s.volume_name.as_deref() == Some(m.persistent_volume.as_str())
                    && s.volume_mode.as_deref() == Some("Filesystem")
            })
            || !claim
                .status
                .as_ref()
                .is_some_and(|s| s.phase.as_deref() == Some("Bound"))
        {
            return Err(ReconcileError::VolumeUnverified);
        }
        let pv = volumes.get(&m.persistent_volume).await?;
        if pv.uid().as_deref() != Some(m.persistent_volume_uid.to_string().as_str())
            || pv.metadata.deletion_timestamp.is_some()
            || pv.annotations().get("pv.kubernetes.io/provisioned-by") != Some(&cfg.provisioner)
            || !pv
                .finalizers()
                .iter()
                .any(|f| f == "external-provisioner.volume.kubernetes.io/finalizer")
            || !pv.spec.as_ref().is_some_and(|s| {
                s.storage_class_name.as_deref() == Some(cfg.storage_class.as_str())
                    && s.volume_mode.as_deref() == Some("Filesystem")
                    && s.persistent_volume_reclaim_policy.as_deref() == Some("Delete")
                    && s.claim_ref.as_ref().is_some_and(|r| {
                        r.name.as_deref() == Some(name.as_str())
                            && r.uid.as_deref() == Some(id.as_str())
                            && r.namespace.as_deref() == Some(scope.namespace.as_str())
                    })
                    && s.csi.as_ref().is_some_and(|c| {
                        c.driver == cfg.provisioner
                            && c.volume_handle == m.csi_handle
                            && c.node_publish_secret_ref.is_none()
                            && (m.read_only || c.read_only != Some(true))
                    })
            })
        {
            return Err(ReconcileError::VolumeUnverified);
        }
    }
    Ok(())
}
