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
    Api,
    api::{ObjectMeta, PostParams},
};
use serde_json::{Value, json};

use crate::{
    ReconcileError, Scope, operator_identity,
    reservation::{GATE, GENERATION_LABEL, GROUP, INSTALLATION_LABEL, SANDBOX_LABEL},
};

const GATE_REQUIRED: &str = "GoldenHoop reservation must remain unbound with its scheduling gate";
const IDENTITY_REQUIRED: &str = "GoldenHoop reservation identity does not match this installation";
const OWNERSHIP_IMMUTABLE: &str = "GoldenHoop reservation ownership cannot change";

fn policy_name(scope: &Scope) -> String {
    format!(
        "goldenhoop-reservation-gate-{}",
        scope.installation_id.simple()
    )
}

fn binding_name(scope: &Scope) -> String {
    format!("{}-deny", policy_name(scope))
}

/// Administrative admission policy for installations that reserve gated Pods.
/// This manifest deliberately grants no permission to remove the gate.
pub fn operator_admission(scope: &Scope) -> Result<Value, ReconcileError> {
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
    let exact_scope = ValidatingAdmissionPolicy {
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
                    resources: Some(vec!["pods".into()]),
                    scope: Some("Namespaced".into()),
                    ..NamedRuleWithOperations::default()
                }]),
                ..MatchResources::default()
            }),
            match_conditions: Some(vec![MatchCondition {
                name: "goldenhoop-reservation".into(),
                expression: format!(
                    "request.userInfo.username == {user} || ({}) || (oldObject != null && ({}))",
                    installation("object"),
                    installation("oldObject"),
                ),
            }]),
            validations: Some(vec![
                deny(format!(
                    "(!has(object.spec.nodeName) || object.spec.nodeName == '') &&
                     has(object.spec.schedulingGates) && size(object.spec.schedulingGates) == 1 &&
                     object.spec.schedulingGates[0].name == '{GATE}'"
                ), GATE_REQUIRED),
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
            ]),
            ..ValidatingAdmissionPolicySpec::default()
        }),
        ..ValidatingAdmissionPolicy::default()
    };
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
    Ok(pods.create(&params, gated).await?)
}

pub(crate) fn gate_denied(scope: &Scope, response: &kube::core::Status) -> bool {
    response.code == 403
        && response.message.contains(&policy_name(scope))
        && response.message.contains(&binding_name(scope))
        && response.message.contains(GATE_REQUIRED)
}
