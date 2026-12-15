use std::collections::BTreeMap;

use k8s_openapi::{
    api::{
        admissionregistration::v1::{
            MatchCondition, MatchResources, NamedRuleWithOperations, ValidatingAdmissionPolicy,
            ValidatingAdmissionPolicyBinding, ValidatingAdmissionPolicyBindingSpec,
            ValidatingAdmissionPolicySpec, Validation,
        },
        core::v1::Pod,
    },
    apimachinery::pkg::apis::meta::v1::LabelSelector,
};
use kube::{
    Api, ResourceExt,
    api::{ObjectMeta, Patch, PatchParams, PostParams},
};
use serde_json::{Value, json};

use crate::{
    ReconcileError, Scope,
    guard::{GUARD_COMMAND, GUARD_NAME, KATA_GUARD_NAME},
    operator_identity,
    reservation::{
        ACTIVATE_ANNOTATION, EXIT_ANNOTATION, EXIT_FINALIZER, EXIT_MODE, GATE, GENERATION_LABEL,
        GROUP, INSTALLATION_LABEL, KATA_DETACHED_MODE, KATA_EXIT_MODE, LOOPBACK_MODE,
        RELEASE_UID_ANNOTATION, SANDBOX_LABEL,
    },
    supervisor::{
        AGENT_ANNOTATION, AGENT_BINARY, AGENT_CAPS, AGENT_ENV, AGENT_MODE, AGENT_READY,
        GUEST_TASK_FLAG,
    },
};

const GATE_REQUIRED: &str = "GoldenHoop reservation must remain unbound with its scheduling gate";
const IDENTITY_REQUIRED: &str = "GoldenHoop reservation identity does not match this installation";
const OWNERSHIP_IMMUTABLE: &str = "GoldenHoop reservation ownership cannot change";
const EXIT_HOLD_REQUIRED: &str = "GoldenHoop native exit requires its original Pod hold";
const AGENT_SHAPE_REQUIRED: &str = "GoldenHoop agent requires its approved supervisor shape";
const KATA_GUARD_REQUIRED: &str = "GoldenHoop Kata reservation requires its pinned startup guard";
pub(crate) const GPU_SHAPE_REQUIRED: &str =
    "GoldenHoop GPU devices require the scoped gVisor workload";

fn policy_name(scope: &Scope) -> String {
    format!(
        "goldenhoop-reservation-gate-{}",
        scope.installation_id.simple()
    )
}

fn binding_name(scope: &Scope) -> String {
    format!("{}-deny", policy_name(scope))
}

/// Guard reservations and permit release only for the selected loopback shape.
pub fn operator_admission(scope: &Scope) -> Result<Value, ReconcileError> {
    reservation_admission(scope, false)
}

/// The packaged installation owns a dedicated namespace. In particular,
/// a namespace using Baseline for its supervisor cannot accept unrelated Pods.
pub(crate) fn dedicated_operator_admission(scope: &Scope) -> Result<Value, ReconcileError> {
    reservation_admission(scope, true)
}

fn reservation_admission(scope: &Scope, dedicated: bool) -> Result<Value, ReconcileError> {
    scope.validate()?;
    // The API's CEL namespace view does not expose metadata.uid. The
    // reconciler checks the namespace UID against the actual API object.
    let namespace = json!(scope.namespace);
    let install = json!(scope.installation_id);
    let runtime_classes = json!(scope.runtime_classes.keys().collect::<Vec<_>>());
    let user = json!(format!(
        "system:serviceaccount:{}:{}",
        scope.namespace,
        operator_identity(scope)
    ));
    let installation = |variable: &str| {
        format!(
            "has({variable}.metadata.labels) && '{INSTALLATION_LABEL}' in {variable}.metadata.labels && {variable}.metadata.labels['{INSTALLATION_LABEL}'] == {install}"
        )
    };
    let annotation = |variable: &str, key: &str| {
        format!(
            "has({variable}.metadata.annotations) && '{key}' in {variable}.metadata.annotations"
        )
    };
    let activation = |variable: &str, mode: &str| {
        format!(
            "({}) && {variable}.metadata.annotations['{ACTIVATE_ANNOTATION}'] == '{mode}'",
            annotation(variable, ACTIVATE_ANNOTATION)
        )
    };
    let gate = |variable: &str| {
        format!(
            "has({variable}.spec.schedulingGates) && size({variable}.spec.schedulingGates) == 1 && {variable}.spec.schedulingGates[0].name == '{GATE}'"
        )
    };
    let no_gate = |variable: &str| {
        format!(
            "!has({variable}.spec.schedulingGates) || size({variable}.spec.schedulingGates) == 0"
        )
    };
    let unbound = "!has(object.spec.nodeName) || object.spec.nodeName == ''";
    let marker = activation("object", LOOPBACK_MODE);
    let previous_marker = activation("oldObject", LOOPBACK_MODE);
    let kata = activation("object", KATA_DETACHED_MODE);
    let previous_kata = activation("oldObject", KATA_DETACHED_MODE);
    let received = annotation("object", RELEASE_UID_ANNOTATION);
    let exit_marker = |object: &str, mode: &str| {
        format!(
            "({}) && {object}.metadata.annotations['{EXIT_ANNOTATION}'] == '{mode}'",
            annotation(object, EXIT_ANNOTATION),
        )
    };
    let hold = |object: &str| {
        format!(
            "has({object}.metadata.finalizers) && {object}.metadata.finalizers.exists(f, f == '{EXIT_FINALIZER}')"
        )
    };
    let exit = exit_marker("object", EXIT_MODE);
    let kata_exit = exit_marker("object", KATA_EXIT_MODE);
    let held = hold("object");
    let old_exit = exit_marker("oldObject", EXIT_MODE);
    let old_kata_exit = exit_marker("oldObject", KATA_EXIT_MODE);
    let old_held = hold("oldObject");
    let required_guard = scope.gvisor_loopback.as_ref().map_or_else(
        || "false".to_owned(),
        |profile| {
            let class = json!(profile.runtime_class);
            let image = json!(profile.guard_image);
            format!(
                "has(object.spec.runtimeClassName) && object.spec.runtimeClassName == {class} &&
                 has(object.spec.initContainers) && size(object.spec.initContainers) == 1 &&
                 object.spec.initContainers[0].name == '{GUARD_NAME}' &&
                 object.spec.initContainers[0].image == {image} &&
                 has(object.spec.initContainers[0].command) &&
                 object.spec.initContainers[0].command == ['/goldenhoop-kube-guard']"
            )
        },
    );
    let kata_guard = scope.kata_detached.as_ref().map_or_else(
        || "false".to_owned(),
        |profile| {
            let class = json!(profile.runtime_class);
            let image = json!(profile.guard_image);
            format!(
                "has(object.spec.runtimeClassName) && object.spec.runtimeClassName == {class} &&
                 has(object.spec.initContainers) && size(object.spec.initContainers) == 1 &&
                 object.spec.initContainers.all(c,
                   c.name == '{KATA_GUARD_NAME}' && c.image == {image} &&
                   has(c.command) && c.command == ['{GUARD_COMMAND}'] &&
                   has(c.args) && c.args == ['kata-hold'] &&
                   has(c.securityContext) &&
                   (!has(c.securityContext.privileged) || !c.securityContext.privileged) &&
                   has(c.securityContext.allowPrivilegeEscalation) && !c.securityContext.allowPrivilegeEscalation &&
                   has(c.securityContext.readOnlyRootFilesystem) && c.securityContext.readOnlyRootFilesystem &&
                   has(c.securityContext.capabilities) && c.securityContext.capabilities.drop == ['ALL'] &&
                   (!has(c.securityContext.capabilities.add) || size(c.securityContext.capabilities.add) == 0) &&
                   (!has(c.env) || size(c.env) == 0) && (!has(c.envFrom) || size(c.envFrom) == 0) &&
                   (!has(c.volumeMounts) || size(c.volumeMounts) == 0) &&
                   (!has(c.volumeDevices) || size(c.volumeDevices) == 0) &&
                   !has(c.restartPolicy) && !has(c.lifecycle))"
            )
        },
    );
    let agent_marker = |object: &str| {
        format!(
            "({}) && {object}.metadata.annotations['{AGENT_ANNOTATION}'] == '{AGENT_MODE}'",
            annotation(object, AGENT_ANNOTATION),
        )
    };
    let agent = agent_marker("object");
    let old_agent = agent_marker("oldObject");
    let agent_shape = |predicate: String, args: Value| {
        let caps = json!(AGENT_CAPS);
        format!("has(object.spec.securityContext) && has(object.spec.securityContext.runAsUser) &&
                      object.spec.securityContext.runAsUser == 0 &&
                      (!has(object.spec.hostNetwork) || !object.spec.hostNetwork) &&
                      (!has(object.spec.hostPID) || !object.spec.hostPID) &&
                      (!has(object.spec.hostIPC) || !object.spec.hostIPC) &&
                      size(object.spec.containers) == 1 && object.spec.containers.all(c,
                        c.name == 'workload' && {predicate} &&
                        has(c.command) && c.command == ['{AGENT_BINARY}'] &&
                        has(c.args) && c.args == {args} &&
                        has(c.env) && size(c.env) == 1 &&
                        c.env[0].name == '{AGENT_ENV}' && c.env[0].value == '1' &&
                        has(c.securityContext) &&
                        has(c.securityContext.allowPrivilegeEscalation) && !c.securityContext.allowPrivilegeEscalation &&
                        has(c.securityContext.readOnlyRootFilesystem) && c.securityContext.readOnlyRootFilesystem &&
                        has(c.securityContext.capabilities) &&
                        c.securityContext.capabilities.add == {caps} &&
                        c.securityContext.capabilities.drop == ['ALL'])")
    };
    let gvisor_agent = scope.agent_image.as_ref().map_or_else(
        || "false".into(),
        |image| {
            format!(
                "({marker}) && ({exit}) && ({held}) && ({required_guard}) && ({})",
                agent_shape(
                    if scope.environments.is_empty() {
                        format!("c.image == {}", json!(image))
                    } else {
                        let pinned: Vec<_> = std::iter::once(image)
                            .chain(scope.environments.values())
                            .collect();
                        format!("c.image in {}", json!(pinned))
                    },
                    json!(["serve"])
                )
            )
        },
    );
    let kata_agent = scope
        .kata_detached
        .as_ref()
        .and_then(|profile| profile.agent.as_ref())
        .map_or_else(
            || "false".into(),
            |agent| {
                format!(
                    "({kata}) && ({kata_exit}) && ({held}) && ({kata_guard}) && ({}) &&
            has(object.spec.initContainers[0].securityContext.runAsNonRoot) &&
            object.spec.initContainers[0].securityContext.runAsNonRoot &&
            has(object.spec.initContainers[0].securityContext.runAsUser) &&
            object.spec.initContainers[0].securityContext.runAsUser == {} &&
            has(object.spec.initContainers[0].securityContext.runAsGroup) &&
            object.spec.initContainers[0].securityContext.runAsGroup == {} &&
            object.spec.containers.all(c, has(c.readinessProbe) && has(c.readinessProbe.exec) &&
              c.readinessProbe.exec.command == ['{AGENT_BINARY}', '{AGENT_READY}'] &&
              !has(c.livenessProbe) && !has(c.startupProbe) && !has(c.lifecycle))",
                    agent_shape(
                        format!("c.image == {}", json!(&agent.image)),
                        json!(["serve", GUEST_TASK_FLAG, agent.guest_task_limit.to_string()])
                    ),
                    crate::reservation::USER,
                    crate::reservation::USER,
                )
            },
        );
    let agent_template = format!("({gvisor_agent}) || ({kata_agent})");
    let mut gate_rule = format!("(({unbound}) && ({}) && !({received}))", gate("object"));
    if scope.gvisor_loopback.is_some() {
        gate_rule.push_str(&format!(
            " || (oldObject != null && ({marker}) && ({}) && ({received}) &&
                   object.metadata.annotations['{RELEASE_UID_ANNOTATION}'] == object.metadata.uid &&
                   (({} && ({unbound}) && request.userInfo.username == {user} && ({required_guard}) &&
                     !has(oldObject.metadata.deletionTimestamp)) || ({})))",
            no_gate("object"), gate("oldObject"), no_gate("oldObject"),
        ));
    }
    if scope.kata_detached.is_some() {
        gate_rule.push_str(&format!(
            " || (oldObject != null && ({kata}) && ({kata_exit}) && ({}) && ({received}) &&
                   object.metadata.annotations['{RELEASE_UID_ANNOTATION}'] == object.metadata.uid &&
                   (({} && ({unbound}) && ({held}) && ({kata_guard}) &&
                     request.userInfo.username == {user} && !has(oldObject.metadata.deletionTimestamp))
                    || ({})))",
            no_gate("object"), gate("oldObject"), no_gate("oldObject"),
        ));
    }
    let dedicated_creates = if dedicated {
        "request.operation == 'CREATE' || "
    } else {
        ""
    };
    let mut exact_scope = ValidatingAdmissionPolicy {
        metadata: ObjectMeta { name: Some(policy_name(scope)), ..ObjectMeta::default() },
        spec: Some(ValidatingAdmissionPolicySpec {
            failure_policy: Some("Fail".into()),
            match_constraints: Some(MatchResources {
                match_policy: Some("Exact".into()),
                namespace_selector: Some(LabelSelector {
                    match_labels: Some(BTreeMap::from([(
                        "kubernetes.io/metadata.name".into(),
                        scope.namespace.clone(),
                    )])),
                    ..LabelSelector::default()
                }),
                resource_rules: Some(vec![NamedRuleWithOperations {
                    api_groups: Some(vec![String::new()]),
                    api_versions: Some(vec!["v1".into()]),
                    operations: Some(vec!["CREATE".into(), "UPDATE".into()]),
                    resources: Some(vec!["pods".into(), "pods/ephemeralcontainers".into()]),
                    scope: Some("Namespaced".into()),
                    ..NamedRuleWithOperations::default()
                }]),
                ..MatchResources::default()
            }),
            match_conditions: Some(vec![MatchCondition {
                name: "goldenhoop-reservation".into(),
                expression: format!(
                    "{dedicated_creates}request.userInfo.username == {user} || ({}) || (oldObject != null && ({}))",
                    installation("object"),
                    installation("oldObject"),
                ),
            }]),
            validations: Some(vec![
                deny(gate_rule, GATE_REQUIRED),
                deny(crate::gpu::pod_gpu_rule(scope, &marker, &agent), GPU_SHAPE_REQUIRED),
                deny(format!(
                        "request.namespace == {namespace} &&
                     ({}) &&
                     '{SANDBOX_LABEL}' in object.metadata.labels &&
                     object.metadata.labels['{SANDBOX_LABEL}'].matches('^[0-9a-f]{{8}}-[0-9a-f]{{4}}-[0-9a-f]{{4}}-[0-9a-f]{{4}}-[0-9a-f]{{12}}$') &&
                     '{GENERATION_LABEL}' in object.metadata.labels &&
                     object.metadata.labels['{GENERATION_LABEL}'].matches('^[1-9][0-9]{{0,15}}$') &&
                     int(object.metadata.labels['{GENERATION_LABEL}']) <= 9007199254740991 &&
                     object.metadata.name == 'ghp-' + object.metadata.labels['{SANDBOX_LABEL}'].replace('-', '') &&
                     has(object.metadata.ownerReferences) && size(object.metadata.ownerReferences) == 1 &&
                     object.metadata.ownerReferences.all(ref,
                         ref.apiVersion == '{GROUP}/v1alpha1' && ref.kind == 'PodAllocation' &&
                         ref.name == object.metadata.name && ref.uid != '' &&
                         has(ref.controller) && ref.controller) &&
                     has(object.spec.runtimeClassName) &&
                     object.spec.runtimeClassName in {runtime_classes} &&
                     has(object.spec.automountServiceAccountToken) &&
                     !object.spec.automountServiceAccountToken",
                    installation("object"),
                ), IDENTITY_REQUIRED),
                deny(format!(
                    "oldObject == null ||
                     (({}) &&
                      object.metadata.labels['{SANDBOX_LABEL}'] == oldObject.metadata.labels['{SANDBOX_LABEL}'] &&
                      object.metadata.labels['{GENERATION_LABEL}'] == oldObject.metadata.labels['{GENERATION_LABEL}'] &&
                      object.metadata.ownerReferences == oldObject.metadata.ownerReferences &&
                      object.spec.runtimeClassName == oldObject.spec.runtimeClassName)",
                    installation("oldObject"),
                ), OWNERSHIP_IMMUTABLE),
                deny(format!("oldObject != null || !({marker}) || ({required_guard})"),
                    "GoldenHoop activation requires its pinned init guard"),
                deny(format!("oldObject != null || !({kata}) || ({kata_guard})"), KATA_GUARD_REQUIRED),
                deny(format!("!({marker}) ||
                    (!object.metadata.annotations.exists(key, key.startsWith('dev.gvisor.')) &&
                     (!has(object.spec.ephemeralContainers) || size(object.spec.ephemeralContainers) == 0))"),
                    "GoldenHoop activation cannot override its runtime or add debug containers"),
                deny(format!("!({kata}) ||
                    (!object.metadata.annotations.exists(key, key.startsWith('io.katacontainers.')) &&
                     (!has(object.spec.ephemeralContainers) || size(object.spec.ephemeralContainers) == 0))"),
                    "GoldenHoop Kata reservation cannot override its runtime or add debug containers"),
                deny(format!("oldObject == null ||
                    (({previous_marker}) == ({marker}) && ({previous_kata}) == ({kata}) &&
                     (!(({marker}) || ({kata})) ||
                     (object.spec.initContainers == oldObject.spec.initContainers &&
                      object.spec.containers == oldObject.spec.containers)))"),
                    "GoldenHoop activation intent and container specifications are immutable"),
                deny(format!("(oldObject == null && ((({exit}) || ({kata_exit})) == ({held})) &&
                      (!({exit}) || ({marker})) && (!({kata_exit}) || (({kata}) && request.userInfo.username == {user}))) ||
                     (oldObject != null && (({exit}) == ({old_exit})) && (({kata_exit}) == ({old_kata_exit})) &&
                      ((({held}) == ({old_held})) ||
                      (({old_held}) && !({held}) && request.userInfo.username == {user} &&
                       has(oldObject.metadata.deletionTimestamp) &&
                       (!has(oldObject.spec.nodeName) || oldObject.spec.nodeName == '' ||
                        (has(oldObject.status) && has(oldObject.status.phase) &&
                         oldObject.status.phase in ['Succeeded', 'Failed'])))))"), EXIT_HOLD_REQUIRED),
                deny(format!("(!({}) || ({agent})) &&
                       (oldObject == null || (({agent}) == ({old_agent}))) &&
                       (!( {agent} ) ||
                        ((oldObject == null || ({}) && ({})) && request.userInfo.username == {user} &&
                         ({agent_template})) ||
                        (oldObject != null && !(({}) && ({}))))",
                    annotation("object", AGENT_ANNOTATION),
                    gate("oldObject"), no_gate("object"),
                    gate("oldObject"), no_gate("object"),
                ), AGENT_SHAPE_REQUIRED),
            ]),
            ..ValidatingAdmissionPolicySpec::default()
        }),
        ..ValidatingAdmissionPolicy::default()
    };
    if scope.gvisor_loopback.is_some() && !scope.environments.is_empty() {
        let spec = exact_scope.spec.as_mut().expect("policy spec");
        let rules = spec
            .match_constraints
            .as_mut()
            .and_then(|m| m.resource_rules.as_mut())
            .expect("pod policy");
        rules[0]
            .resources
            .as_mut()
            .expect("pod resources")
            .push("pods/resize".into());
        let images = json!(scope.environments.values().collect::<Vec<_>>());
        // The resize subresource can also change resource requests. Pin
        // container specs and all volumes except the single workspace tmpfs.
        spec.validations.as_mut().expect("pod validations").push(deny(format!(
            "!has(request.subResource) || request.subResource != 'resize' || (oldObject != null && request.userInfo.username == {user} &&
             ({marker}) && ({received}) && ({agent}) && !has(oldObject.metadata.deletionTimestamp) &&
             size(object.spec.containers) == 1 && object.spec.containers[0].image in {images} &&
             oldObject.spec.containers == object.spec.containers &&
             oldObject.spec.initContainers == object.spec.initContainers &&
             !has(object.spec.resources) && !has(oldObject.spec.resources) &&
             object.spec.volumes.filter(v,v.name != 'agent-workspace') ==
               oldObject.spec.volumes.filter(v,v.name != 'agent-workspace') &&
             object.spec.volumes.exists_one(v,v.name == 'agent-workspace' &&
                has(v.emptyDir) && v.emptyDir.medium == 'Memory' &&
                quantity(dyn(v.emptyDir).sizeLimit).compareTo(quantity('4Gi')) <= 0 &&
                quantity(dyn(v.emptyDir).sizeLimit).compareTo(quantity(dyn(object.spec.containers[0].resources).limits['memory'])) <= 0 &&
                quantity(dyn(v.emptyDir).sizeLimit).compareTo(quantity(dyn(oldObject.spec.volumes.filter(p,p.name == 'agent-workspace')[0].emptyDir).sizeLimit)) > 0))"),
             "Only the reservation operator may increase developer tmpfs size within the original budget"));
    }
    if dedicated {
        exact_scope
            .spec
            .as_mut()
            .and_then(|spec| spec.validations.as_mut())
            .expect("reservation policy validations")
            .insert(
                0,
                deny(
                    format!("request.operation != 'CREATE' || request.userInfo.username == {user}"),
                    "The dedicated GoldenHoop namespace accepts Pods only from its operator",
                ),
            );
    }
    let binding = ValidatingAdmissionPolicyBinding {
        metadata: ObjectMeta {
            name: Some(binding_name(scope)),
            ..ObjectMeta::default()
        },
        spec: ValidatingAdmissionPolicyBindingSpec {
            policy_name: policy_name(scope),
            validation_actions: vec!["Deny".into()],
            ..ValidatingAdmissionPolicyBindingSpec::default()
        },
    };
    Ok(json!({"apiVersion": "v1", "kind": "List", "items": [exact_scope, binding]}))
}

fn deny(expression: String, message: &str) -> Validation {
    Validation {
        expression,
        message: Some(message.into()),
        reason: Some("Forbidden".into()),
        ..Validation::default()
    }
}

/// Confirm actual admission, not just the existence of the manifest.
/// Neither request can create a resource. Only the exact denial for this
/// policy and binding establishes that the API is keeping the gate.
pub(crate) async fn prove_admission(
    scope: &Scope,
    pods: &Api<Pod>,
    gated: &Pod,
) -> Result<Pod, ReconcileError> {
    let params = PostParams {
        dry_run: true,
        ..PostParams::default()
    };
    let mut ungated = gated.clone();
    ungated
        .spec
        .as_mut()
        .ok_or(ReconcileError::Intent)?
        .scheduling_gates = None;
    match pods.create(&params, &ungated).await {
        Err(kube::Error::Api(response)) if gate_denied(scope, &response) => {}
        Err(error) if !matches!(error, kube::Error::Api(_)) => return Err(error.into()),
        _ => return Err(ReconcileError::AdmissionUnverified),
    }
    if gated.finalizers().iter().any(|f| f == EXIT_FINALIZER) {
        let mut unheld = gated.clone();
        unheld.metadata.finalizers = None;
        match pods.create(&params, &unheld).await {
            Err(kube::Error::Api(response)) if denied_by(scope, &response, EXIT_HOLD_REQUIRED) => {}
            Err(error) if !matches!(error, kube::Error::Api(_)) => return Err(error.into()),
            _ => return Err(ReconcileError::AdmissionUnverified),
        }
    }
    if gated
        .annotations()
        .get(ACTIVATE_ANNOTATION)
        .map(String::as_str)
        == Some(KATA_DETACHED_MODE)
    {
        let mut wrong_guard = gated.clone();
        let Some([guard]) = wrong_guard
            .spec
            .as_mut()
            .and_then(|spec| spec.init_containers.as_deref_mut())
        else {
            return Err(ReconcileError::Intent);
        };
        guard.args = Some(vec!["not-the-kata-startup-guard".into()]);
        match pods.create(&params, &wrong_guard).await {
            Err(kube::Error::Api(response)) if denied_by(scope, &response, KATA_GUARD_REQUIRED) => {
            }
            Err(error) if !matches!(error, kube::Error::Api(_)) => return Err(error.into()),
            _ => return Err(ReconcileError::AdmissionUnverified),
        }
    }
    if gated.annotations().contains_key(AGENT_ANNOTATION) {
        let mut crossed = gated.clone();
        let Some([workload]) = crossed
            .spec
            .as_mut()
            .map(|spec| spec.containers.as_mut_slice())
        else {
            return Err(ReconcileError::Intent);
        };
        workload.args = Some(vec!["not-the-supervisor".into()]);
        match pods.create(&params, &crossed).await {
            Err(kube::Error::Api(response))
                if denied_by(scope, &response, AGENT_SHAPE_REQUIRED) => {}
            Err(error) if !matches!(error, kube::Error::Api(_)) => return Err(error.into()),
            _ => return Err(ReconcileError::AdmissionUnverified),
        }
    }
    Ok(pods.create(&params, gated).await?)
}

pub(crate) fn nvidia_shape_denied(scope: &Scope, response: &kube::core::Status) -> bool {
    denied_by(scope, response, GPU_SHAPE_REQUIRED)
}

pub(crate) fn gate_denied(scope: &Scope, response: &kube::core::Status) -> bool {
    denied_by(scope, response, GATE_REQUIRED)
}

fn denied_by(scope: &Scope, response: &kube::core::Status, message: &str) -> bool {
    response.code == 403
        && response.message.contains(&policy_name(scope))
        && response.message.contains(&binding_name(scope))
        && response.message.contains(message)
}

pub(crate) fn release_patch(pod: &Pod, receipt: &str) -> Result<Value, ReconcileError> {
    let uid = pod
        .uid()
        .filter(|uid| !uid.is_empty())
        .ok_or(ReconcileError::Ownership)?;
    let version = pod
        .resource_version()
        .filter(|version| !version.is_empty())
        .ok_or(ReconcileError::Ownership)?;
    Ok(json!({
        "metadata": {"uid": uid, "resourceVersion": version, "annotations": {(RELEASE_UID_ANNOTATION): receipt}},
        "spec": {"schedulingGates": []}
    }))
}

pub(crate) async fn prove_release(
    scope: &Scope,
    pods: &Api<Pod>,
    pod: &Pod,
    patch: &Value,
) -> Result<Pod, ReconcileError> {
    let dry = PatchParams {
        dry_run: true,
        ..PatchParams::default()
    };
    let name = pod.name_any();
    let denied = release_patch(pod, "invalid-release-receipt")?;
    match pods.patch(&name, &dry, &Patch::Merge(denied)).await {
        Err(kube::Error::Api(response)) if gate_denied(scope, &response) => {}
        Err(kube::Error::Api(response)) if response.code == 409 => {
            return Err(kube::Error::Api(response).into());
        }
        Err(error) if !matches!(error, kube::Error::Api(_)) => return Err(error.into()),
        _ => return Err(ReconcileError::AdmissionUnverified),
    }
    Ok(pods.patch(&name, &dry, &Patch::Merge(patch)).await?)
}
