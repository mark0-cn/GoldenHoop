use std::{collections::BTreeMap, future::Future, time::Duration};

use k8s_openapi::{
    api::{
        core::v1::{
            Namespace, PersistentVolume, PersistentVolumeClaim, PersistentVolumeClaimSpec,
            VolumeResourceRequirements,
        },
        storage::v1::StorageClass,
    },
    apimachinery::pkg::api::resource::Quantity,
};
use kube::{
    Api, Client, Config, ResourceExt,
    api::{DeleteParams, ObjectMeta, Patch, PatchParams, PostParams, Preconditions},
};
use serde_json::json;
use tokio::time::timeout;

use super::{admission::*, *};

const API_BUDGET: Duration = Duration::from_secs(12);
const PROVISIONED_BY: &str = "pv.kubernetes.io/provisioned-by";
const EXTERNAL_RECLAIM: &str = "external-provisioner.volume.kubernetes.io/finalizer";

pub(super) struct NativeVolumes {
    scope: KubernetesVolumeScope,
    client: Client,
    claims: Api<PersistentVolumeClaim>,
    pvs: Api<PersistentVolume>,
}

impl NativeVolumes {
    pub(super) fn new(config: Config, scope: KubernetesVolumeScope) -> Result<Self, VolumeError> {
        scope.validate()?;
        crate::reservation::configure_kube_tls();
        if config.accept_invalid_certs || config.cluster_url.scheme_str() != Some("https") {
            return Err(VolumeError::Scope);
        }
        let client = Client::try_from(config)?;
        Ok(Self {
            claims: Api::namespaced(client.clone(), &scope.namespace),
            pvs: Api::all(client.clone()),
            scope,
            client,
        })
    }

    pub(super) fn scope(&self) -> &KubernetesVolumeScope {
        &self.scope
    }

    pub(super) async fn verify_namespace(&self) -> Result<(), VolumeError> {
        let namespaces = Api::<Namespace>::all(self.client.clone());
        let valid = api(namespaces.get_opt(&self.scope.namespace))
            .await?
            .is_some_and(|ns| {
                ns.metadata.deletion_timestamp.is_none()
                    && ns.metadata.uid.as_deref().and_then(uuid) == Some(self.scope.namespace_uid)
            });
        valid.then_some(()).ok_or(VolumeError::Scope)
    }

    async fn verify_storage_class(&self) -> Result<(), VolumeError> {
        let classes = Api::<StorageClass>::all(self.client.clone());
        let valid = api(classes.get_opt(&self.scope.storage_class))
            .await?
            .is_some_and(|c| {
                c.metadata.deletion_timestamp.is_none()
                    && c.metadata.uid.as_deref().and_then(uuid)
                        == Some(self.scope.storage_class_uid)
                    && c.provisioner == self.scope.provisioner
                    && c.reclaim_policy.as_deref() == Some("Delete")
                    && c.volume_binding_mode.as_deref() == Some("Immediate")
                    && c.allow_volume_expansion != Some(true)
            });
        valid.then_some(()).ok_or(VolumeError::Storage)
    }

    pub(super) fn claim(&self, intent: &KubernetesVolumeIntent) -> PersistentVolumeClaim {
        PersistentVolumeClaim {
            metadata: ObjectMeta {
                name: Some(intent.claim_name()),
                namespace: Some(self.scope.namespace.clone()),
                labels: Some(self.labels(intent)),
                finalizers: Some(vec![HOLD.into()]),
                ..Default::default()
            },
            spec: Some(PersistentVolumeClaimSpec {
                access_modes: Some(vec![ACCESS.into()]),
                storage_class_name: Some(self.scope.storage_class.clone()),
                volume_mode: Some("Filesystem".into()),
                resources: Some(VolumeResourceRequirements {
                    requests: Some(BTreeMap::from([(
                        "storage".into(),
                        Quantity(format!("{}Ki", intent.capacity_bytes / 1024)),
                    )])),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn labels(&self, intent: &KubernetesVolumeIntent) -> BTreeMap<String, String> {
        BTreeMap::from([
            (INSTALLATION.into(), self.scope.installation_id.to_string()),
            (NAMESPACE.into(), self.scope.namespace_uid.to_string()),
            (VOLUME.into(), intent.volume_id.to_string()),
            (GENERATION.into(), intent.generation.to_string()),
            (CREATION.into(), intent.creation.to_string()),
        ])
    }

    pub(super) async fn verify_create(
        &self,
        intent: &KubernetesVolumeIntent,
    ) -> Result<(), VolumeError> {
        self.verify_storage_class().await?;
        let check = PostParams {
            dry_run: true,
            ..Default::default()
        };
        let good = self.claim(intent);
        let admitted = api(self.claims.create(&check, &good)).await?;
        self.match_claim(intent, &admitted, false)?;
        let mut invalid = good;
        invalid.metadata.finalizers = None;
        let rejected = api(self.claims.create(&check, &invalid)).await;
        let policy = claim_policy_name(&self.scope);
        if !matches!(rejected, Err(VolumeError::Kube(kube::Error::Api(error)))
            if error.code == 403 && error.message.contains(CREATE_GUARD)
                && error.message.contains(&policy) && error.message.contains(&format!("{policy}-deny")))
        {
            return Err(VolumeError::Admission);
        }
        Ok(())
    }

    pub(super) async fn submit(&self, intent: &KubernetesVolumeIntent) -> Result<(), VolumeError> {
        // Deliberately no retry. Only the committed PostgreSQL winner can
        // send this request. Future calls recover by observing this name.
        api(self
            .claims
            .create(&PostParams::default(), &self.claim(intent)))
        .await?;
        Ok(())
    }

    pub(super) async fn observe_claim(
        &self,
        intent: &KubernetesVolumeIntent,
        committed_uid: Option<Uuid>,
        allow_release: bool,
    ) -> Result<Option<(Uuid, PersistentVolumeClaim)>, VolumeError> {
        let Some(claim) = api(self.claims.get_opt(&intent.claim_name())).await? else {
            return Ok(None);
        };
        let uid = self.match_claim(intent, &claim, allow_release)?;
        if committed_uid.is_some_and(|original| original != uid) {
            return Err(VolumeError::Ownership);
        }
        Ok(Some((uid, claim)))
    }

    fn match_claim(
        &self,
        intent: &KubernetesVolumeIntent,
        claim: &PersistentVolumeClaim,
        allow_release: bool,
    ) -> Result<Uuid, VolumeError> {
        let spec = claim.spec.as_ref().ok_or(VolumeError::Ownership)?;
        let held = claim.finalizers().iter().any(|f| f == HOLD);
        let deleting = claim.metadata.deletion_timestamp.is_some();
        if claim.metadata.namespace.as_deref() != Some(&self.scope.namespace)
            || claim.name_any() != intent.claim_name()
            || claim.labels() != &self.labels(intent)
            || !claim.owner_references().is_empty()
            || (!allow_release && deleting)
            || !(held || (allow_release && deleting && claim.finalizers().is_empty()))
            || spec.storage_class_name.as_deref() != Some(&self.scope.storage_class)
            || !exact_access(&spec.access_modes)
            || spec.volume_mode.as_deref() != Some("Filesystem")
            || spec.selector.is_some()
            || spec.data_source.is_some()
            || spec.data_source_ref.is_some()
            || spec.volume_attributes_class_name.is_some()
            || spec
                .resources
                .as_ref()
                .and_then(|r| r.requests.as_ref())
                .and_then(storage_bytes)
                != Some(intent.capacity_bytes)
        {
            return Err(VolumeError::Ownership);
        }
        claim
            .metadata
            .uid
            .as_deref()
            .and_then(uuid)
            .ok_or(VolumeError::Ownership)
    }

    pub(super) async fn observe_backing(
        &self,
        intent: &KubernetesVolumeIntent,
        uid: Uuid,
        claim: &PersistentVolumeClaim,
    ) -> Result<Option<KubernetesVolumeBacking>, VolumeError> {
        let status = claim.status.as_ref();
        if status.and_then(|s| s.phase.as_deref()) != Some("Bound") {
            return Ok(None);
        }
        if !status.is_some_and(|s| {
            exact_access(&s.access_modes)
                && s.capacity.as_ref().and_then(storage_bytes) == Some(intent.capacity_bytes)
        }) {
            return Err(VolumeError::Storage);
        }
        let name = claim
            .spec
            .as_ref()
            .and_then(|s| s.volume_name.as_deref())
            .filter(|name| dns_name(name))
            .ok_or(VolumeError::Ownership)?;
        let pv = api(self.pvs.get_opt(name))
            .await?
            .ok_or(VolumeError::Ownership)?;
        self.match_pv(intent, uid, name, &pv)?;
        if pv.metadata.deletion_timestamp.is_some()
            || pv.status.as_ref().and_then(|s| s.phase.as_deref()) != Some("Bound")
            || !has_reclaim_barrier(&self.scope, &pv)
        {
            return Err(VolumeError::Storage);
        }
        Ok(Some(KubernetesVolumeBacking {
            claim_uid: uid,
            persistent_volume: name.to_owned(),
            persistent_volume_uid: pv
                .metadata
                .uid
                .as_deref()
                .and_then(uuid)
                .ok_or(VolumeError::Ownership)?,
        }))
    }

    fn match_pv(
        &self,
        intent: &KubernetesVolumeIntent,
        pvc_uid: Uuid,
        name: &str,
        pv: &PersistentVolume,
    ) -> Result<(), VolumeError> {
        let spec = pv.spec.as_ref().ok_or(VolumeError::Ownership)?;
        let correct_claim = spec.claim_ref.as_ref().is_some_and(|r| {
            r.namespace.as_deref() == Some(&self.scope.namespace)
                && r.name.as_deref() == Some(&intent.claim_name())
                && r.uid.as_deref().and_then(uuid) == Some(pvc_uid)
        });
        if pv.name_any() != name
            || !correct_claim
            || spec.storage_class_name.as_deref() != Some(&self.scope.storage_class)
            || spec.persistent_volume_reclaim_policy.as_deref() != Some("Delete")
            || spec.volume_mode.as_deref() != Some("Filesystem")
            || !exact_access(&spec.access_modes)
            || spec.capacity.as_ref().and_then(storage_bytes) != Some(intent.capacity_bytes)
            || pv.annotations().get(PROVISIONED_BY) != Some(&self.scope.provisioner)
        {
            return Err(VolumeError::Ownership);
        }
        Ok(())
    }

    pub(super) async fn verify_ready(
        &self,
        intent: &KubernetesVolumeIntent,
        original: &KubernetesVolumeBacking,
    ) -> Result<(), VolumeError> {
        self.verify_storage_class().await?;
        let Some((uid, claim)) = self
            .observe_claim(intent, Some(original.claim_uid), false)
            .await?
        else {
            return Err(VolumeError::Ownership);
        };
        if self.observe_backing(intent, uid, &claim).await?.as_ref() != Some(original) {
            return Err(VolumeError::Ownership);
        }
        Ok(())
    }

    pub(super) async fn csi_handle(
        &self,
        intent: &KubernetesVolumeIntent,
        original: &KubernetesVolumeBacking,
    ) -> Result<String, VolumeError> {
        let pv = api(self.pvs.get(&original.persistent_volume)).await?;
        self.match_pv(intent, original.claim_uid, &original.persistent_volume, &pv)?;
        if pv.metadata.uid.as_deref().and_then(uuid) != Some(original.persistent_volume_uid) {
            return Err(VolumeError::Ownership);
        }
        pv.spec
            .and_then(|s| s.csi)
            .map(|s| s.volume_handle)
            .filter(|handle| {
                !handle.is_empty() && handle.len() <= 256 && !handle.chars().any(char::is_control)
            })
            .ok_or(VolumeError::Storage)
    }

    /// A storage-controller-owned PV must leave after its exact original PVC.
    /// RBAC grants this service no ability to delete a PV or skip reclamation.
    pub(super) async fn collect(
        &self,
        intent: &KubernetesVolumeIntent,
        original: &KubernetesVolumeBacking,
    ) -> Result<bool, VolumeError> {
        let claim = self
            .observe_claim(intent, Some(original.claim_uid), true)
            .await?;
        let pv = api(self.pvs.get_opt(&original.persistent_volume)).await?;
        if let Some(pv) = &pv {
            self.match_pv(intent, original.claim_uid, &original.persistent_volume, pv)?;
            if pv.metadata.uid.as_deref().and_then(uuid) != Some(original.persistent_volume_uid) {
                return Err(VolumeError::Ownership);
            }
        }
        if let Some((_, claim)) = claim {
            let observed_pv = claim.spec.as_ref().and_then(|s| s.volume_name.as_deref());
            if observed_pv != Some(&original.persistent_volume) {
                return Err(VolumeError::Ownership);
            }
            if pv.is_none() {
                // Kubernetes can finish storage cleanup between the two reads
                // after we have released our hold. Require a fresh pair.
                if claim.metadata.deletion_timestamp.is_some() && claim.finalizers().is_empty() {
                    return Ok(false);
                }
                return Err(VolumeError::Ownership);
            }
            let version = claim.resource_version().ok_or(VolumeError::Ownership)?;
            if claim.metadata.deletion_timestamp.is_none() {
                if !pv
                    .as_ref()
                    .is_some_and(|pv| has_reclaim_barrier(&self.scope, pv))
                {
                    return Err(VolumeError::Storage);
                }
                let params = DeleteParams {
                    preconditions: Some(Preconditions {
                        uid: Some(original.claim_uid.to_string()),
                        resource_version: Some(version),
                    }),
                    ..Default::default()
                };
                pending_write(api(self.claims.delete(&intent.claim_name(), &params)).await)?;
            } else if matches!(claim.finalizers(), [only] if only == HOLD) {
                let patch = json!({"metadata":{"uid":original.claim_uid,
                    "resourceVersion":version,"finalizers":[]}});
                pending_write(
                    api(self.claims.patch(
                        &intent.claim_name(),
                        &PatchParams::default(),
                        &Patch::Merge(patch),
                    ))
                    .await,
                )?;
            }
            return Ok(false);
        }
        Ok(pv.is_none())
    }
}

fn has_reclaim_barrier(scope: &KubernetesVolumeScope, pv: &PersistentVolume) -> bool {
    pv.spec.as_ref().is_some_and(|spec| {
        spec.csi
            .as_ref()
            .is_some_and(|csi| csi.driver == scope.provisioner)
            && pv.finalizers().iter().any(|f| f == EXTERNAL_RECLAIM)
    })
}

fn exact_access(access: &Option<Vec<String>>) -> bool {
    matches!(access.as_deref(), Some([mode]) if mode == ACCESS)
}

fn storage_bytes(requests: &BTreeMap<String, Quantity>) -> Option<u64> {
    if requests.len() != 1 {
        return None;
    }
    let storage = &requests.get("storage")?.0;
    for (unit, multiplier) in [("Ki", 1 << 10), ("Mi", 1 << 20), ("Gi", 1 << 30)] {
        if let Some(rest) = storage.strip_suffix(unit) {
            return rest.parse::<u64>().ok()?.checked_mul(multiplier);
        }
    }
    storage.parse().ok()
}

fn uuid(raw: &str) -> Option<Uuid> {
    Uuid::parse_str(raw)
        .ok()
        .filter(|uid| !uid.is_nil() && uid.to_string() == raw)
}

async fn api<T>(call: impl Future<Output = Result<T, kube::Error>>) -> Result<T, VolumeError> {
    timeout(API_BUDGET, call)
        .await
        .map_err(|_| VolumeError::Deadline)?
        .map_err(Into::into)
}

fn pending_write<T>(result: Result<T, VolumeError>) -> Result<(), VolumeError> {
    match result {
        Ok(_) => Ok(()),
        Err(VolumeError::Kube(kube::Error::Api(error))) if matches!(error.code, 404 | 409) => {
            Ok(())
        }
        Err(error) => Err(error),
    }
}
