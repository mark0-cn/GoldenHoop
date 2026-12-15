use super::*;

pub(crate) const EXIT_ANNOTATION: &str = "goldenhoop.io/native-exit";
pub(crate) const EXIT_FINALIZER: &str = "goldenhoop.io/native-exit";
pub(crate) const EXIT_MODE: &str = "containerd-gvisor-v1";

/// Evidence for the original Pod, persisted before releasing its hold.
/// Scheduled workloads require an actual exit, or a separate attested
/// cancellation during initialization before a workload identity existed.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PodTerminationReceipt {
    #[schemars(length(min = 36, max = 36))]
    pub pod_uid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<NativePodExit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub init_cancelled: Option<InitCancellation>,
}

/// The kubelet has finished a deleting Pod without initializing the workload.
/// An authenticated observation of the original node also confirmed no
/// sandbox or container remained. This is deliberately not an exit code.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InitCancellation {
    #[schemars(length(max = 253))]
    pub node_name: String,
    #[schemars(range(min = 1))]
    pub observed_generation: i64,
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
            && match (&self.exit, &self.init_cancelled) {
                (None, None) => node.is_none(),
                (Some(_), Some(_)) => false,
                (None, Some(cancel)) => {
                    node == Some(cancel.node_name.as_str())
                        && dns_name(&cancel.node_name)
                        && cancel.observed_generation > 0
                }
                (Some(exit), None) => {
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

/// This is only a candidate until the trusted node has also observed
/// the original UID. A failed phase, a missing container, or a zero CRI
/// sample on its own never authorizes release.
fn init_cancellation(pod: &Pod, node: &str) -> Option<PodTerminationReceipt> {
    use crate::guard::GUARD_NAME;
    pod.metadata.deletion_timestamp.as_ref()?;
    let spec = pod.spec.as_ref()?;
    let status = pod.status.as_ref()?;
    let generation = pod.metadata.generation.filter(|n| *n > 0)?;
    if spec.node_name.as_deref() != Some(node)
        || spec.restart_policy.as_deref() != Some("Never")
        || !matches!(spec.init_containers.as_deref(),Some([guard]) if guard.name==GUARD_NAME)
        || status.observed_generation != Some(generation)
        || status.phase.as_deref() != Some("Failed")
    {
        return None;
    }
    let conditions = status.conditions.as_ref()?;
    for (kind, reason) in [
        ("Initialized", "ContainersNotInitialized"),
        ("PodReadyToStartContainers", "PodSandboxNotReady"),
    ] {
        let mut matching = conditions.iter().filter(|c| c.type_ == kind);
        let c = matching.next()?;
        if matching.next().is_some()
            || c.status != "False"
            || c.reason.as_deref() != Some(reason)
            || c.observed_generation != Some(generation)
        {
            return None;
        }
    }
    let [guard] = status.init_container_statuses.as_deref()? else {
        return None;
    };
    let [workload] = status.container_statuses.as_deref()? else {
        return None;
    };
    if guard.name != GUARD_NAME
        || guard.ready
        || guard.restart_count != 0
        || guard.state.as_ref()?.terminated.as_ref()?.exit_code == 0
        || workload.name != CONTAINER
        || workload.ready
        || workload.started != Some(false)
        || workload.restart_count != 0
        || workload.container_id.is_some()
        || !workload.image_id.is_empty()
        || workload
            .last_state
            .as_ref()
            .is_some_and(|v| v.running.is_some() || v.terminated.is_some() || v.waiting.is_some())
        || status
            .ephemeral_container_statuses
            .as_ref()
            .is_some_and(|s| !s.is_empty())
    {
        return None;
    }
    let state = workload.state.as_ref()?;
    if state.waiting.as_ref()?.reason.as_deref() != Some("PodInitializing")
        || state.running.is_some()
        || state.terminated.is_some()
    {
        return None;
    }
    let receipt = PodTerminationReceipt {
        pod_uid: pod.uid()?,
        exit: None,
        init_cancelled: Some(InitCancellation {
            node_name: node.into(),
            observed_generation: generation,
        }),
    };
    receipt
        .matches(&receipt.pod_uid, Some(node))
        .then_some(receipt)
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
    let receipt = PodTerminationReceipt {
        pod_uid: uid,
        exit,
        init_cancelled: None,
    };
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
        let candidate = terminal_receipt(pod, status.node_name.as_deref()).or_else(|| {
            let spec = &allocation.spec;
            if status.native_binding.is_some()
                || spec.isolation != Isolation::Gvisor
                || !spec.activate
                || !spec.supervised_agent
                || spec.loopback_guard_image.is_none()
                || spec.gpu_count.is_some()
                || !spec.volume_mounts.is_empty()
            {
                return None;
            }
            init_cancellation(pod, status.node_name.as_deref()?)
        });
        let Some(receipt) = candidate else {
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
                if let Some(cancel) = &receipt.init_cancelled {
                    #[cfg(not(target_os = "linux"))]
                    {
                        let _ = cancel;
                        return Ok(());
                    }
                    #[cfg(target_os = "linux")]
                    {
                        let Some(router) = self.node_router.as_ref() else {
                            return Ok(());
                        };
                        let allocation_uid = allocation.uid().ok_or(ReconcileError::Ownership)?;
                        let uid = Uuid::parse_str(&receipt.pod_uid)
                            .map_err(|_| ReconcileError::Ownership)?;
                        if router
                            .confirm_cancelled_init(
                                &pod.name_any(),
                                &allocation_uid,
                                uid,
                                &cancel.node_name,
                            )
                            .await
                            .is_err()
                        {
                            return Ok(());
                        }
                    }
                } else if receipt.exit.is_some() {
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

#[cfg(test)]
mod cancelled_tests {
    use super::*;
    fn candidate() -> serde_json::Value {
        json!({
            "metadata":{"uid":Uuid::new_v4(),"generation":3,"deletionTimestamp":"2026-12-15T09:00:00Z"},
            "spec":{"nodeName":"node-a","restartPolicy":"Never",
                "initContainers":[{"name":"goldenhoop-runtime-guard"}],"containers":[{"name":"workload"}]},
            "status":{"phase":"Failed","observedGeneration":3,
                "conditions":[
                    {"type":"Initialized","status":"False","reason":"ContainersNotInitialized","observedGeneration":3},
                    {"type":"PodReadyToStartContainers","status":"False","reason":"PodSandboxNotReady","observedGeneration":3}
                ],
                "containerStatuses":[{"name":"workload","imageID":"","image":"test","ready":false,"restartCount":0,"started":false,
                    "lastState":{},"state":{"waiting":{"reason":"PodInitializing"}}}],
                "initContainerStatuses":[{"name":"goldenhoop-runtime-guard","imageID":"","image":"guard",
                    "ready":false,"restartCount":0,"started":false,"state":{"terminated":{"exitCode":137,"reason":"ContainerStatusUnknown"}}}]
            }
        })
    }
    #[test]
    fn terminal_guard_cancellation_never_invents_an_exit_status() {
        let pod: Pod = serde_json::from_value(candidate()).unwrap();
        assert!(terminal_receipt(&pod, Some("node-a")).is_none());
        assert!(init_cancellation(&pod, "node-b").is_none());
        let proof = init_cancellation(&pod, "node-a").unwrap();
        assert!(proof.exit.is_none());
        assert!(proof.matches(&pod.uid().unwrap(), Some("node-a")));
        assert!(!proof.matches(&pod.uid().unwrap(), None));
        assert_eq!(proof.init_cancelled.unwrap().observed_generation, 3);
    }
    #[test]
    fn incomplete_stale_or_previously_started_pods_stay_held() {
        for (field, value) in [
            ("/metadata/deletionTimestamp", json!(null)),
            ("/status/phase", json!("Pending")),
            ("/status/observedGeneration", json!(2)),
            ("/status/conditions/1/observedGeneration", json!(2)),
            ("/status/conditions/0/status", json!("True")),
            ("/status/conditions/1/status", json!("Unknown")),
            ("/status/containerStatuses/0/started", json!(true)),
            ("/status/containerStatuses/0/restartCount", json!(1)),
            (
                "/status/containerStatuses/0/imageID",
                json!("image@sha256:abc"),
            ),
            (
                "/status/containerStatuses/0/lastState",
                json!({"terminated":{"exitCode":0}}),
            ),
            (
                "/status/initContainerStatuses/0/state/terminated/exitCode",
                json!(0),
            ),
            (
                "/status/containerStatuses/0/state/waiting/reason",
                json!("CrashLoopBackOff"),
            ),
        ] {
            let mut input = candidate();
            *input.pointer_mut(field).unwrap() = value;
            let pod: Pod = serde_json::from_value(input).unwrap();
            assert!(init_cancellation(&pod, "node-a").is_none(), "{field}");
        }
    }
}
