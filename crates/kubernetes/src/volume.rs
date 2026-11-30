//! Dedicated storage scope for persistent Kubernetes claims. Workload
//! attachment and node teardown are separate, and do not use these grants.
#[cfg(feature = "postgres")]
use goldenhoop_protocol::{MAX_MANAGED_VOLUME_BYTES, MIN_MANAGED_VOLUME_BYTES};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::reservation::dns_name;

mod admission;
#[cfg(feature = "postgres")]
mod journal;
#[cfg(feature = "postgres")]
mod native;
#[cfg(all(test, feature = "postgres"))]
mod tests;

pub use admission::{volume_admission, volume_writer_identity, volume_writer_rbac};
#[cfg(feature = "postgres")]
pub use journal::{
    DurableKubeVolumes, KUBERNETES_VOLUME_JOURNAL_SCHEMA, KubernetesVolumeBacking,
    KubernetesVolumePhase, KubernetesVolumeRecord,
};

const PREFIX: &str = "ghv-";
const HOLD: &str = "goldenhoop.io/volume-receipt";
const INSTALLATION: &str = "goldenhoop.io/installation";
const NAMESPACE: &str = "goldenhoop.io/volume-namespace";
const VOLUME: &str = "goldenhoop.io/volume";
const GENERATION: &str = "goldenhoop.io/volume-generation";
const CREATION: &str = "goldenhoop.io/volume-creation";
const ACCESS: &str = "ReadWriteOnce";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KubernetesVolumeScope {
    pub installation_id: Uuid,
    pub namespace: String,
    pub namespace_uid: Uuid,
    pub storage_class: String,
    pub storage_class_uid: Uuid,
    pub provisioner: String,
}

impl KubernetesVolumeScope {
    fn validate(&self) -> Result<(), VolumeError> {
        if !dns_name(&self.namespace)
            || self.namespace.contains('.')
            || self.namespace.len() > 63
            || !dns_name(&self.storage_class)
            || self.provisioner.is_empty()
            || self.provisioner.len() > 253
            || !self.provisioner.split('/').all(dns_name)
            || [
                self.installation_id,
                self.namespace_uid,
                self.storage_class_uid,
            ]
            .iter()
            .any(Uuid::is_nil)
        {
            return Err(VolumeError::Scope);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KubernetesVolumeIntent {
    pub installation_id: Uuid,
    pub volume_id: Uuid,
    pub generation: Uuid,
    pub creation: Uuid,
    pub capacity_bytes: u64,
}

impl KubernetesVolumeIntent {
    pub fn claim_name(&self) -> String {
        format!("{PREFIX}{}", self.volume_id.simple())
    }

    #[cfg(feature = "postgres")]
    fn validate(&self, scope: &KubernetesVolumeScope) -> Result<(), VolumeError> {
        let ids = [
            self.installation_id,
            self.volume_id,
            self.generation,
            self.creation,
        ];
        if self.installation_id != scope.installation_id
            || ids
                .iter()
                .enumerate()
                .any(|(i, id)| id.is_nil() || ids[..i].contains(id))
            || !(MIN_MANAGED_VOLUME_BYTES..=MAX_MANAGED_VOLUME_BYTES).contains(&self.capacity_bytes)
            || !self.capacity_bytes.is_multiple_of(4096)
        {
            return Err(VolumeError::Intent);
        }
        Ok(())
    }
}

#[derive(Debug, Error)]
pub enum VolumeError {
    #[error("the dedicated Kubernetes volume scope is invalid or has changed")]
    Scope,
    #[error("invalid Kubernetes volume intent")]
    Intent,
    #[error("the original claim, persistent volume, or reserved identity does not match")]
    Ownership,
    #[error("storage class or provisioner deletion guarantees are not confirmed")]
    Storage,
    #[error("Kubernetes admission does not enforce the managed volume boundary")]
    Admission,
    #[error("the managed volume observation or API effect exceeded its deadline")]
    Deadline,
    #[error("the persisted volume decision conflicts with this request")]
    Conflict,
    #[error("the Kubernetes volume journal requires writable PostgreSQL with fsync enabled")]
    DatabaseConfiguration,
    #[cfg(feature = "postgres")]
    #[error("the Kubernetes volume journal operation failed")]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Kube(#[from] kube::Error),
}
