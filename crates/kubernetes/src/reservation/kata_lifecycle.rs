//! Lifecycle of the one original Pod and its witnessed Kata runtime epoch.
use crate::node_route::{KataReply, KataStep};
use chrono::{DateTime, TimeDelta};

use super::*;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct KataNodeKey {
    pub(crate) allocation: String,
    pub(crate) allocation_uid: String,
    pub(crate) version: String,
    pub(crate) generation: u64,
    pub(crate) pod_uid: Uuid,
    pub(crate) node: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct KataAgentTarget {
    pub(crate) key: KataNodeKey,
    pub(crate) binding: KataVmBinding,
    pub(crate) runtime_class: String,
    pub(crate) container_id: String,
    pub(crate) expires_at: DateTime<Utc>,
    pub(crate) submission_id: Option<Uuid>,
}

impl KataNodeKey {
    fn read(allocation: &PodAllocation) -> Option<Self> {
        let status = allocation.status.as_ref()?;
        let raw_uid = status.pod_uid.as_deref()?;
        let pod_uid = Uuid::parse_str(raw_uid).ok()?;
        if pod_uid.is_nil() || pod_uid.to_string() != raw_uid {
            return None;
        }
        Some(Self {
            allocation: allocation.name_any(),
            allocation_uid: allocation.uid().filter(|uid| !uid.is_empty())?,
            version: allocation
                .resource_version()
                .filter(|version| !version.is_empty())?,
            generation: allocation.spec.generation,
            pod_uid,
            node: status.node_name.clone().filter(|node| dns_name(node))?,
        })
    }
}

impl Reconciler {
    /// Read the operator's released supervisor identity. The node must still
    /// corroborate it with the actual CRI and VM before dispatch.
    pub(crate) async fn kata_agent_target(
        &self,
        name: &str,
        uid: Uuid,
    ) -> Result<KataAgentTarget, ReconcileError> {
        if !dns_name(name) || uid.is_nil() {
            return Err(ReconcileError::Intent);
        }
        let namespace = self.bound_namespace().await?;
        let allocation =
            Api::<PodAllocation>::namespaced(self.client.clone(), &self.scope.namespace)
                .get(name)
                .await?;
        let intent = Intent::new(&allocation, &self.scope, name)?;
        let status = allocation.status.as_ref().ok_or(ReconcileError::Intent)?;
        let key = KataNodeKey::read(&allocation).ok_or(ReconcileError::Ownership)?;
        let binding = status
            .kata_binding
            .as_ref()
            .ok_or(ReconcileError::Ownership)?;
        let container_id = status
            .kata_workload_id
            .as_deref()
            .filter(|id| native_id(id))
            .ok_or(ReconcileError::Ownership)?;
        if !allocation.spec.managed_kata()
            || !allocation.spec.supervised_agent
            || !allocation.finalizers().iter().any(|f| f == FINALIZER)
            || status.phase != AllocationPhase::Released
            || status.kata_collection.is_some()
            || status.native_binding.is_some()
            || status.termination.is_some()
            || namespace.metadata.deletion_timestamp.is_some()
            || allocation.metadata.deletion_timestamp.is_some()
            || Utc::now() >= allocation.spec.expires_at
            || key.pod_uid != uid
            || binding.vm.pod_uid != uid
            || binding.vm.installation_id != self.scope.installation_id
            || binding.vm.namespace_uid != self.scope.namespace_uid
            || binding.vm.node != key.node
            || binding.vm.pod != name
            || binding.vm.runtime_class != allocation.spec.runtime_class
            || binding.vm.runtime_class_uid != allocation.spec.runtime_class_uid
            || binding.vm.init_container_id == container_id
            || !native_id(&binding.certificate_sha256)
        {
            return Err(ReconcileError::Ownership);
        }
        self.verify_class(&allocation.spec).await?;
        let pod = Api::<Pod>::namespaced(self.client.clone(), &self.scope.namespace)
            .get(name)
            .await?;
        if intent.owned_uid(&pod)? != uid.to_string()
            || pod.metadata.deletion_timestamp.is_some()
            || pod.spec.as_ref().and_then(|spec| spec.node_name.as_deref())
                != Some(key.node.as_str())
        {
            return Err(ReconcileError::Ownership);
        }
        intent.require_released(&pod, &allocation.spec)?;
        Ok(KataAgentTarget {
            key,
            binding: binding.clone(),
            runtime_class: allocation.spec.runtime_class,
            container_id: container_id.to_owned(),
            expires_at: allocation.spec.expires_at,
            submission_id: allocation.spec.submission_id,
        })
    }

    /// The node independently reads the original allocation. An RPC request
    /// is a selector; it does not provide a VM, executable or image.
    pub(crate) async fn kata_node_target(
        &self,
        key: &KataNodeKey,
        step: KataStep,
    ) -> Result<PodAllocation, ReconcileError> {
        let namespace = self.bound_namespace().await?;
        let allocation =
            Api::<PodAllocation>::namespaced(self.client.clone(), &self.scope.namespace)
                .get(&key.allocation)
                .await?;
        let intent = Intent::new(&allocation, &self.scope, &key.allocation)?;
        let status = allocation.status.as_ref().ok_or(ReconcileError::Intent)?;
        if !allocation.spec.managed_kata()
            || !allocation.finalizers().iter().any(|f| f == FINALIZER)
            || KataNodeKey::read(&allocation).as_ref() != Some(key)
            || status.kata_collection.is_some()
            || !matches!(
                status.phase,
                AllocationPhase::Releasing | AllocationPhase::Released
            )
            || (status.kata_binding.is_none()) != (step == KataStep::Prepare)
        {
            return Err(ReconcileError::Intent);
        }
        if step != KataStep::Collect {
            let margin = if step == KataStep::Authorize { 8 } else { 0 };
            if status.phase != AllocationPhase::Releasing
                || allocation.metadata.deletion_timestamp.is_some()
                || namespace.metadata.deletion_timestamp.is_some()
                || Utc::now() + TimeDelta::seconds(margin) >= allocation.spec.expires_at
            {
                return Err(ReconcileError::Intent);
            }
            let pod = Api::<Pod>::namespaced(self.client.clone(), &self.scope.namespace)
                .get(&key.allocation)
                .await?;
            if intent.owned_uid(&pod)? != key.pod_uid.to_string()
                || pod.metadata.deletion_timestamp.is_some()
                || !pod.finalizers().iter().any(|f| f == EXIT_FINALIZER)
                || pod.spec.as_ref().and_then(|spec| spec.node_name.as_deref())
                    != Some(key.node.as_str())
            {
                return Err(ReconcileError::Ownership);
            }
            intent.require_released(&pod, &allocation.spec)?;
        }
        Ok(allocation)
    }

    pub(super) async fn reconcile_kata(
        &self,
        api: &Api<PodAllocation>,
        allocation: &mut PodAllocation,
        pods: &Api<Pod>,
        intent: &Intent,
        original: Option<&Pod>,
        namespace_deleting: bool,
    ) -> Result<Outcome, ReconcileError> {
        let mut status = allocation.status.clone().ok_or(ReconcileError::Intent)?;
        let uid = status.pod_uid.clone().ok_or(ReconcileError::Ownership)?;
        if status.native_binding.is_some() || status.termination.is_some() {
            return Err(ReconcileError::Intent);
        }
        let mut scheduled = false;
        if let Some(pod) = original {
            if intent.owned_uid(pod)? != uid {
                return Err(ReconcileError::Ownership);
            }
            scheduled = intent.require_recorded_shape(pod, &allocation.spec, status.phase)?;
            let node = pod.spec.as_ref().and_then(|spec| spec.node_name.as_deref());
            if node.is_some_and(|node| {
                !scheduled
                    || !dns_name(node)
                    || status.kata_collection == Some(KataCollection::Unbound)
            }) || status
                .node_name
                .as_deref()
                .is_some_and(|recorded| node != Some(recorded))
            {
                return Err(ReconcileError::Ownership);
            }
            if status.node_name.is_none() && node.is_some() {
                status.node_name = node.map(str::to_owned);
                replace_status(api, allocation, status.clone()).await?;
            }
        }

        let ending = allocation.metadata.deletion_timestamp.is_some()
            || Utc::now() >= allocation.spec.expires_at
            || namespace_deleting
            || original.is_none_or(|pod| pod.metadata.deletion_timestamp.is_some());
        if ending {
            if let Some(pod) = original {
                let version = pod
                    .resource_version()
                    .filter(|v| !v.is_empty())
                    .ok_or(ReconcileError::Ownership)?;
                if pod.metadata.deletion_timestamp.is_none() {
                    pods.delete(
                        &intent.name,
                        &DeleteParams {
                            preconditions: Some(Preconditions {
                                uid: Some(uid),
                                resource_version: Some(version),
                            }),
                            ..DeleteParams::default()
                        },
                    )
                    .await?;
                } else if pod.finalizers().iter().any(|f| f == EXIT_FINALIZER) {
                    if status.node_name.is_none() {
                        // The deleting Pod cannot be bound from this point on.
                        status.kata_collection = Some(KataCollection::Unbound);
                        replace_status(api, allocation, status).await?;
                    } else if !pod.status.as_ref().is_some_and(|status| {
                        matches!(status.phase.as_deref(), Some("Succeeded" | "Failed"))
                    }) {
                        return Ok(Outcome::CollectionPending);
                    }
                    // Release the API hold after kubelet acknowledges stopping
                    // the Pod. The allocation hold still fences native teardown.
                    let finalizers: Vec<_> = pod
                        .finalizers()
                        .iter()
                        .filter(|f| f.as_str() != EXIT_FINALIZER)
                        .collect();
                    pods.patch(&intent.name, &PatchParams::default(), &Patch::Merge(json!({
                        "metadata": {"uid": uid, "resourceVersion": version, "finalizers": finalizers}
                    }))).await?;
                }
                return Ok(Outcome::CollectionPending);
            }

            if status.kata_collection != Some(KataCollection::Unbound) {
                let (Some(router), Some(binding), Some(key)) = (
                    self.node_router.as_ref(),
                    status.kata_binding.as_ref(),
                    KataNodeKey::read(allocation),
                ) else {
                    // A bound or ambiguous Pod without its original VM witness
                    // cannot prove that an empty runtime belongs to that VM.
                    return Ok(Outcome::CollectionPending);
                };
                if !matches!(
                    router.kata(&key, KataStep::Collect, Some(binding)).await,
                    Ok(KataReply::Collected)
                ) {
                    return Ok(Outcome::CollectionPending);
                }
                status.kata_collection = Some(KataCollection::Native);
            }
            status.phase = AllocationPhase::Collected;
            if !status.closed(&allocation.spec) {
                return Err(ReconcileError::Ownership);
            }
            replace_status(api, allocation, status).await?;
            self.release(api, allocation).await?;
            return Ok(Outcome::ObjectCollected);
        }

        let router = self.node_router.as_ref().ok_or(ReconcileError::Isolation)?;
        let pod = original.ok_or(ReconcileError::Ownership)?;
        if !pod.finalizers().iter().any(|f| f == EXIT_FINALIZER) {
            return Err(ReconcileError::Ownership);
        }
        match status.phase {
            AllocationPhase::Recorded => {
                status.phase = AllocationPhase::Releasing;
                replace_status(api, allocation, status).await?;
                Ok(Outcome::ActivationPending)
            }
            AllocationPhase::Releasing if !scheduled => {
                self.apply_release(api, allocation, pods, pod, intent, &uid)
                    .await
            }
            AllocationPhase::Releasing => {
                let Some(key) = KataNodeKey::read(allocation) else {
                    return Ok(Outcome::ActivationPending);
                };
                if let Some(binding) = status.kata_binding.as_ref() {
                    if let Ok(KataReply::Started(container)) =
                        router.kata(&key, KataStep::Started, Some(binding)).await
                    {
                        status.kata_workload_id = Some(container);
                        status.phase = AllocationPhase::Released;
                        replace_status(api, allocation, status).await?;
                        return Ok(Outcome::Released);
                    }
                } else if let Ok(KataReply::Prepared(binding)) =
                    router.kata(&key, KataStep::Prepare, None).await
                {
                    status.kata_binding = Some((*binding).clone());
                    // Only the writer that commits the original witness may
                    // authorize. After loss or restart, read startup instead.
                    replace_status(api, allocation, status).await?;
                    let key = KataNodeKey::read(allocation).ok_or(ReconcileError::Ownership)?;
                    let _ = router.kata(&key, KataStep::Authorize, Some(&binding)).await;
                }
                Ok(Outcome::ActivationPending)
            }
            AllocationPhase::Released
                if status.kata_binding.is_some() && status.kata_workload_id.is_some() =>
            {
                Ok(Outcome::Released)
            }
            _ => Err(ReconcileError::Intent),
        }
    }
}
