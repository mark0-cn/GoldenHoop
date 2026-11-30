use super::*;

pub(crate) const EXIT_ANNOTATION: &str = "goldenhoop.io/native-exit";
pub(crate) const EXIT_FINALIZER: &str = "goldenhoop.io/native-exit";
pub(crate) const EXIT_MODE: &str = "containerd-gvisor-v1";

/// Evidence for the original Pod, persisted before releasing its hold.
/// An absent exit is reserved for a positively observed unbound deleting Pod.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PodTerminationReceipt {
    #[schemars(length(min = 36, max = 36))]
    pub pod_uid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<NativePodExit>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativePodBinding {
    #[schemars(length(min = 36, max = 36))]
    pub pod_uid: String,
    #[schemars(length(max = 253))]
    pub node_name: String,
    #[schemars(length(min = 64, max = 64))]
    pub container_id: String,
    #[schemars(length(min = 64, max = 64))]
    pub runtime_id: String,
    #[schemars(length(min = 64, max = 64))]
    pub certificate_sha256: String,
}

impl NativePodBinding {
    pub(crate) fn matches(&self, uid: &str, node: &str, container_id: &str) -> bool {
        self.pod_uid == uid
            && self.node_name == node
            && self.container_id == container_id
            && [
                &self.container_id,
                &self.runtime_id,
                &self.certificate_sha256,
            ]
            .into_iter()
            .all(|id| id.len() == 64 && lower_hex(id))
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativePodExit {
    #[schemars(length(max = 253))]
    pub node_name: String,
    #[schemars(length(min = 64, max = 64))]
    pub container_id: String,
    #[schemars(range(min = 0, max = 255))]
    pub exit_code: i32,
    pub finished_at: DateTime<Utc>,
}

impl PodTerminationReceipt {
    pub(crate) fn matches(&self, uid: &str, node: Option<&str>) -> bool {
        self.pod_uid == uid
            && Uuid::parse_str(uid).is_ok_and(|id| !id.is_nil() && id.to_string() == uid)
            && match &self.exit {
                None => node.is_none(),
                Some(exit) => {
                    Some(exit.node_name.as_str()) == node
                        && dns_name(&exit.node_name)
                        && exit.container_id.len() == 64
                        && lower_hex(&exit.container_id)
                        && (0..=255).contains(&exit.exit_code)
                        && exit.finished_at.timestamp() > 0
                }
            }
    }
}

/// Build the expected observation from the API. Kubernetes refuses binding a
/// deleting Pod, so an original unbound Pod needs no native process lookup.
/// Terminal phase alone does not prove any scheduled container has exited.
pub(crate) fn terminal_receipt(
    pod: &Pod,
    recorded_node: Option<&str>,
) -> Option<PodTerminationReceipt> {
    pod.metadata.deletion_timestamp.as_ref()?;
    let uid = pod.uid()?;
    if pod.spec.as_ref()?.node_name.as_deref() != recorded_node {
        return None;
    }
    let exit = if let Some(node_name) = recorded_node {
        let status = pod.status.as_ref()?;
        if !matches!(status.phase.as_deref(), Some("Succeeded" | "Failed")) {
            return None;
        }
        let [main] = status.container_statuses.as_deref()? else {
            return None;
        };
        if main.name != CONTAINER || main.restart_count != 0 {
            return None;
        }
        let stopped = main.state.as_ref()?.terminated.as_ref()?;
        let container_id = stopped.container_id.as_deref()?;
        let started = stopped.started_at.as_ref()?.0;
        let finished = stopped.finished_at.as_ref()?.0;
        if main.container_id.as_deref() != Some(container_id)
            || started > finished
            || started.as_second() <= 0
        {
            return None;
        }
        Some(NativePodExit {
            node_name: node_name.to_owned(),
            container_id: container_id.strip_prefix("containerd://")?.to_owned(),
            exit_code: stopped.exit_code,
            finished_at: DateTime::from_timestamp(
                finished.as_second(),
                finished.subsec_nanosecond().try_into().ok()?,
            )?,
        })
    } else {
        None
    };
    let receipt = PodTerminationReceipt { pod_uid: uid, exit };
    receipt
        .matches(&receipt.pod_uid, recorded_node)
        .then_some(receipt)
}

impl Reconciler {
    #[cfg(target_os = "linux")]
    pub(crate) fn with_node_router(
        mut self,
        router: crate::NodeRouter,
    ) -> Result<Self, ReconcileError> {
        if !router.belongs_to(&self.scope) {
            return Err(ReconcileError::Ownership);
        }
        self.node_router = Some(std::sync::Arc::new(router));
        Ok(self)
    }

    pub(crate) fn has_exit_route(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.node_router.is_some()
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    pub(super) async fn record_native_binding(
        &self,
        allocations: &Api<PodAllocation>,
        allocation: &mut PodAllocation,
        pod: &Pod,
    ) -> Result<Outcome, ReconcileError> {
        #[cfg(target_os = "linux")]
        {
            let Some(router) = self.node_router.as_ref() else {
                return Ok(Outcome::BindingPending);
            };
            let mut status = allocation.status.clone().ok_or(ReconcileError::Intent)?;
            let (Some(uid), Some(node), Some(version), Some(container)) = (
                status.pod_uid.as_deref(),
                status.node_name.as_deref(),
                pod.resource_version(),
                super::execution::running_id(pod),
            ) else {
                return Ok(Outcome::BindingPending);
            };
            let identity = allocation.uid().ok_or(ReconcileError::Ownership)?;
            let receipt = router
                .bind_running(&pod.name_any(), &identity, uid, &version, container)
                .await;
            let Ok(receipt) = receipt else {
                return Ok(Outcome::BindingPending);
            };
            if !receipt.matches(uid, node, container) {
                return Err(ReconcileError::Ownership);
            }
            status.native_binding = Some(receipt);
            replace_status(allocations, allocation, status).await?;
            Ok(Outcome::Released)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (allocations, allocation, pod);
            Ok(Outcome::BindingPending)
        }
    }

    pub(super) async fn reconcile_termination(
        &self,
        allocations: &Api<PodAllocation>,
        allocation: &mut PodAllocation,
        pods: &Api<Pod>,
        pod: &Pod,
    ) -> Result<(), ReconcileError> {
        if !pod.finalizers().iter().any(|f| f == EXIT_FINALIZER) {
            return Ok(());
        }
        let mut status = allocation.status.clone().ok_or(ReconcileError::Intent)?;
        let Some(receipt) = terminal_receipt(pod, status.node_name.as_deref()) else {
            return Ok(());
        };
        let pod_version = pod
            .resource_version()
            .filter(|v| !v.is_empty())
            .ok_or(ReconcileError::Ownership)?;
        if status.pod_uid.as_deref() != Some(receipt.pod_uid.as_str()) {
            return Err(ReconcileError::Ownership);
        }
        match &status.termination {
            Some(saved) if saved != &receipt => return Err(ReconcileError::Ownership),
            Some(_) => {}
            None => {
                if receipt.exit.is_some() {
                    #[cfg(not(target_os = "linux"))]
                    return Ok(());
                    #[cfg(target_os = "linux")]
                    {
                        let Some(router) = self.node_router.as_ref() else {
                            return Ok(());
                        };
                        let identity = allocation.uid().ok_or(ReconcileError::Ownership)?;
                        if router
                            .confirm_exit(
                                &pod.name_any(),
                                &identity,
                                &pod_version,
                                &receipt,
                                status.native_binding.as_ref(),
                            )
                            .await
                            .is_err()
                        {
                            return Ok(());
                        }
                    }
                }
                status.termination = Some(receipt.clone());
                replace_status(allocations, allocation, status).await?;
            }
        }
        // Persist the proof before changing the Pod. A crash after the status
        // write may finish this conditional removal using the same receipt.
        let remaining: Vec<_> = pod
            .finalizers()
            .iter()
            .filter(|f| f.as_str() != EXIT_FINALIZER)
            .collect();
        pods.patch(
            &pod.name_any(),
            &PatchParams::default(),
            &Patch::Merge(json!({"metadata":{
                "uid": receipt.pod_uid, "resourceVersion": pod_version, "finalizers": remaining
            }})),
        )
        .await?;
        Ok(())
    }
}
