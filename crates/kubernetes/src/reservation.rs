use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use k8s_openapi::{
    api::{
        core::v1::{
            Capabilities, Container, Namespace, Pod, PodSchedulingGate, PodSecurityContext,
            PodSpec, ResourceRequirements, SeccompProfile, SecurityContext,
        },
        node::v1::RuntimeClass,
    },
    apiextensions_apiserver::pkg::apis::apiextensions::v1::{
        CustomResourceDefinition, ValidationRule,
    },
    apimachinery::pkg::{api::resource::Quantity, apis::meta::v1::OwnerReference},
};
use kube::{
    Api, Client, Config, CustomResource, CustomResourceExt, ResourceExt,
    api::{DeleteParams, ObjectMeta, Patch, PatchParams, PostParams, Preconditions},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use thiserror::Error;
use uuid::Uuid;

use crate::gpu::{NVIDIA_GPU, NVIDIA_POOL_LABEL, NVIDIA_POOL_VALUE, has_nvidia_pool};
use crate::guard::{
    GvisorLoopback, KataDetached, LOOPBACK_HANDLER, init_container, kata_init_container,
};
use crate::kata_receipt::{KataCollection, KataVmBinding};
use crate::supervisor::{self, AGENT_ANNOTATION, AGENT_MODE};

#[cfg(target_os = "linux")]
mod execution;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod kata_lifecycle;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(crate) use kata_lifecycle::KataNodeKey;
pub(crate) mod growth;
pub(crate) mod nvidia_admission;
mod termination;
#[cfg(test)]
mod tests;
#[cfg(target_os = "linux")]
pub(crate) use execution::{ExecutionTarget, HostBudget, InventoryTarget, native_id};
#[cfg(target_os = "linux")]
pub(crate) use termination::terminal_receipt;
pub(crate) use termination::{EXIT_ANNOTATION, EXIT_FINALIZER, EXIT_MODE};
pub(crate) const KATA_EXIT_MODE: &str = "containerd-kata-qemu-v1";
pub use termination::{InitCancellation, NativePodBinding, NativePodExit, PodTerminationReceipt};

pub(crate) const GROUP: &str = "goldenhoop.io";
pub(crate) const INSTALLATION_LABEL: &str = "goldenhoop.io/installation";
pub(crate) const SANDBOX_LABEL: &str = "goldenhoop.io/sandbox";
pub(crate) const GENERATION_LABEL: &str = "goldenhoop.io/generation";
pub(crate) const FINALIZER: &str = "goldenhoop.io/pod-reservation";
pub(crate) const GATE: &str = "goldenhoop.io/runtime-verified";
pub(crate) const ACTIVATE_ANNOTATION: &str = "goldenhoop.io/activation";
pub(crate) const RELEASE_UID_ANNOTATION: &str = "goldenhoop.io/released-pod-uid";
pub(crate) const LOOPBACK_MODE: &str = "gvisor-loopback";
pub(crate) const KATA_DETACHED_MODE: &str = "kata-detached";
pub(crate) const CONTAINER: &str = "workload";
pub(crate) const KATA_QEMU_HANDLER: &str = "kata-qemu-runtime-rs";
pub(crate) const USER: i64 = 65532;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Isolation {
    Gvisor,
    Kata,
}

impl Isolation {
    #[cfg(feature = "postgres")]
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Gvisor => "gvisor",
            Self::Kata => "kata",
        }
    }

    fn allows(self, handler: &str) -> bool {
        match self {
            Self::Gvisor => handler == "runsc",
            Self::Kata => handler == KATA_QEMU_HANDLER,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq, CustomResource)]
#[kube(
    group = "goldenhoop.io",
    version = "v1alpha1",
    kind = "PodAllocation",
    plural = "podallocations",
    status = "AllocationStatus",
    namespaced
)]
#[serde(rename_all = "camelCase")]
pub struct AllocationSpec {
    pub installation_id: Uuid,
    pub sandbox_id: Uuid,
    /// Stable identifier of the prepared control-plane submission, when managed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submission_id: Option<Uuid>,
    #[schemars(range(min = 1, max = 9007199254740991_u64))]
    pub generation: u64,
    pub expires_at: DateTime<Utc>,
    pub isolation: Isolation,
    pub runtime_class: String,
    pub runtime_class_uid: String,
    /// Original trusted guard image for the selected isolated profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loopback_guard_image: Option<String>,
    #[serde(default)]
    pub activate: bool,
    /// Retain the Pod until the original workload's exit is confirmed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub confirm_native_exit: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub supervised_agent: bool,
    /// Fixed host-task ceiling provided by the kubelet for the original Pod.
    /// The node worker checks the real cgroup before agent dispatch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 64, max = 32768))]
    pub host_task_limit: Option<u32>,
    /// Hard guest thread limit enforced by the trusted Kata supervisor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 64, max = 32768))]
    pub guest_task_limit: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 8))]
    pub volume_mounts: Vec<crate::KubernetesVolumeMount>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 16))]
    pub gpu_count: Option<u32>,
    pub image: String,
    #[schemars(range(min = 1, max = 64000))]
    pub cpu_millis: u32,
    #[schemars(range(min = 32, max = 262144))]
    pub memory_mib: u32,
}

impl AllocationSpec {
    pub(crate) fn valid_gpu(&self, scope: &Scope) -> bool {
        self.gpu_count.is_none_or(|count| {
            self.isolation == Isolation::Gvisor
                && self.activate
                && self.confirm_native_exit
                && self.supervised_agent
                && self.host_task_limit.is_some()
                && self.submission_id.is_some_and(|id| !id.is_nil())
                && scope
                    .gvisor_nvidia
                    .as_ref()
                    .is_some_and(|gpu| gpu.allows(count))
                && scope.gvisor_loopback.as_ref().is_some_and(|gvisor| {
                    gvisor.runtime_class == self.runtime_class
                        && self.loopback_guard_image.as_ref() == Some(&gvisor.guard_image)
                        && scope.runtime_classes.get(&self.runtime_class)
                            == Some(&self.runtime_class_uid)
                })
                && scope.agent_image.as_deref() == Some(self.image.as_str())
        })
    }

    pub(crate) fn managed_kata(&self) -> bool {
        self.isolation == Isolation::Kata && self.activate && self.confirm_native_exit
    }

    pub(crate) fn valid_host_task_limit(&self) -> bool {
        self.host_task_limit.is_none_or(|limit| {
            self.isolation == Isolation::Gvisor
                && self.supervised_agent
                && self.cpu_millis >= 50
                && (64..=32_768).contains(&limit)
        })
    }

    pub(crate) fn valid_guest_agent(&self, scope: &Scope) -> bool {
        if self.isolation != Isolation::Kata || !self.supervised_agent {
            return self.guest_task_limit.is_none();
        }
        self.managed_kata()
            && scope
                .kata_detached
                .as_ref()
                .filter(|profile| profile.runtime_class == self.runtime_class)
                .and_then(|profile| profile.agent.as_ref())
                .is_some_and(|agent| {
                    agent.image == self.image
                        && (64..=32_768).contains(&agent.guest_task_limit)
                        && self.guest_task_limit == Some(agent.guest_task_limit)
                })
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum AllocationPhase {
    Dispatching,
    Recorded,
    Releasing,
    Released,
    Collected,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AllocationStatus {
    pub phase: AllocationPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pod_uid: Option<String>,
    /// The last verified placement of the original Pod. Retained in the API
    /// receipt after the Pod is deleted; this does not certify node cleanup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_binding: Option<NativePodBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub termination: Option<PodTerminationReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kata_binding: Option<KataVmBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 64, max = 64))]
    pub kata_workload_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kata_collection: Option<KataCollection>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub volume_mounts_collected: bool,
}

impl AllocationStatus {
    pub(crate) fn closed(&self, spec: &AllocationSpec) -> bool {
        self.phase == AllocationPhase::Collected
            && (spec.volume_mounts.is_empty() || self.volume_mounts_collected)
            && if spec.managed_kata() {
                match (
                    self.pod_uid.as_deref(),
                    self.node_name.as_deref(),
                    self.kata_collection,
                ) {
                    (None, None, None) | (Some(_), None, Some(KataCollection::Unbound)) => {
                        self.kata_binding.is_none() && self.kata_workload_id.is_none()
                    }
                    (Some(uid), Some(node), Some(KataCollection::Native)) => {
                        self.kata_binding.as_ref().is_some_and(|binding| {
                            binding.vm.pod_uid.to_string() == uid && binding.vm.node == node
                        })
                    }
                    _ => false,
                }
            } else if spec.confirm_native_exit {
                match self.pod_uid.as_deref() {
                    None => {
                        self.node_name.is_none()
                            && self.termination.is_none()
                            && self.native_binding.is_none()
                    }
                    Some(uid) => self.termination.as_ref().is_some_and(|receipt| {
                        receipt.matches(uid, self.node_name.as_deref())
                            && (receipt.init_cancelled.is_none()
                                || (spec.isolation == Isolation::Gvisor
                                    && spec.supervised_agent
                                    && spec.activate
                                    && spec.loopback_guard_image.is_some()
                                    && spec.gpu_count.is_none()
                                    && spec.volume_mounts.is_empty()))
                            && self.native_binding.as_ref().is_none_or(|binding| {
                                receipt.exit.as_ref().is_some_and(|exit| {
                                    binding.matches(uid, &exit.node_name, &exit.container_id)
                                })
                            })
                    }),
                }
            } else {
                self.termination.is_none()
            }
    }
}

/// Install this schema before using the reconciler. The intent used to
/// recognize an original Pod cannot be rewritten after creation.
pub fn allocation_crd() -> CustomResourceDefinition {
    let mut crd = PodAllocation::crd();
    let schema = crd.spec.versions[0]
        .schema
        .as_mut()
        .and_then(|schema| schema.open_api_v3_schema.as_mut())
        .expect("PodAllocation derives a schema");
    let spec_schema = schema
        .properties
        .as_mut()
        .and_then(|props| props.get_mut("spec"))
        .expect("PodAllocation derives a spec schema");
    spec_schema.x_kubernetes_validations = Some(vec![
        ValidationRule {
            rule: "self == oldSelf".into(),
            message: Some("allocation intent is immutable".into()),
            ..Default::default()
        },
        ValidationRule {
            rule: "!has(self.gpuCount) || (self.isolation == 'gvisor' && self.activate &&
                   has(self.submissionId) && has(self.hostTaskLimit) &&
                   has(self.confirmNativeExit) && self.confirmNativeExit &&
                   has(self.supervisedAgent) && self.supervisedAgent)"
                .into(),
            message: Some("GPU reservations require a supervised gVisor allocation".into()),
            ..Default::default()
        },
    ]);
    schema.x_kubernetes_validations = Some(vec![
        ValidationRule {
            rule: "!(self.spec.isolation != 'kata' && has(self.spec.confirmNativeExit) && self.spec.confirmNativeExit &&
                   has(self.status) && self.status.phase == 'collected' &&
                   has(self.status.podUid)) ||
                   (has(self.status.termination) &&
                    self.status.termination.podUid == self.status.podUid &&
                    (has(self.status.nodeName) == (has(self.status.termination.exit) || has(self.status.termination.initCancelled))) &&
                    (!has(self.status.termination.exit) ||
                     self.status.termination.exit.nodeName == self.status.nodeName))"
                .into(),
            message: Some("collection requires the original Pod exit receipt".into()),
            ..Default::default()
        },
        ValidationRule {
            rule: "!has(self.status) || !has(self.status.termination) || !has(self.status.termination.initCancelled) ||
                   (self.spec.isolation == 'gvisor' && self.spec.activate &&
                    has(self.spec.supervisedAgent) && self.spec.supervisedAgent &&
                    has(self.spec.confirmNativeExit) && self.spec.confirmNativeExit &&
                    has(self.spec.loopbackGuardImage) && !has(self.spec.gpuCount) &&
                    (!has(self.spec.volumeMounts) || size(self.spec.volumeMounts) == 0) &&
                    has(self.status.podUid) && self.status.termination.podUid == self.status.podUid &&
                    !has(self.status.nativeBinding) && !has(self.status.termination.exit) &&
                    has(self.status.nodeName) && self.status.termination.initCancelled.nodeName == self.status.nodeName &&
                    self.status.termination.initCancelled.observedGeneration > 0)".into(),
            message:Some("guard cancellation requires a placed, unstarted supervised Pod".into()),
            ..Default::default()
        },
        ValidationRule {
            rule: "!(self.spec.isolation == 'kata' && has(self.spec.confirmNativeExit) &&
                    self.spec.confirmNativeExit && has(self.status) &&
                    self.status.phase == 'collected' && has(self.status.podUid)) ||
                   (has(self.status.kataCollection) &&
                    ((self.status.kataCollection == 'unbound' && !has(self.status.nodeName) &&
                      !has(self.status.kataBinding)) ||
                     (self.status.kataCollection == 'native' && has(self.status.kataBinding) &&
                      has(self.status.nodeName) &&
                      self.status.kataBinding.vm.podUid == self.status.podUid &&
                      self.status.kataBinding.vm.node == self.status.nodeName)))".into(),
            message: Some("Kata collection requires the original VM receipt or an unbound Pod".into()),
            ..Default::default()
        },
        ValidationRule {
            rule: "!(self.spec.isolation == 'kata' && has(self.status) && self.status.phase == 'released') ||
                   (has(self.status.kataBinding) && has(self.status.kataWorkloadId) &&
                    has(self.status.podUid) && has(self.status.nodeName) &&
                    self.status.kataBinding.vm.podUid == self.status.podUid &&
                    self.status.kataBinding.vm.node == self.status.nodeName)".into(),
            message: Some("Kata release requires the verified original workload".into()),
            ..Default::default()
        },
        monotone_status_field("kataBinding"),
        monotone_status_field("kataWorkloadId"),
        monotone_status_field("kataCollection"),
        ValidationRule {
            rule: "!has(oldSelf.status) || !has(oldSelf.status.termination) ||
                    (has(self.status) && has(self.status.termination) &&
                     self.status.termination == oldSelf.status.termination)"
                .into(),
            message: Some("the original Pod exit receipt is immutable".into()),
            ..Default::default()
        },
        ValidationRule {
            rule: "!has(oldSelf.status) || !has(oldSelf.status.nativeBinding) ||
                    (has(self.status) && has(self.status.nativeBinding) &&
                     self.status.nativeBinding == oldSelf.status.nativeBinding)"
                .into(),
            message: Some("the original running Pod binding is immutable".into()),
            ..Default::default()
        },
        ValidationRule {
            rule: "!(has(self.spec.volumeMounts) && size(self.spec.volumeMounts) > 0 &&
                   has(self.status) && self.status.phase == 'collected') ||
                   (has(self.status.volumeMountsCollected) && self.status.volumeMountsCollected)"
                .into(),
            message: Some("collection requires the original volume mount closure".into()),
            ..Default::default()
        },
    ]);
    crd
}

fn monotone_status_field(field: &str) -> ValidationRule {
    ValidationRule {
        rule: format!(
            "!has(oldSelf.status) || !has(oldSelf.status.{field}) ||
                      (has(self.status) && has(self.status.{field}) &&
                       self.status.{field} == oldSelf.status.{field})"
        ),
        message: Some(format!("the recorded {field} cannot change")),
        ..Default::default()
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Scope {
    pub namespace: String,
    pub namespace_uid: String,
    pub installation_id: Uuid,
    /// Allowed RuntimeClass names and their original API object UIDs.
    pub runtime_classes: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gvisor_loopback: Option<GvisorLoopback>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gvisor_nvidia: Option<crate::GvisorNvidia>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kata_detached: Option<KataDetached>,
    /// Pre-approved supervised development images, indexed by the fixed catalog name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub environments: BTreeMap<String, String>,
    /// The administrator-pinned default supervisor image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_volumes: Option<crate::KubernetesVolumeScope>,
}

impl Scope {
    pub(crate) fn supervised_image(&self, image: &str) -> bool {
        self.agent_image.as_deref() == Some(image) || self.environments.values().any(|v| v == image)
    }

    pub(crate) fn validate(&self) -> Result<(), ReconcileError> {
        if self.namespace.len() > 63
            || self.namespace.contains('.')
            || !dns_name(&self.namespace)
            || self.namespace_uid.is_empty()
            || self.installation_id.is_nil()
            || self.runtime_classes.is_empty()
            || self.runtime_classes.len() > 64
            || self
                .runtime_classes
                .iter()
                .any(|(name, uid)| !dns_name(name) || uid.is_empty())
            || self.gvisor_loopback.as_ref().is_some_and(|profile| {
                !self.runtime_classes.contains_key(&profile.runtime_class)
                    || !digest_pinned(&profile.guard_image)
            })
            || self.kata_detached.as_ref().is_some_and(|profile| {
                !self.runtime_classes.contains_key(&profile.runtime_class)
                    || !digest_pinned(&profile.guard_image)
                    || profile.agent.as_ref().is_some_and(|agent| {
                        !digest_pinned(&agent.image)
                            || !(64..=32_768).contains(&agent.guest_task_limit)
                    })
                    || self
                        .gvisor_loopback
                        .as_ref()
                        .is_some_and(|gvisor| gvisor.runtime_class == profile.runtime_class)
            })
            || self
                .agent_image
                .as_ref()
                .is_some_and(|image| self.gvisor_loopback.is_none() || !digest_pinned(image))
            || self.environments.iter().any(|(name, image)| {
                self.agent_image.is_none()
                    || !digest_pinned(image)
                    || !matches!(
                        name.as_str(),
                        "python"
                            | "nodejs"
                            | "rust"
                            | "browser"
                            | "office"
                            | "ai-coding"
                            | "data-analysis"
                            | "vscode"
                    )
            })
            || self.gvisor_nvidia.as_ref().is_some_and(|gpu| {
                !gpu.allows(1) || self.gvisor_loopback.is_none() || self.agent_image.is_none()
            })
            || self.managed_volumes.as_ref().is_some_and(|volumes| {
                volumes.validate().is_err()
                    || self.gvisor_loopback.is_none()
                    || self.agent_image.is_none()
                    || volumes.mount_driver_uid.is_none()
                    || volumes.namespace != self.namespace
                    || volumes.namespace_uid.to_string() != self.namespace_uid
                    || volumes.installation_id != self.installation_id
            })
        {
            Err(ReconcileError::Ownership)
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    AllocationAbsent,
    Gated,
    ActivationPending,
    /// Only the original Pod's gate release was observed.
    Released,
    /// The original live container has not yet confirmed its node instance.
    BindingPending,
    DispatchUncertain,
    OriginalAbsent,
    CollectionPending,
    /// Refers only to the reservation's Kubernetes API object.
    ObjectCollected,
}

#[derive(Debug, Error)]
pub enum ReconcileError {
    #[error(transparent)]
    Api(#[from] kube::Error),
    #[error("reservation scope or ownership does not match")]
    Ownership,
    #[error("reservation intent or recorded state is invalid")]
    Intent,
    #[error("the configured isolation class is unavailable")]
    Isolation,
    #[error("the original Pod is no longer a gated reservation")]
    NotGated,
    #[error("the original Pod does not match the admitted release")]
    ActivationUnverified,
    #[error("Kubernetes admission does not confirm the reservation gate")]
    AdmissionUnverified,
    #[error("the dedicated namespace does not have the expected default-deny network policy")]
    NetworkUnverified,
    #[error("original Kubernetes volume attachment or collection is unverified")]
    VolumeUnverified,
    #[error("reservation observation timed out")]
    Deadline,
}

pub struct Reconciler {
    pub(crate) client: Client,
    pub(crate) scope: Scope,
    #[cfg(target_os = "linux")]
    node_router: Option<std::sync::Arc<crate::NodeRouter>>,
}

impl Reconciler {
    pub fn new(mut config: Config, scope: Scope) -> Result<Self, ReconcileError> {
        scope.validate()?;
        configure_kube_tls();
        // Do not let the HTTP stack replay a write whose result is unknown.
        config.default_retry = false;
        Ok(Self {
            client: Client::try_from(config)?,
            scope,
            #[cfg(target_os = "linux")]
            node_router: None,
        })
    }

    /// Perform one reconciliation with fresh observations. API conflicts
    /// require a fresh call. A missing result after dispatch never authorizes
    /// a second create, a replacement, or a declaration of collection.
    pub async fn reconcile(&self, name: &str) -> Result<Outcome, ReconcileError> {
        if !name
            .strip_prefix("ghp-")
            .is_some_and(|id| id.len() == 32 && lower_hex(id))
        {
            return Err(ReconcileError::Intent);
        }
        let namespace = self.bound_namespace().await?;
        let allocations: Api<PodAllocation> =
            Api::namespaced(self.client.clone(), &self.scope.namespace);
        let Some(mut allocation) = allocations.get_opt(name).await? else {
            return Ok(Outcome::AllocationAbsent);
        };
        let intent = Intent::new(&allocation, &self.scope, name)?;
        let pods: Api<Pod> = Api::namespaced(self.client.clone(), &self.scope.namespace);
        let expired = allocation.metadata.deletion_timestamp.is_some()
            || Utc::now() >= allocation.spec.expires_at;
        let finalizers = allocation.finalizers();
        let guarded = finalizers.iter().any(|value| value == FINALIZER);

        match allocation.status.as_ref() {
            None if expired => {
                write_status(
                    &allocations,
                    &mut allocation,
                    AllocationPhase::Collected,
                    None,
                )
                .await?;
                self.release(&allocations, &allocation).await?;
                Ok(Outcome::ObjectCollected)
            }
            None => {
                if namespace.metadata.deletion_timestamp.is_some() {
                    return Err(ReconcileError::Ownership);
                }
                if allocation.spec.confirm_native_exit && !self.has_exit_route() {
                    return Err(ReconcileError::Isolation);
                }
                #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
                if allocation.spec.managed_kata() {
                    return Err(ReconcileError::Isolation);
                }
                if !guarded {
                    let mut next = finalizers.to_vec();
                    next.push(FINALIZER.into());
                    allocation = set_finalizers(&allocations, &allocation, next).await?;
                    if allocation.uid().as_deref() != Some(intent.allocation_uid.as_str())
                        || !allocation
                            .finalizers()
                            .iter()
                            .any(|value| value == FINALIZER)
                        || allocation.status.is_some()
                    {
                        return Err(ReconcileError::Ownership);
                    }
                    if allocation.metadata.deletion_timestamp.is_some() {
                        return Ok(Outcome::CollectionPending);
                    }
                }
                self.verify_class(&allocation.spec).await?;
                crate::volume::verify_mount_backings(
                    &self.client,
                    &self.scope,
                    &allocation.spec.volume_mounts,
                )
                .await?;
                crate::network::prove_default_deny(&self.scope, &self.client).await?;
                if Utc::now() >= allocation.spec.expires_at {
                    return Ok(Outcome::CollectionPending);
                }
                let pod = intent.pod(&allocation.spec);
                if !allocation.spec.volume_mounts.is_empty() {
                    crate::volume::prove_mount_policy(&self.scope, &pods, &pod).await?;
                }
                let preview = crate::admission::prove_admission(&self.scope, &pods, &pod).await?;
                if !intent.owns_metadata(&preview) {
                    return Err(ReconcileError::Ownership);
                }
                intent.require_gate(&preview, &allocation.spec)?;
                if Utc::now() >= allocation.spec.expires_at {
                    return Ok(Outcome::CollectionPending);
                }
                // The successful resourceVersion update grants exactly one
                // dispatch. Other reconcilers can only look for the original.
                write_status(
                    &allocations,
                    &mut allocation,
                    AllocationPhase::Dispatching,
                    None,
                )
                .await?;
                let created = pods.create(&PostParams::default(), &pod).await?;
                record(&allocations, &mut allocation, &intent, &created).await?;
                intent.require_gate(&created, &allocation.spec)?;
                if created.metadata.deletion_timestamp.is_some() {
                    return Ok(Outcome::CollectionPending);
                }
                Ok(Outcome::Gated)
            }
            Some(status)
                if guarded
                    && status.phase == AllocationPhase::Dispatching
                    && status.pod_uid.is_none() =>
            {
                let Some(pod) = pods.get_opt(name).await? else {
                    return Ok(Outcome::DispatchUncertain);
                };
                intent.require_gate(&pod, &allocation.spec)?;
                record(&allocations, &mut allocation, &intent, &pod).await?;
                if expired || pod.metadata.deletion_timestamp.is_some() {
                    return Ok(Outcome::CollectionPending);
                }
                Ok(Outcome::Gated)
            }
            Some(AllocationStatus {
                phase:
                    phase @ (AllocationPhase::Recorded
                    | AllocationPhase::Releasing
                    | AllocationPhase::Released),
                pod_uid: Some(uid),
                node_name,
                native_binding,
                termination,
                ..
            }) if guarded && !uid.is_empty() => {
                let phase = *phase;
                let uid = uid.clone();
                let recorded_node = node_name.clone();
                let native_binding = native_binding.clone();
                let termination = termination.clone();
                let observed = pods.get_opt(name).await?;
                if observed
                    .as_ref()
                    .is_some_and(|pod| pod.metadata.uid.as_deref().is_none_or(str::is_empty))
                {
                    return Err(ReconcileError::Ownership);
                }
                let original = observed.filter(|pod| has_uid(&pod.metadata, &uid));
                if allocation.spec.managed_kata() {
                    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
                    return Box::pin(self.reconcile_kata(
                        &allocations,
                        &mut allocation,
                        &pods,
                        &intent,
                        original.as_ref(),
                        namespace.metadata.deletion_timestamp.is_some(),
                    ))
                    .await;
                    #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
                    return Err(ReconcileError::Isolation);
                }
                let released = if let Some(pod) = original.as_ref() {
                    intent.owned_uid(pod)?;
                    if allocation.spec.confirm_native_exit
                        && termination.is_none()
                        && !pod.finalizers().iter().any(|f| f == EXIT_FINALIZER)
                    {
                        return Err(ReconcileError::Ownership);
                    }
                    let released = intent.require_recorded_shape(pod, &allocation.spec, phase)?;
                    let node = if released {
                        pod.spec.as_ref().and_then(|spec| spec.node_name.as_deref())
                    } else {
                        None
                    };
                    if node.is_some_and(|node| !dns_name(node))
                        || (recorded_node.is_some() && node != recorded_node.as_deref())
                    {
                        return Err(ReconcileError::Ownership);
                    }
                    if recorded_node.is_none() && node.is_some() {
                        replace_status(
                            &allocations,
                            &mut allocation,
                            AllocationStatus {
                                phase,
                                pod_uid: Some(uid.clone()),
                                node_name: node.map(str::to_owned),
                                native_binding,
                                termination: termination.clone(),
                                kata_binding: None,
                                kata_workload_id: None,
                                kata_collection: None,
                                volume_mounts_collected: false,
                            },
                        )
                        .await?;
                    }
                    released
                } else {
                    false
                };
                if expired
                    || (allocation.spec.confirm_native_exit
                        && (termination.is_some()
                            || original
                                .as_ref()
                                .is_some_and(|pod| pod.metadata.deletion_timestamp.is_some())))
                {
                    if let Some(pod) = original {
                        if pod.metadata.deletion_timestamp.is_some() {
                            if allocation.spec.confirm_native_exit {
                                Box::pin(self.reconcile_termination(
                                    &allocations,
                                    &mut allocation,
                                    &pods,
                                    &pod,
                                ))
                                .await?;
                            }
                            return Ok(Outcome::CollectionPending);
                        }
                        pods.delete(
                            name,
                            &DeleteParams {
                                preconditions: Some(Preconditions {
                                    uid: Some(uid.clone()),
                                    resource_version: pod.metadata.resource_version,
                                }),
                                ..DeleteParams::default()
                            },
                        )
                        .await?;
                        return Ok(Outcome::CollectionPending);
                    }
                    if allocation.spec.confirm_native_exit
                        && !termination
                            .as_ref()
                            .is_some_and(|receipt| receipt.matches(&uid, recorded_node.as_deref()))
                    {
                        return Ok(Outcome::CollectionPending);
                    }
                    if !allocation.spec.volume_mounts.is_empty()
                        && let Some(node) = recorded_node.as_deref()
                    {
                        #[cfg(not(target_os = "linux"))]
                        {
                            let _ = node;
                            return Ok(Outcome::CollectionPending);
                        }
                        #[cfg(target_os = "linux")]
                        {
                            let Some(router) = self.node_router.as_ref() else {
                                return Ok(Outcome::CollectionPending);
                            };
                            let pod_uid =
                                Uuid::parse_str(&uid).map_err(|_| ReconcileError::Ownership)?;
                            if router
                                .confirm_volume_closure(name, &intent.allocation_uid, pod_uid, node)
                                .await
                                .is_err()
                            {
                                return Ok(Outcome::CollectionPending);
                            }
                        }
                    }
                    write_status(
                        &allocations,
                        &mut allocation,
                        AllocationPhase::Collected,
                        Some(uid),
                    )
                    .await?;
                    self.release(&allocations, &allocation).await?;
                    return Ok(Outcome::ObjectCollected);
                }
                let Some(pod) = original else {
                    return Ok(Outcome::OriginalAbsent);
                };
                if pod.metadata.deletion_timestamp.is_some() {
                    return Ok(Outcome::CollectionPending);
                }
                match phase {
                    AllocationPhase::Recorded if intent.can_release() => {
                        write_status(
                            &allocations,
                            &mut allocation,
                            AllocationPhase::Releasing,
                            Some(uid),
                        )
                        .await?;
                        Ok(Outcome::ActivationPending)
                    }
                    AllocationPhase::Releasing if released => {
                        write_status(
                            &allocations,
                            &mut allocation,
                            AllocationPhase::Released,
                            Some(uid),
                        )
                        .await?;
                        Ok(Outcome::Released)
                    }
                    AllocationPhase::Releasing => {
                        if namespace.metadata.deletion_timestamp.is_some() {
                            return Err(ReconcileError::Ownership);
                        }
                        Box::pin(self.apply_release(
                            &allocations,
                            &allocation,
                            &pods,
                            &pod,
                            &intent,
                            &uid,
                        ))
                        .await
                    }
                    AllocationPhase::Released => {
                        if allocation.spec.confirm_native_exit
                            && allocation
                                .status
                                .as_ref()
                                .is_some_and(|s| s.native_binding.is_none())
                        {
                            return Box::pin(self.record_native_binding(
                                &allocations,
                                &mut allocation,
                                &pod,
                            ))
                            .await;
                        }
                        if intent.growth.is_some() {
                            Box::pin(intent.apply_capacity(&pods, &allocation, &pod)).await?;
                        }
                        Ok(Outcome::Released)
                    }
                    AllocationPhase::Recorded => Ok(Outcome::Gated),
                    _ => Err(ReconcileError::Intent),
                }
            }
            Some(status) if status.closed(&allocation.spec) => {
                self.release(&allocations, &allocation).await?;
                Ok(Outcome::ObjectCollected)
            }
            Some(_) => Err(ReconcileError::Intent),
        }
    }

    async fn apply_release(
        &self,
        allocations: &Api<PodAllocation>,
        allocation: &PodAllocation,
        pods: &Api<Pod>,
        pod: &Pod,
        intent: &Intent,
        uid: &str,
    ) -> Result<Outcome, ReconcileError> {
        if allocation.spec.confirm_native_exit && !self.has_exit_route() {
            return Err(ReconcileError::Isolation);
        }
        self.verify_class(&allocation.spec).await?;
        crate::volume::verify_mount_backings(
            &self.client,
            &self.scope,
            &allocation.spec.volume_mounts,
        )
        .await?;
        crate::network::prove_default_deny(&self.scope, &self.client).await?;
        let patch = crate::admission::release_patch(pod, uid)?;
        {
            let preview = crate::admission::prove_release(&self.scope, pods, pod, &patch).await?;
            if !has_uid(&preview.metadata, uid) || !intent.owns_metadata(&preview) {
                return Err(ReconcileError::Ownership);
            }
            intent.require_released(&preview, &allocation.spec)?;
            if preview
                .spec
                .as_ref()
                .and_then(|spec| spec.node_name.as_deref())
                .is_some()
            {
                return Err(ReconcileError::ActivationUnverified);
            }
        }
        let name = &intent.name;
        let current = allocations.get(name).await?;
        if current.uid() != allocation.uid()
            || current.status != allocation.status
            || current.resource_version() != allocation.resource_version()
        {
            return Ok(Outcome::ActivationPending);
        }
        if current.metadata.deletion_timestamp.is_some() || Utc::now() >= current.spec.expires_at {
            return Ok(Outcome::CollectionPending);
        }
        // A fresh observation, not a patch response, records release.
        pods.patch(name, &PatchParams::default(), &Patch::Merge(&patch))
            .await?;
        Ok(Outcome::ActivationPending)
    }

    pub(crate) async fn bound_namespace(&self) -> Result<Namespace, ReconcileError> {
        Api::<Namespace>::all(self.client.clone())
            .get_opt(&self.scope.namespace)
            .await?
            .filter(|ns| has_uid(&ns.metadata, &self.scope.namespace_uid))
            .ok_or(ReconcileError::Ownership)
    }

    pub(crate) async fn verify_class(&self, spec: &AllocationSpec) -> Result<(), ReconcileError> {
        let allowed = self.scope.runtime_classes.get(&spec.runtime_class);
        let loopback = self
            .scope
            .gvisor_loopback
            .as_ref()
            .filter(|profile| profile.runtime_class == spec.runtime_class);
        let required_guard = if spec.isolation == Isolation::Kata && spec.activate {
            self.scope
                .kata_detached
                .as_ref()
                .filter(|profile| profile.runtime_class == spec.runtime_class)
                .map(|profile| profile.guard_image.as_str())
        } else {
            loopback.map(|profile| profile.guard_image.as_str())
        };
        if allowed != Some(&spec.runtime_class_uid)
            || required_guard != spec.loopback_guard_image.as_deref()
            || (spec.supervised_agent
                && spec.isolation == Isolation::Gvisor
                && !self.scope.supervised_image(&spec.image))
            || !spec.valid_guest_agent(&self.scope)
            || !spec.valid_gpu(&self.scope)
        {
            return Err(ReconcileError::Isolation);
        }
        let classes: Api<RuntimeClass> = Api::all(self.client.clone());
        let class = classes.get_opt(&spec.runtime_class).await?;
        if !class.is_some_and(|class| {
            has_uid(&class.metadata, &spec.runtime_class_uid)
                && class.metadata.deletion_timestamp.is_none()
                && (!self.scope.pins_nvidia_pool(&spec.runtime_class) || has_nvidia_pool(&class))
                && if loopback.is_some() {
                    class.handler == LOOPBACK_HANDLER && spec.isolation == Isolation::Gvisor
                } else {
                    spec.isolation.allows(&class.handler)
                }
        }) {
            return Err(ReconcileError::Isolation);
        }
        Ok(())
    }

    async fn release(
        &self,
        api: &Api<PodAllocation>,
        allocation: &PodAllocation,
    ) -> Result<(), ReconcileError> {
        let next: Vec<_> = allocation
            .finalizers()
            .iter()
            .filter(|value| value.as_str() != FINALIZER)
            .cloned()
            .collect();
        if next.len() != allocation.finalizers().len() {
            set_finalizers(api, allocation, next).await?;
        }
        Ok(())
    }
}

pub(crate) fn configure_kube_tls() {
    // The combined Gateway build also enables aws-lc through reqwest.
    // Set a provider before kube's TLS builder needs a process default.
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    }
}

#[derive(Debug)]
struct Intent {
    namespace: String,
    name: String,
    allocation_uid: String,
    labels: BTreeMap<String, String>,
    activation: Option<Activation>,
    confirm_native_exit: bool,
    supervised_agent: bool,
    development_mib: Option<u32>,
    growth: Option<growth::Growth>,
    nvidia_pool: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Activation {
    GvisorLoopback,
    KataDetached,
}

impl Activation {
    fn marker(self) -> &'static str {
        match self {
            Self::GvisorLoopback => LOOPBACK_MODE,
            Self::KataDetached => KATA_DETACHED_MODE,
        }
    }
}

impl Intent {
    fn new(allocation: &PodAllocation, scope: &Scope, name: &str) -> Result<Self, ReconcileError> {
        let spec = &allocation.spec;
        let uid = allocation
            .uid()
            .filter(|uid| !uid.is_empty())
            .ok_or(ReconcileError::Ownership)?;
        if Some(&scope.namespace) != allocation.metadata.namespace.as_ref()
            || allocation.metadata.name.as_deref() != Some(name)
            || name != format!("ghp-{}", spec.sandbox_id.simple())
            || spec.installation_id != scope.installation_id
            || spec.installation_id.is_nil()
            || spec.sandbox_id.is_nil()
        {
            return Err(ReconcileError::Ownership);
        }
        if !(1..=9_007_199_254_740_991).contains(&spec.generation)
            || spec.submission_id.is_some_and(|id| id.is_nil())
            || (spec.submission_id.is_some()
                && !allocation
                    .finalizers()
                    .iter()
                    .any(|name| name == crate::control::RECEIPT_HOLD))
            || !(1..=64_000).contains(&spec.cpu_millis)
            || !(32..=262_144).contains(&spec.memory_mib)
            || !digest_pinned(&spec.image)
            || !dns_name(&spec.runtime_class)
            || spec.runtime_class_uid.is_empty()
            || (spec.activate && spec.loopback_guard_image.is_none())
            || (spec.confirm_native_exit && !spec.activate)
            || (spec.isolation == Isolation::Kata
                && spec.submission_id.is_some()
                && (!spec.managed_kata() || !spec.supervised_agent))
            || (spec.supervised_agent && !spec.confirm_native_exit)
            || !spec.valid_host_task_limit()
            || !spec.valid_guest_agent(scope)
            || !spec.valid_gpu(scope)
            || !valid_volume_mounts(spec, scope)
            || spec
                .loopback_guard_image
                .as_ref()
                .is_some_and(|image| !digest_pinned(image))
            || (spec.isolation == Isolation::Kata
                && (spec.activate != spec.loopback_guard_image.is_some()
                    || (spec.activate
                        && !scope.kata_detached.as_ref().is_some_and(|profile| {
                            profile.runtime_class == spec.runtime_class
                                && spec.loopback_guard_image.as_deref()
                                    == Some(profile.guard_image.as_str())
                        }))))
        {
            return Err(ReconcileError::Intent);
        }
        Ok(Self {
            namespace: scope.namespace.clone(),
            name: name.into(),
            allocation_uid: uid,
            activation: spec.activate.then_some(match spec.isolation {
                Isolation::Gvisor => Activation::GvisorLoopback,
                Isolation::Kata => Activation::KataDetached,
            }),
            confirm_native_exit: spec.confirm_native_exit,
            supervised_agent: spec.supervised_agent,
            growth: growth::Growth::read(allocation, scope)?,
            development_mib: (spec.isolation == Isolation::Gvisor
                && spec.supervised_agent
                && scope.agent_image.as_ref() != Some(&spec.image)
                && scope.environments.values().any(|v| v == &spec.image))
            .then_some(spec.memory_mib),
            nvidia_pool: spec.isolation == Isolation::Gvisor
                && scope.pins_nvidia_pool(&spec.runtime_class),
            labels: BTreeMap::from([
                (INSTALLATION_LABEL.into(), spec.installation_id.to_string()),
                (SANDBOX_LABEL.into(), spec.sandbox_id.to_string()),
                (GENERATION_LABEL.into(), spec.generation.to_string()),
            ]),
        })
    }

    fn can_release(&self) -> bool {
        self.activation == Some(Activation::GvisorLoopback)
            || self.activation == Some(Activation::KataDetached) && self.confirm_native_exit
    }

    fn exit_mode(&self) -> Option<&'static str> {
        self.confirm_native_exit.then_some(match self.activation {
            Some(Activation::KataDetached) => KATA_EXIT_MODE,
            _ => EXIT_MODE,
        })
    }

    fn owner(&self) -> OwnerReference {
        OwnerReference {
            api_version: format!("{GROUP}/v1alpha1"),
            kind: "PodAllocation".into(),
            name: self.name.clone(),
            uid: self.allocation_uid.clone(),
            controller: Some(true),
            block_owner_deletion: None,
        }
    }

    fn pod(&self, spec: &AllocationSpec) -> Pod {
        let cpu = if spec.cpu_millis.is_multiple_of(1000) {
            (spec.cpu_millis / 1000).to_string()
        } else {
            format!("{}m", spec.cpu_millis)
        };
        let memory = if spec.memory_mib.is_multiple_of(1024) {
            format!("{}Gi", spec.memory_mib / 1024)
        } else {
            format!("{}Mi", spec.memory_mib)
        };
        let mut resources = BTreeMap::from([
            ("cpu".into(), Quantity(cpu)),
            ("memory".into(), Quantity(memory)),
        ]);
        if let Some(count) = spec.gpu_count {
            resources.insert(NVIDIA_GPU.into(), Quantity(count.to_string()));
        }
        let mut annotations = BTreeMap::new();
        if let Some(mode) = self.activation {
            annotations.insert(ACTIVATE_ANNOTATION.into(), mode.marker().into());
        }
        if let Some(mode) = self.exit_mode() {
            annotations.insert(EXIT_ANNOTATION.into(), mode.into());
        }
        let mut workload = Container {
            name: CONTAINER.into(),
            image: Some(spec.image.clone()),
            image_pull_policy: Some("IfNotPresent".into()),
            termination_message_path: Some("/dev/termination-log".into()),
            termination_message_policy: Some("File".into()),
            resources: Some(ResourceRequirements {
                limits: Some(resources.clone()),
                requests: Some(resources),
                ..Default::default()
            }),
            security_context: Some(restricted_container()),
            ..Container::default()
        };
        let mut pod_security = PodSecurityContext {
            run_as_non_root: Some(true),
            run_as_user: Some(USER),
            run_as_group: Some(USER),
            seccomp_profile: Some(SeccompProfile {
                type_: "RuntimeDefault".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut volumes = None;
        if self.supervised_agent {
            annotations.insert(AGENT_ANNOTATION.into(), AGENT_MODE.into());
            let (guest, mut mounts) =
                supervisor::project(&mut workload, spec.guest_task_limit, self.development_mib);
            pod_security = guest;
            crate::volume::project_mounts(
                &mut workload,
                &mut pod_security,
                &mut mounts,
                &spec.volume_mounts,
            );
            volumes = Some(mounts);
        }
        let init_containers = spec.loopback_guard_image.as_deref().map(|image| {
            let mut guard = match self.activation {
                Some(Activation::KataDetached) => kata_init_container(image),
                _ => init_container(image),
            };
            if self.supervised_agent {
                let context = guard
                    .security_context
                    .as_mut()
                    .expect("projected init security");
                context.run_as_non_root = Some(true);
                context.run_as_user = Some(USER);
                context.run_as_group = Some(USER);
            }
            vec![guard]
        });
        Pod {
            metadata: ObjectMeta {
                name: Some(self.name.clone()),
                namespace: Some(self.namespace.clone()),
                labels: Some(self.labels.clone()),
                annotations: (!annotations.is_empty()).then_some(annotations),
                owner_references: Some(vec![self.owner()]),
                finalizers: self
                    .confirm_native_exit
                    .then(|| vec![EXIT_FINALIZER.into()]),
                ..ObjectMeta::default()
            },
            spec: Some(PodSpec {
                runtime_class_name: Some(spec.runtime_class.clone()),
                affinity: Some(crate::scheduling::pod_affinity(
                    &spec.image,
                    spec.cpu_millis,
                    spec.memory_mib,
                )),
                node_selector: self.nvidia_pool.then(|| {
                    BTreeMap::from([(NVIDIA_POOL_LABEL.into(), NVIDIA_POOL_VALUE.into())])
                }),
                scheduling_gates: Some(vec![PodSchedulingGate { name: GATE.into() }]),
                automount_service_account_token: Some(false),
                enable_service_links: Some(false),
                restart_policy: Some("Never".into()),
                termination_grace_period_seconds: self.supervised_agent.then_some(5),
                init_containers,
                security_context: Some(pod_security),
                containers: vec![workload],
                volumes,
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn owns_metadata(&self, pod: &Pod) -> bool {
        pod.metadata.owner_references.as_deref() == Some(&[self.owner()])
            && pod.metadata.namespace.as_deref() == Some(&self.namespace)
            && pod.metadata.name.as_deref() == Some(&self.name)
            && self
                .labels
                .iter()
                .all(|(key, value)| pod.labels().get(key) == Some(value))
            && pod
                .annotations()
                .get(ACTIVATE_ANNOTATION)
                .map(String::as_str)
                == self.activation.map(Activation::marker)
            && pod.annotations().get(EXIT_ANNOTATION).map(String::as_str) == self.exit_mode()
            && pod.annotations().get(AGENT_ANNOTATION).map(String::as_str)
                == self.supervised_agent.then_some(AGENT_MODE)
    }

    fn owned_uid(&self, pod: &Pod) -> Result<String, ReconcileError> {
        pod.uid()
            .filter(|uid| self.owns_metadata(pod) && !uid.is_empty())
            .ok_or(ReconcileError::Ownership)
    }

    fn require_gate(&self, pod: &Pod, spec: &AllocationSpec) -> Result<(), ReconcileError> {
        let valid = !pod.annotations().contains_key(RELEASE_UID_ANNOTATION)
            && (!spec.confirm_native_exit
                || pod.metadata.deletion_timestamp.is_some()
                || pod.finalizers().iter().any(|f| f == EXIT_FINALIZER))
            && pod.spec.as_ref().is_some_and(|actual| {
                actual.node_name.is_none()
                    && matches!(actual.scheduling_gates.as_deref(), Some([gate]) if gate.name == GATE)
            })
            && self.matches_workload(pod, spec);
        valid.then_some(()).ok_or(ReconcileError::NotGated)
    }

    fn require_released(&self, pod: &Pod, spec: &AllocationSpec) -> Result<(), ReconcileError> {
        let valid = self.can_release()
            && (!spec.confirm_native_exit
                || pod.metadata.deletion_timestamp.is_some()
                || pod.finalizers().iter().any(|f| f == EXIT_FINALIZER))
            && pod.metadata.uid.as_ref().is_some_and(|uid| {
                !uid.is_empty() && pod.annotations().get(RELEASE_UID_ANNOTATION) == Some(uid)
            })
            && pod
                .spec
                .as_ref()
                .is_some_and(|actual| actual.scheduling_gates.as_ref().is_none_or(Vec::is_empty))
            && self.matches_workload(pod, spec);
        valid
            .then_some(())
            .ok_or(ReconcileError::ActivationUnverified)
    }

    fn require_recorded_shape(
        &self,
        pod: &Pod,
        spec: &AllocationSpec,
        phase: AllocationPhase,
    ) -> Result<bool, ReconcileError> {
        if phase == AllocationPhase::Released
            || (phase == AllocationPhase::Releasing
                && pod.annotations().contains_key(RELEASE_UID_ANNOTATION))
        {
            self.require_released(pod, spec)?;
            Ok(true)
        } else {
            if phase == AllocationPhase::Releasing && !self.can_release() {
                return Err(ReconcileError::Intent);
            }
            self.require_gate(pod, spec)?;
            Ok(false)
        }
    }

    fn matches_workload(&self, pod: &Pod, spec: &AllocationSpec) -> bool {
        let requires = self.pod(spec).spec.expect("the projected pod has a spec");
        !pod.annotations().keys().any(|key| match self.activation {
            Some(Activation::GvisorLoopback) => key.starts_with("dev.gvisor."),
            Some(Activation::KataDetached) => key.starts_with("io.katacontainers."),
            None => false,
        }) && pod.spec.as_ref().is_some_and(|actual| {
            actual.runtime_class_name == requires.runtime_class_name
                && (!self.nvidia_pool
                    || (actual
                        .node_selector
                        .as_ref()
                        .and_then(|selector| selector.get(NVIDIA_POOL_LABEL))
                        .is_some_and(|value| value == NVIDIA_POOL_VALUE)
                        && actual
                            .scheduler_name
                            .as_deref()
                            .is_none_or(|name| name == "default-scheduler")))
                && actual.automount_service_account_token == Some(false)
                && actual.enable_service_links == Some(false)
                && actual.restart_policy == requires.restart_policy
                && (!self.supervised_agent
                    || actual.termination_grace_period_seconds
                        == requires.termination_grace_period_seconds)
                && actual.security_context == requires.security_context
                && actual.host_network != Some(true)
                && actual.host_pid != Some(true)
                && actual.host_ipc != Some(true)
                && actual.share_process_namespace != Some(true)
                && actual.resource_claims.as_ref().is_none_or(Vec::is_empty)
                && actual.resources.is_none()
                && growth::matches(
                    requires.volumes.as_deref().unwrap_or_default(),
                    actual.volumes.as_deref().unwrap_or_default(),
                    self.growth,
                )
                && actual.init_containers.as_deref().unwrap_or_default()
                    == requires.init_containers.as_deref().unwrap_or_default()
                && actual
                    .ephemeral_containers
                    .as_ref()
                    .is_none_or(Vec::is_empty)
                && actual.containers == requires.containers
        })
    }
}

pub(crate) fn restricted_container() -> SecurityContext {
    SecurityContext {
        allow_privilege_escalation: Some(false),
        read_only_root_filesystem: Some(true),
        capabilities: Some(Capabilities {
            add: None,
            drop: Some(vec!["ALL".into()]),
        }),
        ..Default::default()
    }
}

fn has_uid(meta: &ObjectMeta, uid: &str) -> bool {
    !uid.is_empty() && meta.uid.as_deref() == Some(uid)
}

pub(crate) fn dns_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 253
        && value.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        })
}

pub(crate) fn digest_pinned(image: &str) -> bool {
    image.rsplit_once("@sha256:").is_some_and(|(name, hash)| {
        !name.is_empty()
            && name.len() <= 255
            && name
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"./_:-".contains(&c))
            && hash.len() == 64
            && lower_hex(hash)
    })
}

pub(crate) fn valid_volume_mounts(spec: &AllocationSpec, scope: &Scope) -> bool {
    spec.volume_mounts.is_empty()
        || (spec.submission_id.is_some()
            && spec.supervised_agent
            && spec.confirm_native_exit
            && spec.host_task_limit.is_some()
            && spec.activate
            && spec.isolation == Isolation::Gvisor
            && crate::volume::mount_set_valid(scope, &spec.volume_mounts))
}

fn lower_hex(value: &str) -> bool {
    value
        .bytes()
        .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

async fn record(
    api: &Api<PodAllocation>,
    allocation: &mut PodAllocation,
    intent: &Intent,
    pod: &Pod,
) -> Result<(), ReconcileError> {
    let uid = intent.owned_uid(pod)?;
    write_status(api, allocation, AllocationPhase::Recorded, Some(uid)).await
}

async fn write_status(
    api: &Api<PodAllocation>,
    allocation: &mut PodAllocation,
    phase: AllocationPhase,
    pod_uid: Option<String>,
) -> Result<(), ReconcileError> {
    let node_name = allocation
        .status
        .as_ref()
        .and_then(|status| status.node_name.clone());
    let termination = allocation
        .status
        .as_ref()
        .and_then(|status| status.termination.clone());
    let native_binding = allocation
        .status
        .as_ref()
        .and_then(|status| status.native_binding.clone());
    let volume_mounts_collected =
        phase == AllocationPhase::Collected && !allocation.spec.volume_mounts.is_empty();
    let previous = allocation.status.as_ref();
    let kata_binding = previous.and_then(|status| status.kata_binding.clone());
    let kata_workload_id = previous.and_then(|status| status.kata_workload_id.clone());
    let kata_collection = previous.and_then(|status| status.kata_collection);
    replace_status(
        api,
        allocation,
        AllocationStatus {
            phase,
            pod_uid,
            node_name,
            native_binding,
            termination,
            kata_binding,
            kata_workload_id,
            kata_collection,
            volume_mounts_collected,
        },
    )
    .await
}

async fn replace_status(
    api: &Api<PodAllocation>,
    allocation: &mut PodAllocation,
    status: AllocationStatus,
) -> Result<(), ReconcileError> {
    let mut next = allocation.clone();
    next.status = Some(status);
    if next
        .metadata
        .resource_version
        .as_deref()
        .is_none_or(str::is_empty)
    {
        return Err(ReconcileError::Ownership);
    }
    let persisted = api
        .replace_status(&next.name_any(), &PostParams::default(), &next)
        .await?;
    if persisted.uid() != next.uid() || persisted.status != next.status {
        return Err(ReconcileError::Ownership);
    }
    *allocation = persisted;
    Ok(())
}

async fn set_finalizers(
    api: &Api<PodAllocation>,
    allocation: &PodAllocation,
    finalizers: Vec<String>,
) -> Result<PodAllocation, ReconcileError> {
    let resource_version = allocation
        .resource_version()
        .filter(|version| !version.is_empty())
        .ok_or(ReconcileError::Ownership)?;
    Ok(api
        .patch(
            &allocation.name_any(),
            &PatchParams::default(),
            &Patch::Merge(json!({"metadata": {
                "uid": allocation.uid(),
                "resourceVersion": resource_version,
                "finalizers": finalizers,
            }})),
        )
        .await?)
}
