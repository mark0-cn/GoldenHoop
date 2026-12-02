use k8s_openapi::api::node::v1::RuntimeClass;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::Scope;

pub(crate) const NVIDIA_GPU: &str = "nvidia.com/gpu";
pub(crate) const NVIDIA_POOL_LABEL: &str =
    "goldenhoop.io.node-restriction.kubernetes.io/nvidia-gpu";
pub(crate) const NVIDIA_POOL_VALUE: &str = "true";

/// Administrator opt-in for the pinned gVisor RuntimeClass and its NVIDIA pool.
///
/// Physical NVIDIA GPU acceptance was pending at the M6 merge. The opt-in is
/// for validation until the release gate has verified a signed hardware report.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GvisorNvidia {
    pub max_devices: u32,
}

impl GvisorNvidia {
    pub(crate) fn allows(&self, count: u32) -> bool {
        (1..=goldenhoop_protocol::MAX_SANDBOX_GPUS).contains(&self.max_devices)
            && (1..=self.max_devices).contains(&count)
    }
}

impl Scope {
    pub(crate) fn pins_nvidia_pool(&self, class: &str) -> bool {
        self.gvisor_nvidia.is_some()
            && self
                .gvisor_loopback
                .as_ref()
                .is_some_and(|gvisor| gvisor.runtime_class == class)
    }
}

pub(crate) fn has_nvidia_pool(class: &RuntimeClass) -> bool {
    class
        .scheduling
        .as_ref()
        .and_then(|scheduling| scheduling.node_selector.as_ref())
        .and_then(|selector| selector.get(NVIDIA_POOL_LABEL))
        .is_some_and(|value| value == NVIDIA_POOL_VALUE)
}

pub(crate) fn pod_gpu_rule(scope: &Scope, activation: &str, agent: &str) -> String {
    // NVIDIA resources are absent on guards and ordinary Pods. The operator
    // additionally compares the full admitted container to the CRD intent.
    // The native Pod type checker does not expose Quantity-valued maps.
    // The admission evaluator still receives those Kubernetes objects.
    let requests = "dyn(c.resources).requests";
    let limits = "dyn(c.resources).limits";
    let no_gpu = format!(
        "(!has(c.resources) ||
        ((!has({requests}) || !{requests}.exists(k, k.startsWith('nvidia.com/'))) &&
         (!has({limits}) || !{limits}.exists(k, k.startsWith('nvidia.com/')))))"
    );
    let permitted = scope
        .gvisor_nvidia
        .as_ref()
        .zip(scope.gvisor_loopback.as_ref())
        .map(|(gpu, gvisor)| {
            let class = json!(gvisor.runtime_class);
            let max_devices = gpu.max_devices;
            format!(
                "({activation}) && ({agent}) && c.name == 'workload' &&
          has(object.spec.runtimeClassName) && object.spec.runtimeClassName == {class} &&
          has(object.spec.nodeSelector) && '{NVIDIA_POOL_LABEL}' in object.spec.nodeSelector &&
          object.spec.nodeSelector['{NVIDIA_POOL_LABEL}'] == '{NVIDIA_POOL_VALUE}' &&
          (!has(object.spec.schedulerName) || object.spec.schedulerName == 'default-scheduler') &&
          has(c.resources) && has({requests}) && has({limits}) &&
          '{NVIDIA_GPU}' in {requests} && '{NVIDIA_GPU}' in {limits} &&
          {requests}.all(k, !k.startsWith('nvidia.com/') || k == '{NVIDIA_GPU}') &&
          {limits}.all(k, !k.startsWith('nvidia.com/') || k == '{NVIDIA_GPU}') &&
          {requests}['{NVIDIA_GPU}'] == {limits}['{NVIDIA_GPU}'] &&
          quantity(string({requests}['{NVIDIA_GPU}'])).isInteger() &&
          quantity(string({requests}['{NVIDIA_GPU}'])).asInteger() >= 1 &&
          quantity(string({requests}['{NVIDIA_GPU}'])).asInteger() <= {max_devices}"
            )
        })
        .unwrap_or_else(|| "false".into());
    format!(
        "(!has(object.spec.initContainers) || object.spec.initContainers.all(c, {no_gpu})) &&
       object.spec.containers.all(c, {no_gpu} || ({permitted}))"
    )
}
