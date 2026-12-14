//! A Kubernetes scheduling receipt for a host-managed Firecracker VM.
//! A reservation Pod holds scheduler capacity; it never runs the guest.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use k8s_openapi::{
    api::core::v1::{
        Affinity, Container, Namespace, Node, NodeAffinity, NodeSelector, NodeSelectorRequirement,
        NodeSelectorTerm, Pod, PodSecurityContext, PodSpec, ResourceRequirements, SeccompProfile,
    },
    apimachinery::pkg::api::resource::Quantity,
};
use kube::{Api, Client, api::ObjectMeta};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::reservation::{
    GENERATION_LABEL, INSTALLATION_LABEL, SANDBOX_LABEL, digest_pinned, dns_name,
    restricted_container,
};

pub(crate) const POOL_LABEL: &str = "goldenhoop.io.node-restriction.kubernetes.io/firecracker-pool";
const SUBMISSION_LABEL: &str = "goldenhoop.io/vm-submission";
const HOLDER: &str = "reservation";
const RESERVATION_HOLD: &str = "goldenhoop.io/firecracker-reservation";

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    feature = "node-firecracker"
))]
pub(crate) mod native;
#[cfg(test)]
mod tests;

#[derive(Debug, Error)]
pub enum NodeVmPlacementError {
    #[error("invalid Firecracker placement intent or scope")]
    Intent,
    #[error("the original Firecracker reservation or registered node could not be confirmed")]
    Ownership,
    #[error("could not read the Firecracker placement from Kubernetes")]
    Api(#[from] kube::Error),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NodeVmScope {
    pub namespace: String,
    pub namespace_uid: Uuid,
    pub installation: Uuid,
    pub pool: String,
    pub reservation_image: String,
    /// Administrator-pinned Kubernetes Node objects, not addresses from Pods.
    pub eligible_nodes: BTreeMap<String, Uuid>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NodeVmIntent {
    pub sandbox: Uuid,
    pub submission: Uuid,
    pub generation: u64,
    pub expires_at: DateTime<Utc>,
    pub host_cpu_millis: u32,
    /// Scheduler charge including the trusted host runtime overhead.
    pub host_memory_mib: u32,
}

/// Scheduling evidence only. The pinned node service still has to check its
/// local node identity, boot epoch, actual KVM and host capacity before start.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NodeVmPlacement {
    pub installation: Uuid,
    pub sandbox: Uuid,
    pub submission: Uuid,
    pub generation: u64,
    pub namespace_uid: Uuid,
    pub pod_uid: Uuid,
    pub pod_resource_version: String,
    pub node: String,
    pub node_uid: Uuid,
    pub node_boot_id: Uuid,
}

fn nonnil(value: Uuid) -> bool {
    !value.is_nil()
}

fn object_uid(value: Option<&str>) -> Option<Uuid> {
    value?.parse::<Uuid>().ok().filter(|uid| nonnil(*uid))
}

impl NodeVmScope {
    /// Builds an unbound, inert Pod for the trusted placement writer. A durable
    /// caller must pin the UID returned by Kubernetes before dispatching a VM.
    pub fn reservation_pod(&self, intent: &NodeVmIntent) -> Result<Pod, NodeVmPlacementError> {
        if intent.expires_at <= Utc::now() {
            return Err(NodeVmPlacementError::Intent);
        }
        self.reservation_shape(intent)
    }

    pub(crate) fn validate(&self) -> Result<(), NodeVmPlacementError> {
        if !dns_name(&self.namespace)
            || self.namespace.len() > 63
            || self.namespace.contains('.')
            || !dns_name(&self.pool)
            || self.pool.len() > 63
            || self.pool.contains('.')
            || !nonnil(self.namespace_uid)
            || !nonnil(self.installation)
            || !digest_pinned(&self.reservation_image)
            || self.eligible_nodes.is_empty()
            || self.eligible_nodes.len() > 1024
            || self
                .eligible_nodes
                .iter()
                .any(|(name, uid)| !dns_name(name) || !nonnil(*uid))
            || self.eligible_nodes.values().collect::<BTreeSet<_>>().len()
                != self.eligible_nodes.len()
        {
            return Err(NodeVmPlacementError::Intent);
        }
        Ok(())
    }

    fn reservation_shape(&self, intent: &NodeVmIntent) -> Result<Pod, NodeVmPlacementError> {
        self.validate()?;
        if !nonnil(intent.sandbox)
            || !nonnil(intent.submission)
            || intent.generation == 0
            || !(1..=8000).contains(&intent.host_cpu_millis)
            || !(128..=32768).contains(&intent.host_memory_mib)
        {
            return Err(NodeVmPlacementError::Intent);
        }
        let resources = BTreeMap::from([
            (
                "cpu".into(),
                Quantity(if intent.host_cpu_millis.is_multiple_of(1000) {
                    (intent.host_cpu_millis / 1000).to_string()
                } else {
                    format!("{}m", intent.host_cpu_millis)
                }),
            ),
            (
                "memory".into(),
                Quantity(if intent.host_memory_mib.is_multiple_of(1024) {
                    format!("{}Gi", intent.host_memory_mib / 1024)
                } else {
                    format!("{}Mi", intent.host_memory_mib)
                }),
            ),
        ]);
        Ok(Pod {
            metadata: ObjectMeta {
                name: Some(reservation_name(intent.submission)),
                namespace: Some(self.namespace.clone()),
                finalizers: Some(vec![RESERVATION_HOLD.into()]),
                labels: Some(BTreeMap::from([
                    (INSTALLATION_LABEL.into(), self.installation.to_string()),
                    (SANDBOX_LABEL.into(), intent.sandbox.to_string()),
                    (GENERATION_LABEL.into(), intent.generation.to_string()),
                    (SUBMISSION_LABEL.into(), intent.submission.to_string()),
                ])),
                ..Default::default()
            },
            spec: Some(PodSpec {
                scheduler_name: Some("default-scheduler".into()),
                restart_policy: Some("Never".into()),
                automount_service_account_token: Some(false),
                enable_service_links: Some(false),
                termination_grace_period_seconds: Some(1),
                node_selector: Some(BTreeMap::from([
                    ("kubernetes.io/os".into(), "linux".into()),
                    ("kubernetes.io/arch".into(), "amd64".into()),
                    (POOL_LABEL.into(), self.pool.clone()),
                ])),
                affinity: Some(Affinity {
                    node_affinity: Some(NodeAffinity {
                        preferred_during_scheduling_ignored_during_execution: Some(
                            crate::scheduling::preferences(),
                        ),
                        required_during_scheduling_ignored_during_execution: Some(NodeSelector {
                            node_selector_terms: self
                                .eligible_nodes
                                .keys()
                                .map(|node| NodeSelectorTerm {
                                    match_fields: Some(vec![NodeSelectorRequirement {
                                        key: "metadata.name".into(),
                                        operator: "In".into(),
                                        values: Some(vec![node.clone()]),
                                    }]),
                                    ..Default::default()
                                })
                                .collect(),
                        }),
                    }),
                    ..Default::default()
                }),
                security_context: Some(PodSecurityContext {
                    run_as_non_root: Some(true),
                    run_as_user: Some(65532),
                    run_as_group: Some(65532),
                    seccomp_profile: Some(SeccompProfile {
                        type_: "RuntimeDefault".into(),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                containers: vec![Container {
                    name: HOLDER.into(),
                    image: Some(self.reservation_image.clone()),
                    image_pull_policy: Some("IfNotPresent".into()),
                    termination_message_path: Some("/dev/termination-log".into()),
                    termination_message_policy: Some("File".into()),
                    resources: Some(ResourceRequirements {
                        limits: Some(resources.clone()),
                        requests: Some(resources),
                        ..Default::default()
                    }),
                    security_context: Some(restricted_container()),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            ..Default::default()
        })
    }

    /// Reads the original Pod UID and its scheduler-selected Node. Pending
    /// reservations return no receipt. A missing/replaced object is an error.
    pub async fn observe(
        &self,
        read_client: &Client,
        intent: &NodeVmIntent,
        pod_uid: Uuid,
    ) -> Result<Option<NodeVmPlacement>, NodeVmPlacementError> {
        let expected = self.reservation_pod(intent)?;
        let wrong = NodeVmPlacementError::Ownership;
        let namespace = Api::<Namespace>::all(read_client.clone())
            .get(&self.namespace)
            .await?;
        if object_uid(namespace.metadata.uid.as_deref()) != Some(self.namespace_uid)
            || namespace.metadata.deletion_timestamp.is_some()
        {
            return Err(wrong);
        }
        let pods = Api::<Pod>::namespaced(read_client.clone(), &self.namespace);
        let name = expected
            .metadata
            .name
            .as_deref()
            .ok_or(NodeVmPlacementError::Intent)?;
        let pod = pods.get(name).await?;
        if reservation_uid(&pod, &expected)? != pod_uid || pod.metadata.deletion_timestamp.is_some()
        {
            return Err(wrong);
        }
        let spec = pod.spec.as_ref().ok_or(NodeVmPlacementError::Ownership)?;
        let Some(node) = spec.node_name.as_ref().filter(|value| !value.is_empty()) else {
            return Ok(None);
        };
        let Some(node_uid) = self.eligible_nodes.get(node) else {
            return Err(wrong);
        };
        let Some(status) = pod.status.as_ref() else {
            return Ok(None);
        };
        let confirmed = status.phase.as_deref() == Some("Running")
            && status
                .conditions
                .iter()
                .flatten()
                .any(|c| c.type_ == "PodScheduled" && c.status == "True")
            && status.container_statuses.iter().flatten().any(|c| {
                c.name == HOLDER && c.ready && c.state.as_ref().is_some_and(|s| s.running.is_some())
            });
        if !confirmed {
            return Ok(None);
        }
        self.node_placement(read_client, intent, pod_uid, &pod, node, *node_uid)
            .await
            .map(Some)
    }

    async fn node_placement(
        &self,
        read_client: &Client,
        intent: &NodeVmIntent,
        pod_uid: Uuid,
        pod: &Pod,
        node: &str,
        node_uid: Uuid,
    ) -> Result<NodeVmPlacement, NodeVmPlacementError> {
        let wrong = NodeVmPlacementError::Ownership;
        let original = Api::<Node>::all(read_client.clone()).get(node).await?;
        let labels = original
            .metadata
            .labels
            .as_ref()
            .ok_or(NodeVmPlacementError::Ownership)?;
        let original_status = original
            .status
            .as_ref()
            .ok_or(NodeVmPlacementError::Ownership)?;
        if object_uid(original.metadata.uid.as_deref()) != Some(node_uid)
            || original.metadata.deletion_timestamp.is_some()
            || labels.get(POOL_LABEL) != Some(&self.pool)
            || original
                .spec
                .as_ref()
                .is_some_and(|spec| spec.unschedulable == Some(true))
            || !original_status
                .conditions
                .iter()
                .flatten()
                .any(|c| c.type_ == "Ready" && c.status == "True")
        {
            return Err(wrong);
        }
        let node_boot_id = object_uid(
            original_status
                .node_info
                .as_ref()
                .map(|v| v.boot_id.as_str()),
        )
        .ok_or(NodeVmPlacementError::Ownership)?;
        let version = pod
            .metadata
            .resource_version
            .clone()
            .filter(|v| !v.is_empty())
            .ok_or(NodeVmPlacementError::Ownership)?;
        if intent.expires_at <= Utc::now() {
            return Err(NodeVmPlacementError::Intent);
        }
        Ok(NodeVmPlacement {
            installation: self.installation,
            sandbox: intent.sandbox,
            submission: intent.submission,
            generation: intent.generation,
            namespace_uid: self.namespace_uid,
            pod_uid,
            pod_resource_version: version,
            node: node.to_owned(),
            node_uid,
            node_boot_id,
        })
    }
}

fn reservation_uid(pod: &Pod, expected: &Pod) -> Result<Uuid, NodeVmPlacementError> {
    let spec = pod.spec.as_ref().ok_or(NodeVmPlacementError::Ownership)?;
    let required = expected.spec.as_ref().ok_or(NodeVmPlacementError::Intent)?;
    let spec_matches = expected
        .metadata
        .labels
        .iter()
        .flatten()
        .all(|(key, value)| {
            pod.metadata
                .labels
                .as_ref()
                .and_then(|labels| labels.get(key))
                == Some(value)
        })
        && spec.node_selector == required.node_selector
        && crate::scheduling::matches_reservation(&spec.affinity, &required.affinity)
        && spec.scheduler_name == required.scheduler_name
        && spec.security_context == required.security_context
        && spec.restart_policy == required.restart_policy
        && spec.automount_service_account_token == Some(false)
        && spec.enable_service_links == Some(false)
        && !spec.host_network.unwrap_or(false)
        && !spec.host_pid.unwrap_or(false)
        && !spec.host_ipc.unwrap_or(false)
        && spec.runtime_class_name.is_none()
        && spec.resources.is_none()
        && spec.overhead.as_ref().is_none_or(BTreeMap::is_empty)
        && spec.volumes.as_ref().is_none_or(Vec::is_empty)
        && spec.init_containers.as_ref().is_none_or(Vec::is_empty)
        && spec.ephemeral_containers.as_ref().is_none_or(Vec::is_empty)
        && spec.containers == required.containers;
    if pod.metadata.name != expected.metadata.name
        || pod.metadata.namespace != expected.metadata.namespace
        || !pod
            .metadata
            .finalizers
            .iter()
            .flatten()
            .any(|f| f == RESERVATION_HOLD)
        || !spec_matches
    {
        return Err(NodeVmPlacementError::Ownership);
    }
    object_uid(pod.metadata.uid.as_deref()).ok_or(NodeVmPlacementError::Ownership)
}

fn reservation_name(submission: Uuid) -> String {
    format!("ghvm-{}", submission.simple())
}
