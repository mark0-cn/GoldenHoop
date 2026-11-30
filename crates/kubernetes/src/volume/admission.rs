use serde_json::{Value, json};

use super::*;

pub(super) const CREATE_GUARD: &str =
    "GoldenHoop managed claim requires the scoped original creation and receipt hold";
const PVC_PROTECTION: &str = "kubernetes.io/pvc-protection";

pub fn volume_writer_identity(scope: &KubernetesVolumeScope) -> String {
    format!("goldenhoop-volumes-{}", scope.installation_id.simple())
}

pub fn volume_writer_rbac(scope: &KubernetesVolumeScope) -> Result<Value, VolumeError> {
    scope.validate()?;
    let name = volume_writer_identity(scope);
    let local = json!({"name":name,"namespace":scope.namespace});
    let cluster = json!({"name":name});
    let subject = json!([{"kind":"ServiceAccount","name":name,"namespace":scope.namespace}]);
    let group = "rbac.authorization.k8s.io";
    Ok(json!({
        "apiVersion":"v1","kind":"List","items":[
            {"apiVersion":"v1","kind":"ServiceAccount","metadata":local,
             "automountServiceAccountToken":false},
            {"apiVersion":"rbac.authorization.k8s.io/v1","kind":"Role","metadata":local,
             "rules":[{"apiGroups":[""],"resources":["persistentvolumeclaims"],
                       "verbs":["get","create","patch","delete"]}]},
            {"apiVersion":"rbac.authorization.k8s.io/v1","kind":"ClusterRole","metadata":cluster,
             "rules":[
                 {"apiGroups":[""],"resources":["namespaces"],"resourceNames":[scope.namespace],"verbs":["get"]},
                 {"apiGroups":["storage.k8s.io"],"resources":["storageclasses"],"resourceNames":[scope.storage_class],"verbs":["get"]},
                 {"apiGroups":[""],"resources":["persistentvolumes"],"verbs":["get"]}
             ]},
            {"apiVersion":"rbac.authorization.k8s.io/v1","kind":"RoleBinding","metadata":local,
             "subjects":subject,"roleRef":{"apiGroup":group,"kind":"Role","name":name}},
            {"apiVersion":"rbac.authorization.k8s.io/v1","kind":"ClusterRoleBinding","metadata":cluster,
             "subjects":subject,"roleRef":{"apiGroup":group,"kind":"ClusterRole","name":name}}
        ]
    }))
}

pub(super) fn claim_policy_name(scope: &KubernetesVolumeScope) -> String {
    format!(
        "goldenhoop-managed-claim-{}",
        scope.installation_id.simple()
    )
}

/// Protect the reserved claim names, and prevent any Pod from attaching them
/// until the separate original Pod mount and node collection path is enabled.
pub fn volume_admission(scope: &KubernetesVolumeScope) -> Result<Value, VolumeError> {
    scope.validate()?;
    let ns = json!(scope.namespace);
    let namespace_uid = json!(scope.namespace_uid);
    let install = json!(scope.installation_id);
    let storage = json!(scope.storage_class);
    let subject = json!(format!(
        "system:serviceaccount:{}:{}",
        scope.namespace,
        volume_writer_identity(scope)
    ));
    let writer = format!("request.userInfo.username == {subject}");
    let managed =
        |object: &str| format!("{object} != null && {object}.metadata.name.startsWith('{PREFIX}')");
    let holds = |object: &str| {
        format!("has({object}.metadata.finalizers) && '{HOLD}' in {object}.metadata.finalizers")
    };
    let uid = json!(r"^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$");
    let nonzero = "00000000-0000-0000-0000-000000000000";
    let label = |object: &str, key: &str| format!("{object}.metadata.labels['{key}']");
    let volume = label("object", VOLUME);
    let generation = label("object", GENERATION);
    let creation = label("object", CREATION);
    let owners_empty = |object: &str| {
        format!(
            "!has({object}.metadata.ownerReferences) || size({object}.metadata.ownerReferences) == 0"
        )
    };
    let identity = format!(
        "request.namespace == {ns} && has(object.metadata.labels)
         && size(object.metadata.labels) == 5
         && object.metadata.labels['{INSTALLATION}'] == {install}
         && object.metadata.labels['{NAMESPACE}'] == {namespace_uid}
         && {volume}.matches({uid}) && {volume} != '{nonzero}'
         && {generation}.matches({uid}) && {generation} != '{nonzero}'
         && {creation}.matches({uid}) && {creation} != '{nonzero}'
         && {generation} != {volume} && {generation} != {creation} && {volume} != {creation}
         && object.metadata.name == '{PREFIX}' + {volume}.replace('-', '')
         && ({})",
        owners_empty("object")
    );
    let immutable_spec = format!(
        "has(object.spec.storageClassName) && object.spec.storageClassName == {storage}
         && object.spec.accessModes == ['{ACCESS}']
         && has(object.spec.volumeMode) && object.spec.volumeMode == 'Filesystem'
         && has(object.spec.resources.requests)
         && size(object.spec.resources.requests) == 1 && 'storage' in object.spec.resources.requests
         && (!has(object.spec.resources.limits) || size(object.spec.resources.limits) == 0)
         && !has(object.spec.selector) && !has(object.spec.dataSource) && !has(object.spec.dataSourceRef)
         && !has(object.spec.volumeAttributesClassName)"
    );
    let new_hold = holds("object");
    let old_hold = holds("oldObject");
    let binding = "!has(object.spec.volumeName) || object.spec.volumeName == ''";
    let old_binding = "!has(oldObject.spec.volumeName) || oldObject.spec.volumeName == ''";
    let binder = "(request.userInfo.username == 'system:kube-controller-manager' ||
                   request.userInfo.username == 'system:serviceaccount:kube-system:persistent-volume-binder')";
    let delete_ready = "has(oldObject.status) && has(oldObject.status.phase)
            && oldObject.status.phase == 'Bound'
            && has(oldObject.spec.volumeName) && oldObject.spec.volumeName != ''";
    let same_annotations =
        "(!has(object.metadata.annotations) && !has(oldObject.metadata.annotations)) ||
        (has(object.metadata.annotations) && has(oldObject.metadata.annotations) &&
         object.metadata.annotations == oldObject.metadata.annotations)";
    let claim = claim_policy_name(scope);
    let claim_docs = policies(
        scope, &claim, "persistentvolumeclaims", &["CREATE", "UPDATE", "DELETE"],
        format!("({writer}) || ({}) || ({})", managed("object"), managed("oldObject")),
        vec![
            deny(format!("request.operation != 'CREATE' ||
                (({writer}) && ({identity}) && ({immutable_spec}) && ({binding}) && ({new_hold}) &&
                 object.metadata.finalizers.all(f, f in ['{HOLD}', '{PVC_PROTECTION}']))"), CREATE_GUARD),
            deny(format!("request.operation != 'UPDATE' ||
                (({identity}) && ({immutable_spec}) && ({old_hold}) &&
                 object.metadata.labels == oldObject.metadata.labels &&
                 object.spec.resources == oldObject.spec.resources &&
                 ((!({writer}) && ({new_hold}) &&
                    ((({old_binding}) && ({binding})) ||
                     (({old_binding}) && !({binding}) && ({binder})) ||
                     (!({old_binding}) && !({binding}) && object.spec.volumeName == oldObject.spec.volumeName))) ||
                  (({writer}) && ({delete_ready}) && has(oldObject.metadata.deletionTimestamp) &&
                   size(oldObject.metadata.finalizers) == 1 &&
                   (!has(object.metadata.finalizers) || size(object.metadata.finalizers) == 0) &&
                   object.spec == oldObject.spec && ({same_annotations}))))"),
                 "GoldenHoop managed claim identity and the original receipt hold cannot change"),
            deny(format!("request.operation != 'DELETE' ||
                (({writer}) && request.namespace == {ns} && ({}) && ({old_hold}) && ({delete_ready}) &&
                 has(oldObject.metadata.labels) && oldObject.metadata.labels['{INSTALLATION}'] == {install} &&
                 oldObject.metadata.labels['{NAMESPACE}'] == {namespace_uid})", managed("oldObject")),
                "GoldenHoop volume writer can delete only its original bound claim"),
        ],
    );
    let embargo = format!(
        "goldenhoop-managed-mount-{}",
        scope.installation_id.simple()
    );
    let mount_docs = policies(
        scope, &embargo, "pods", &["CREATE"],
        format!("has(object.spec.volumes) && object.spec.volumes.exists(v,
                 has(v.persistentVolumeClaim) && v.persistentVolumeClaim.claimName.startsWith('{PREFIX}'))"),
        vec![deny("false".into(), "GoldenHoop managed claims require verified workload attachment")],
    );
    Ok(json!({"apiVersion":"v1","kind":"List",
              "items":claim_docs.into_iter().chain(mount_docs).collect::<Vec<_>>() }))
}

fn policies(
    scope: &KubernetesVolumeScope,
    name: &str,
    resource: &str,
    ops: &[&str],
    select: String,
    validations: Vec<Value>,
) -> [Value; 2] {
    let api = "admissionregistration.k8s.io/v1";
    [
        json!({"apiVersion":api,"kind":"ValidatingAdmissionPolicy","metadata":{"name":name},
               "spec":{"failurePolicy":"Fail","matchConstraints":{
                   "matchPolicy":"Exact","namespaceSelector":{
                       "matchLabels":{"kubernetes.io/metadata.name":scope.namespace}
                   },"resourceRules":[{
                       "apiGroups":[""],"apiVersions":["v1"],"resources":[resource],
                       "operations":ops,"scope":"Namespaced"
                   }]
               },"matchConditions":[{"name":"reserved-volume-identity","expression":select}],
               "validations":validations}}),
        json!({"apiVersion":api,"kind":"ValidatingAdmissionPolicyBinding",
               "metadata":{"name":format!("{name}-deny")},
               "spec":{"policyName":name,"validationActions":["Deny"]}}),
    ]
}

fn deny(expression: String, message: &str) -> Value {
    json!({"expression":expression,"message":message,"reason":"Forbidden"})
}
