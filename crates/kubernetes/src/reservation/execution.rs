use super::*;
use crate::{NodeExecError, guard::GUARD_NAME};

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ExecutionTarget {
    pub(crate) namespace: String,
    pub(crate) name: String,
    pub(crate) allocation_uid: String,
    pub(crate) pod_uid: String,
    pub(crate) container_id: String,
    pub(crate) node: String,
    pub(crate) expires_at: DateTime<Utc>,
    pub(crate) supervised_agent: bool,
    pub(crate) host_budget: Option<HostBudget>,
    pub(crate) binding: Option<NativePodBinding>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HostBudget {
    pub(crate) tasks: u32,
    pub(crate) cpu_millis: u32,
    pub(crate) memory_mib: u32,
}

impl HostBudget {
    fn of(spec: &AllocationSpec) -> Option<Self> {
        Some(Self {
            tasks: spec.host_task_limit?,
            cpu_millis: spec.cpu_millis,
            memory_mib: spec.memory_mib,
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct InventoryTarget {
    pub(crate) namespace: String,
    pub(crate) allocation: String,
    pub(crate) allocation_uid: String,
    pub(crate) pod_uid: Uuid,
    pub(crate) node: String,
    pub(crate) terminating: Option<(String, NativePodExit)>,
    pub(crate) running: Option<(String, ExecutionTarget)>,
    pub(crate) binding: Option<NativePodBinding>,
    pub(crate) volume_mounts: Vec<crate::KubernetesVolumeMount>,
}

impl Reconciler {
    /// Recover the original placement through the operator's retained status.
    /// A same-name Pod cannot supply placement after the original disappears.
    pub(crate) async fn inventory_target(
        &self,
        name: &str,
        uid: Uuid,
        after_exit: bool,
    ) -> Result<InventoryTarget, NodeExecError> {
        if uid.is_nil()
            || !name
                .strip_prefix("ghp-")
                .is_some_and(|id| id.len() == 32 && lower_hex(id))
        {
            return Err(NodeExecError::Intent);
        }
        self.bound_namespace().await?;
        let allocations =
            Api::<PodAllocation>::namespaced(self.client.clone(), &self.scope.namespace);
        let allocation = allocations
            .get_opt(name)
            .await
            .map_err(ReconcileError::from)?
            .ok_or(NodeExecError::OriginalUnavailable)?;
        let intent = Intent::new(&allocation, &self.scope, name)?;
        let uid_string = uid.to_string();
        let status = allocation
            .status
            .as_ref()
            .filter(|status| status.pod_uid.as_deref() == Some(uid_string.as_str()))
            .ok_or(NodeExecError::OriginalUnavailable)?;
        let node = status
            .node_name
            .as_deref()
            .filter(|node| dns_name(node))
            .ok_or(NodeExecError::OriginalUnavailable)?;
        if allocation.spec.isolation != Isolation::Gvisor || !allocation.spec.activate {
            return Err(NodeExecError::OriginalUnavailable);
        }
        let mut terminating = None;
        let mut running = None;
        match status.phase {
            AllocationPhase::Releasing | AllocationPhase::Released if after_exit => {
                if !allocation.finalizers().iter().any(|f| f == FINALIZER)
                    || allocation.spec.volume_mounts.is_empty()
                    || !status
                        .termination
                        .as_ref()
                        .is_some_and(|receipt| receipt.matches(&uid_string, Some(node)))
                {
                    return Err(NodeExecError::OriginalUnavailable);
                }
                let pods = Api::<Pod>::namespaced(self.client.clone(), &self.scope.namespace);
                if pods
                    .get_opt(name)
                    .await
                    .map_err(ReconcileError::from)?
                    .is_some()
                {
                    return Err(NodeExecError::OriginalUnavailable);
                }
            }
            AllocationPhase::Releasing | AllocationPhase::Released => {
                if !allocation.finalizers().iter().any(|f| f == FINALIZER) {
                    return Err(NodeExecError::OriginalUnavailable);
                }
                let pods = Api::<Pod>::namespaced(self.client.clone(), &self.scope.namespace);
                let pod = pods
                    .get_opt(name)
                    .await
                    .map_err(ReconcileError::from)?
                    .filter(|pod| has_uid(&pod.metadata, &uid_string))
                    .ok_or(NodeExecError::OriginalUnavailable)?;
                intent.owned_uid(&pod)?;
                intent.require_released(&pod, &allocation.spec)?;
                if pod.spec.as_ref().and_then(|spec| spec.node_name.as_deref()) != Some(node) {
                    return Err(NodeExecError::OriginalUnavailable);
                }
                if allocation.spec.confirm_native_exit
                    && pod.finalizers().iter().any(|f| f == EXIT_FINALIZER)
                {
                    terminating = pod
                        .resource_version()
                        .filter(|v| !v.is_empty())
                        .zip(terminal_receipt(&pod, Some(node)).and_then(|receipt| receipt.exit));
                    if status.phase == AllocationPhase::Released
                        && allocation.metadata.deletion_timestamp.is_none()
                        && pod.metadata.deletion_timestamp.is_none()
                        && Utc::now() < allocation.spec.expires_at
                    {
                        running = pod.resource_version().filter(|v| !v.is_empty()).zip(
                            running_id(&pod).map(|container_id| ExecutionTarget {
                                namespace: self.scope.namespace.clone(),
                                name: name.to_owned(),
                                allocation_uid: intent.allocation_uid.clone(),
                                pod_uid: uid_string,
                                container_id: container_id.to_owned(),
                                node: node.to_owned(),
                                expires_at: allocation.spec.expires_at,
                                supervised_agent: allocation.spec.supervised_agent,
                                host_budget: HostBudget::of(&allocation.spec),
                                binding: status.native_binding.clone(),
                            }),
                        );
                    }
                }
            }
            AllocationPhase::Collected
                if !after_exit
                    && (allocation.metadata.deletion_timestamp.is_some()
                        || Utc::now() >= allocation.spec.expires_at) => {}
            _ => return Err(NodeExecError::OriginalUnavailable),
        }
        Ok(InventoryTarget {
            namespace: self.scope.namespace.clone(),
            allocation: name.to_owned(),
            allocation_uid: intent.allocation_uid,
            pod_uid: uid,
            node: node.to_owned(),
            terminating,
            running,
            binding: status.native_binding.clone(),
            volume_mounts: allocation.spec.volume_mounts,
        })
    }

    /// A released status is only permission to inspect the original Pod.
    /// Return a native ID only after observing the guarded workload running.
    pub(crate) async fn execution_target(
        &self,
        name: &str,
        uid: &str,
    ) -> Result<ExecutionTarget, NodeExecError> {
        if !name
            .strip_prefix("ghp-")
            .is_some_and(|id| id.len() == 32 && lower_hex(id))
        {
            return Err(NodeExecError::Intent);
        }
        let namespace = self.bound_namespace().await?;
        if namespace.metadata.deletion_timestamp.is_some() {
            return Err(NodeExecError::OriginalUnavailable);
        }
        let allocations =
            Api::<PodAllocation>::namespaced(self.client.clone(), &self.scope.namespace);
        let allocation = allocations
            .get_opt(name)
            .await
            .map_err(ReconcileError::from)?
            .ok_or(NodeExecError::OriginalUnavailable)?;
        let intent = Intent::new(&allocation, &self.scope, name)?;
        if !allocation.spec.activate
            || allocation.metadata.deletion_timestamp.is_some()
            || Utc::now() >= allocation.spec.expires_at
            || !allocation.finalizers().iter().any(|f| f == FINALIZER)
            || !allocation.status.as_ref().is_some_and(|status| {
                status.phase == AllocationPhase::Released && status.pod_uid.as_deref() == Some(uid)
            })
        {
            return Err(NodeExecError::OriginalUnavailable);
        }
        self.verify_class(&allocation.spec).await?;
        let pods = Api::<Pod>::namespaced(self.client.clone(), &self.scope.namespace);
        let pod = pods
            .get_opt(name)
            .await
            .map_err(ReconcileError::from)?
            .filter(|p| has_uid(&p.metadata, uid) && p.metadata.deletion_timestamp.is_none())
            .ok_or(NodeExecError::OriginalUnavailable)?;
        intent.owned_uid(&pod)?;
        intent.require_released(&pod, &allocation.spec)?;
        let node = pod
            .spec
            .as_ref()
            .and_then(|spec| spec.node_name.as_deref())
            .filter(|name| dns_name(name))
            .ok_or(NodeExecError::OriginalUnavailable)?;
        let container_id = running_id(&pod).ok_or(NodeExecError::OriginalUnavailable)?;
        Ok(ExecutionTarget {
            namespace: self.scope.namespace.clone(),
            name: name.into(),
            allocation_uid: intent.allocation_uid,
            pod_uid: uid.into(),
            container_id: container_id.into(),
            node: node.into(),
            expires_at: allocation.spec.expires_at,
            supervised_agent: allocation.spec.supervised_agent,
            host_budget: HostBudget::of(&allocation.spec),
            binding: allocation
                .status
                .as_ref()
                .and_then(|status| status.native_binding.clone()),
        })
    }

    pub(crate) async fn agent_target(
        &self,
        name: &str,
        uid: &str,
    ) -> Result<ExecutionTarget, NodeExecError> {
        let target = self.execution_target(name, uid).await?;
        if !target.supervised_agent
            || !target
                .binding
                .as_ref()
                .is_some_and(|binding| binding.matches(uid, &target.node, &target.container_id))
        {
            return Err(NodeExecError::OriginalUnavailable);
        }
        Ok(target)
    }

    #[cfg(feature = "runtime")]
    pub(crate) async fn supervised_terminal(
        &self,
        receipt: &crate::AllocationReceipt,
        uid: Uuid,
    ) -> Result<bool, NodeExecError> {
        self.bound_namespace().await?;
        let allocations =
            Api::<PodAllocation>::namespaced(self.client.clone(), &self.scope.namespace);
        let allocation = allocations
            .get_opt(&receipt.allocation)
            .await
            .map_err(ReconcileError::from)?
            .ok_or(NodeExecError::OriginalUnavailable)?;
        let intent = Intent::new(&allocation, &self.scope, &receipt.allocation)?;
        let uid = uid.to_string();
        if intent.allocation_uid != receipt.allocation_uid
            || allocation.spec.submission_id != Some(receipt.submission_id)
            || !allocation.spec.supervised_agent
            || !allocation
                .status
                .as_ref()
                .is_some_and(|status| status.pod_uid.as_deref() == Some(uid.as_str()))
        {
            return Err(NodeExecError::OriginalUnavailable);
        }
        let pods = Api::<Pod>::namespaced(self.client.clone(), &self.scope.namespace);
        let pod = pods
            .get_opt(&receipt.allocation)
            .await
            .map_err(ReconcileError::from)?
            .filter(|pod| has_uid(&pod.metadata, &uid))
            .ok_or(NodeExecError::OriginalUnavailable)?;
        intent.owned_uid(&pod)?;
        Ok(pod
            .status
            .as_ref()
            .is_some_and(|status| matches!(status.phase.as_deref(), Some("Succeeded" | "Failed"))))
    }
}

pub(super) fn running_id(pod: &Pod) -> Option<&str> {
    let status = pod.status.as_ref()?;
    if status.phase.as_deref() != Some("Running") {
        return None;
    }
    let [guard] = status.init_container_statuses.as_deref()? else {
        return None;
    };
    if guard.name != GUARD_NAME
        || guard.restart_count != 0
        || guard.state.as_ref()?.terminated.as_ref()?.exit_code != 0
    {
        return None;
    }
    let [container] = status.container_statuses.as_deref()? else {
        return None;
    };
    if container.name != CONTAINER || container.restart_count != 0 {
        return None;
    }
    container.state.as_ref()?.running.as_ref()?;
    container
        .container_id
        .as_deref()?
        .strip_prefix("containerd://")
        .filter(|id| native_id(id))
}

pub(crate) fn native_id(value: &str) -> bool {
    value.len() == 64 && lower_hex(value)
}
