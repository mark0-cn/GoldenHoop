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

fn guarded_profile(
    scope: &Scope,
    isolation: &str,
    runtime_class: &str,
    guard_image: &str,
) -> String {
    let class = json!(runtime_class);
    let uid = json!(scope.runtime_classes[runtime_class]);
    let guard = json!(guard_image);
    format!(
        "object.spec.isolation == '{isolation}' &&
         object.spec.runtimeClass == {class} && object.spec.runtimeClassUid == {uid} &&
         has(object.spec.loopbackGuardImage) && object.spec.loopbackGuardImage == {guard}"
    )
}

/// Install this before the writer account. The writer can submit an intent
/// and acknowledge its final observation, but it cannot release a live hold
/// or edit an unrelated object's state.
pub fn control_admission(scope: &Scope) -> Result<Value, ReconcileError> {
    scope.validate()?;
    let mut profiles = Vec::new();
    if let Some(gvisor) = &scope.gvisor_loopback {
        let guarded = guarded_profile(scope, "gvisor", &gvisor.runtime_class, &gvisor.guard_image);
        let gpu =
            scope
                .gvisor_nvidia
                .as_ref()
                .and_then(|gpu| {
                    scope.agent_image.as_ref().map(|image| {
                let image = json!(image);
                let max_devices = gpu.max_devices;
                format!(" || (object.spec.gpuCount >= 1 && object.spec.gpuCount <= {max_devices} &&
                           has(object.spec.hostTaskLimit) && has(object.spec.confirmNativeExit) &&
                           object.spec.confirmNativeExit && has(object.spec.supervisedAgent) &&
                           object.spec.supervisedAgent && object.spec.image == {image})")
            })
                })
                .unwrap_or_default();
        profiles.push(format!("({guarded} && (!has(object.spec.gpuCount){gpu}))"));
    }
    if let Some(kata) = &scope.kata_detached
        && let Some(agent) = &kata.agent
    {
        let guarded = guarded_profile(scope, "kata", &kata.runtime_class, &kata.guard_image);
        let image = json!(agent.image);
        let limit = agent.guest_task_limit;
        profiles.push(format!(
            "({guarded} && object.spec.confirmNativeExit && object.spec.supervisedAgent &&
               object.spec.image == {image} && has(object.spec.guestTaskLimit) &&
               object.spec.guestTaskLimit == {limit} && !has(object.spec.hostTaskLimit) &&
               !has(object.spec.gpuCount) &&
               (!has(object.spec.volumeMounts) || size(object.spec.volumeMounts) == 0))"
        ));
    }
    if profiles.is_empty() {
        return Err(ReconcileError::Isolation);
    }
    let profile_match = profiles.join(" || ");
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

    let create = format!(
        "request.operation != 'CREATE' ||
         (({is_writer}) && request.namespace == {namespace} && ({new_managed}) &&
          object.spec.submissionId != '00000000-0000-0000-0000-000000000000' &&
          object.spec.sandboxId != '00000000-0000-0000-0000-000000000000' &&
          object.metadata.name == 'ghp-' + object.spec.sandboxId.replace('-', '') &&
          object.spec.activate && ({profile_match}) &&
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
    use crate::reservation::growth::{PREVIOUS, TARGET};
    let no_request = |who: &str| {
        format!(
            "(!has({who}.metadata.annotations) || (!('{PREVIOUS}' in {who}.metadata.annotations) && !('{TARGET}' in {who}.metadata.annotations)))"
        )
    };
    // A non-development scope has no resize authority. Preserve its previously
    // installed admission expressions byte for byte during a binary upgrade.
    let (create, update) = if scope.gvisor_loopback.is_some() && !scope.environments.is_empty() {
        let images = json!(scope.environments.values().collect::<Vec<_>>());
        let growth=format!(
            "({is_writer}) && ({old_managed}) && ({old_hold}) && ({new_hold}) &&
             !has(oldObject.metadata.deletionTimestamp) &&
             has(oldObject.status) && oldObject.status.phase == 'released' &&
             has(oldObject.status.nativeBinding) && oldObject.spec.isolation == 'gvisor' &&
             oldObject.spec.image in {images} && object.spec == oldObject.spec &&
             {} && {} && {} &&
             has(object.metadata.annotations) &&
             object.metadata.annotations['{PREVIOUS}'].matches('^[1-9][0-9]{{0,3}}$') &&
             object.metadata.annotations['{TARGET}'].matches('^[1-9][0-9]{{0,3}}$') &&
             int(object.metadata.annotations['{TARGET}']) > int(object.metadata.annotations['{PREVIOUS}']) &&
             int(object.metadata.annotations['{TARGET}']) <= object.spec.memoryMib &&
             int(object.metadata.annotations['{TARGET}']) <= 4096 &&
             (({} && int(object.metadata.annotations['{PREVIOUS}']) == (object.spec.memoryMib < 128 ? 64 : object.spec.memoryMib / 2)) ||
              (has(oldObject.metadata.annotations) && '{TARGET}' in oldObject.metadata.annotations &&
               oldObject.metadata.annotations['{TARGET}'] == object.metadata.annotations['{PREVIOUS}'])) &&
             object.metadata.annotations.all(k,k in ['{PREVIOUS}','{TARGET}'] ||
                 (has(oldObject.metadata.annotations) && k in oldObject.metadata.annotations && object.metadata.annotations[k]==oldObject.metadata.annotations[k])) &&
             (!has(oldObject.metadata.annotations) || oldObject.metadata.annotations.all(k,k in object.metadata.annotations))",
              unchanged("labels"),unchanged("ownerReferences"),unchanged("finalizers"),no_request("oldObject"));
        let create = format!(
            "({create}) && (request.operation != 'CREATE' || ({}))",
            no_request("object")
        );
        let update=format!(
        "request.operation != 'UPDATE' ||
        ((!({is_writer}) && ({old_hold}) == ({new_hold}) &&
          ((({}) && ({})) || (has(oldObject.metadata.annotations) && has(object.metadata.annotations) &&
            '{TARGET}' in oldObject.metadata.annotations && object.metadata.annotations['{TARGET}']==oldObject.metadata.annotations['{TARGET}'] &&
            object.metadata.annotations['{PREVIOUS}']==oldObject.metadata.annotations['{PREVIOUS}']))) ||
        ({acknowledge}) || ({growth}))",no_request("object"),no_request("oldObject"));
        (create, update)
    } else {
        let update = format!(
            "request.operation != 'UPDATE' ||
         ((!({is_writer}) && ({old_hold}) == ({new_hold})) || ({acknowledge}))"
        );
        (create, update)
    };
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
