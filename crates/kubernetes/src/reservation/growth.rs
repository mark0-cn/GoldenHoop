//! The control identity may only request a bounded change on the existing
//! allocation. Only the operator writes the resize subresource of the same Pod.
use super::*;
use k8s_openapi::api::core::v1::Volume;

pub(crate) const PREVIOUS: &str = "goldenhoop.io/workspace-from-mib";
pub(crate) const TARGET: &str = "goldenhoop.io/workspace-to-mib";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Growth {
    pub from: u32,
    pub to: u32,
}

pub(crate) fn budget(spec: &AllocationSpec, scope: &Scope) -> Option<u32> {
    (spec.isolation == Isolation::Gvisor
        && spec.activate
        && spec.confirm_native_exit
        && spec.supervised_agent
        && spec.submission_id.is_some()
        && spec.gpu_count.is_none()
        && spec.volume_mounts.is_empty()
        && scope.agent_image.as_ref() != Some(&spec.image)
        && scope.environments.values().any(|v| v == &spec.image))
    .then_some(spec.memory_mib)
}

impl Growth {
    pub(crate) fn new(memory: u32, from: u32, to: u32) -> Result<Self, ReconcileError> {
        if from < supervisor::initial_workspace_mib(memory) || to <= from || to > memory {
            return Err(ReconcileError::Intent);
        }
        Ok(Self { from, to })
    }
    pub(crate) fn read(
        allocation: &PodAllocation,
        scope: &Scope,
    ) -> Result<Option<Self>, ReconcileError> {
        let values = allocation.annotations();
        let numeric = |text: &String| {
            text.parse::<u32>()
                .ok()
                .filter(|v| v.to_string() == *text)
                .ok_or(ReconcileError::Intent)
        };
        match (values.get(PREVIOUS), values.get(TARGET)) {
            (None, None) => Ok(None),
            (Some(a), Some(b)) => {
                let memory = budget(&allocation.spec, scope).ok_or(ReconcileError::Intent)?;
                Self::new(memory, numeric(a)?, numeric(b)?).map(Some)
            }
            _ => Err(ReconcileError::Intent),
        }
    }
}

fn at(volumes: &[Volume], mib: u32) -> bool {
    let size = Quantity(supervisor::canonical_mib(mib));
    volumes
        .iter()
        .find(|v| v.name == "agent-workspace")
        .and_then(|v| v.empty_dir.as_ref())
        .is_some_and(|v| {
            v.medium.as_deref() == Some("Memory") && v.size_limit.as_ref() == Some(&size)
        })
}

/// Preserve strict equality of every other volume and mount option, including
/// the original memory medium. During reconciliation only the two recorded
/// capacities may coexist between a request and its kubelet observation.
pub(super) fn matches(expected: &[Volume], actual: &[Volume], change: Option<Growth>) -> bool {
    let Some(g) = change else {
        return expected == actual;
    };
    if !at(actual, g.from) && !at(actual, g.to) {
        return false;
    }
    let mut wanted = expected.to_vec();
    let Some(item) = wanted
        .iter_mut()
        .find(|v| v.name == "agent-workspace")
        .and_then(|v| v.empty_dir.as_mut())
    else {
        return false;
    };
    item.size_limit = Some(Quantity(supervisor::canonical_mib(if at(actual, g.to) {
        g.to
    } else {
        g.from
    })));
    wanted == actual
}

impl Intent {
    pub(super) async fn apply_capacity(
        &self,
        api: &Api<Pod>,
        allocation: &PodAllocation,
        pod: &Pod,
    ) -> Result<(), ReconcileError> {
        let Some(g) = self.growth else { return Ok(()) };
        let volumes = pod
            .spec
            .as_ref()
            .and_then(|s| s.volumes.as_deref())
            .ok_or(ReconcileError::Ownership)?;
        if at(volumes, g.to) {
            return Ok(());
        }
        let binding = allocation
            .status
            .as_ref()
            .and_then(|s| s.native_binding.as_ref())
            .ok_or(ReconcileError::Ownership)?;
        let version = pod
            .resource_version()
            .filter(|v| !v.is_empty())
            .ok_or(ReconcileError::Ownership)?;
        if !at(volumes, g.from)
            || !has_uid(&pod.metadata, &binding.pod_uid)
            || pod.metadata.deletion_timestamp.is_some()
            || allocation.metadata.deletion_timestamp.is_some()
            || Utc::now() >= allocation.spec.expires_at
            || pod.spec.as_ref().and_then(|p| p.node_name.as_deref())
                != Some(binding.node_name.as_str())
        {
            return Err(ReconcileError::Ownership);
        }
        let patch = json!({"metadata":{"uid":binding.pod_uid,"resourceVersion":version},
            "spec":{"volumes":[{"name":"agent-workspace","emptyDir":{"sizeLimit":supervisor::canonical_mib(g.to)}}]}});
        let result = api
            .patch_subresource(
                "resize",
                &self.name,
                &PatchParams::default(),
                &Patch::Strategic(patch),
            )
            .await?;
        if !has_uid(&result.metadata, &binding.pod_uid)
            || !result
                .spec
                .as_ref()
                .and_then(|s| s.volumes.as_deref())
                .is_some_and(|v| at(v, g.to))
        {
            return Err(ReconcileError::ActivationUnverified);
        }
        self.owned_uid(&result)?;
        self.require_released(&result, &allocation.spec)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exactly_the_authorized_sizes_and_volume_are_accepted() {
        let g = Growth::new(2048, 1024, 1536).unwrap();
        assert!(Growth::new(2048, 1024, 2049).is_err());
        assert!(Growth::new(2048, 1024, 1024).is_err());
        assert!(Growth::new(2048, 512, 1536).is_err());
        assert!(Growth::new(16384, 2048, 8192).is_err());
        assert!(Growth::new(16384, 4096, 12288).is_ok());
        assert!(Growth::new(16384, 4096, 16385).is_err());
        let (_, expected) = supervisor::project(&mut Container::default(), None, Some(2048));
        let mut live = expected.clone();
        assert!(matches(&expected, &live, Some(g)));
        live[1].empty_dir.as_mut().unwrap().size_limit = Some(Quantity("1536Mi".into()));
        assert!(!matches(&expected, &live, None));
        assert!(matches(&expected, &live, Some(g)));
        live[2].empty_dir.as_mut().unwrap().size_limit = Some(Quantity("1Gi".into()));
        assert!(!matches(&expected, &live, Some(g)));
        live[2] = expected[2].clone();
        live[1].empty_dir.as_mut().unwrap().medium = None;
        assert!(!matches(&expected, &live, Some(g)));
    }
}
