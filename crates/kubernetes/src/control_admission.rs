use std::collections::BTreeMap;

use k8s_openapi::{
    api::admissionregistration::v1::{
        MatchCondition, MatchResources, NamedRuleWithOperations, ValidatingAdmissionPolicy,
        ValidatingAdmissionPolicyBinding, ValidatingAdmissionPolicyBindingSpec,
        ValidatingAdmissionPolicySpec, Validation,
    },
    apimachinery::pkg::apis::meta::v1::LabelSelector,
};
use kube::{api::ObjectMeta, core::Status};
use serde_json::{Value, json};

use crate::{
    ReconcileError, Scope,
    control::RECEIPT_HOLD,
    control_identity,
    reservation::{FINALIZER, GROUP},
};

const CREATE_GUARD: &str = "GoldenHoop control allocation requires its original receipt hold";

fn policy_name(scope: &Scope) -> String {
    format!(
        "goldenhoop-control-receipt-{}",
        scope.installation_id.simple()
    )
}

fn managed(variable: &str, installation: &Value) -> String {
    format!(
        "{variable} != null && {variable}.spec.installationId == {installation} &&
         has({variable}.spec.submissionId)"
    )
}

fn includes_hold(variable: &str) -> String {
    format!(
        "has({variable}.metadata.finalizers) &&
         '{RECEIPT_HOLD}' in {variable}.metadata.finalizers"
    )
}

fn unchanged(field: &str) -> String {
    format!(
        "((!has(object.metadata.{field}) && !has(oldObject.metadata.{field})) ||
          (has(object.metadata.{field}) && has(oldObject.metadata.{field}) &&
           object.metadata.{field} == oldObject.metadata.{field}))"
    )
}

fn deny(expression: String, message: &str) -> Validation {
    Validation {
        expression,
        message: Some(message.into()),
        reason: Some("Forbidden".into()),
        ..Default::default()
    }
}

/// Install this before the writer account. The writer can submit an intent
/// and acknowledge its final observation, but it cannot release a live hold
/// or edit an unrelated object's state.
pub fn control_admission(scope: &Scope) -> Result<Value, ReconcileError> {
    scope.validate()?;
    let profile = scope
        .gvisor_loopback
        .as_ref()
        .ok_or(ReconcileError::Isolation)?;
    let name = policy_name(scope);
    let namespace = json!(scope.namespace);
    let install = json!(scope.installation_id);
    let writer = json!(format!(
        "system:serviceaccount:{}:{}",
        scope.namespace,
        control_identity(scope)
    ));
    let is_writer = format!("request.userInfo.username == {writer}");
    let new_managed = managed("object", &install);
    let old_managed = managed("oldObject", &install);
    let new_hold = includes_hold("object");
    let old_hold = includes_hold("oldObject");
    let class = json!(profile.runtime_class);
    let class_uid = json!(scope.runtime_classes[&profile.runtime_class]);
    let guard = json!(profile.guard_image);

    let create = format!(
        "request.operation != 'CREATE' ||
         (({is_writer}) && request.namespace == {namespace} && ({new_managed}) &&
          object.spec.submissionId != '00000000-0000-0000-0000-000000000000' &&
          object.spec.sandboxId != '00000000-0000-0000-0000-000000000000' &&
          object.metadata.name == 'ghp-' + object.spec.sandboxId.replace('-', '') &&
          object.spec.isolation == 'gvisor' && object.spec.activate &&
          object.spec.runtimeClass == {class} && object.spec.runtimeClassUid == {class_uid} &&
          has(object.spec.loopbackGuardImage) && object.spec.loopbackGuardImage == {guard} &&
          (!has(object.metadata.ownerReferences) || size(object.metadata.ownerReferences) == 0) &&
          ({new_hold}) && '{FINALIZER}' in object.metadata.finalizers &&
          size(object.metadata.finalizers) == 2)"
    );
    let acknowledge = format!(
        "({is_writer}) && ({old_managed}) && ({old_hold}) &&
         size(oldObject.metadata.finalizers) == 1 &&
         has(oldObject.metadata.deletionTimestamp) &&
         has(oldObject.status) && oldObject.status.phase == 'collected' &&
         (!has(object.metadata.finalizers) || size(object.metadata.finalizers) == 0) &&
         object.spec == oldObject.spec && {} && {} && {}",
        unchanged("labels"),
        unchanged("annotations"),
        unchanged("ownerReferences")
    );
    let update = format!(
        "request.operation != 'UPDATE' ||
         ((!({is_writer}) && ({old_hold}) == ({new_hold})) || ({acknowledge}))"
    );
    let delete = format!(
        "request.operation != 'DELETE' || !({is_writer}) ||
         (request.namespace == {namespace} && ({old_managed}) && ({old_hold}))"
    );

    let policy = ValidatingAdmissionPolicy {
        metadata: ObjectMeta {
            name: Some(name.clone()),
            ..Default::default()
        },
        spec: Some(ValidatingAdmissionPolicySpec {
            failure_policy: Some("Fail".into()),
            match_constraints: Some(MatchResources {
                match_policy: Some("Exact".into()),
                namespace_selector: Some(LabelSelector {
                    match_labels: Some(BTreeMap::from([(
                        "kubernetes.io/metadata.name".into(),
                        scope.namespace.clone(),
                    )])),
                    ..Default::default()
                }),
                resource_rules: Some(vec![NamedRuleWithOperations {
                    api_groups: Some(vec![GROUP.into()]),
                    api_versions: Some(vec!["v1alpha1".into()]),
                    resources: Some(vec!["podallocations".into()]),
                    operations: Some(vec!["CREATE".into(), "UPDATE".into(), "DELETE".into()]),
                    scope: Some("Namespaced".into()),
                    ..Default::default()
                }]),
                ..Default::default()
            }),
            match_conditions: Some(vec![MatchCondition {
                name: "controlled-allocation".into(),
                expression: format!("({is_writer}) || ({new_managed}) || ({old_managed})"),
            }]),
            validations: Some(vec![
                deny(create, CREATE_GUARD),
                deny(
                    update,
                    "GoldenHoop receipt hold changes only after original collection",
                ),
                deny(
                    delete,
                    "GoldenHoop control cannot delete an unrelated allocation",
                ),
            ]),
            ..Default::default()
        }),
        ..Default::default()
    };
    let binding = ValidatingAdmissionPolicyBinding {
        metadata: ObjectMeta {
            name: Some(format!("{name}-deny")),
            ..Default::default()
        },
        spec: ValidatingAdmissionPolicyBindingSpec {
            policy_name: name,
            validation_actions: vec!["Deny".into()],
            ..Default::default()
        },
    };
    Ok(json!({"apiVersion":"v1", "kind":"List", "items":[policy,binding]}))
}

pub(crate) fn missing_hold_denied(scope: &Scope, response: &Status) -> bool {
    let name = policy_name(scope);
    response.code == 403
        && response.message.contains(CREATE_GUARD)
        && response.message.contains(&name)
        && response.message.contains(&format!("{name}-deny"))
}
