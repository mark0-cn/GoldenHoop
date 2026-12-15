use k8s_openapi::api::{
    core::v1::ServiceAccount,
    rbac::v1::{ClusterRole, ClusterRoleBinding, PolicyRule, Role, RoleBinding, RoleRef, Subject},
};
use kube::api::ObjectMeta;
use serde_json::{Value, json};

use crate::{ReconcileError, Scope, reservation::GROUP};

const RBAC: &str = "rbac.authorization.k8s.io";

pub fn operator_identity(scope: &Scope) -> String {
    format!("goldenhoop-reservations-{}", scope.installation_id.simple())
}

pub fn node_reader_identity(scope: &Scope) -> String {
    format!("goldenhoop-node-reader-{}", scope.installation_id.simple())
}

pub fn control_identity(scope: &Scope) -> String {
    format!("goldenhoop-control-{}", scope.installation_id.simple())
}

/// The control process can manage allocation intents, not Pods or status.
/// Install the matching admission policy before installing this account.
pub fn control_rbac(scope: &Scope) -> Result<Value, ReconcileError> {
    scoped_rbac(
        scope,
        control_identity(scope),
        vec![rule(
            GROUP,
            "podallocations",
            &["get", "create", "delete", "patch"],
        )],
    )
}

/// Generate administrative install objects. The running service account
/// cannot install CRDs/RBAC, bind Pods, or reach other
/// namespaces. Each installation uses a dedicated workload namespace.
pub fn operator_rbac(scope: &Scope) -> Result<Value, ReconcileError> {
    let mut pod_verbs = vec!["get", "list", "watch", "create", "delete"];
    if scope.gvisor_loopback.is_some() || scope.kata_detached.is_some() {
        pod_verbs.push("patch"); // The reservation admission policy restricts release.
    }
    let mut roles = vec![
        rule(GROUP, "podallocations", &["get", "list", "watch", "patch"]),
        rule(GROUP, "podallocations/status", &["update"]),
        rule("", "pods", &pod_verbs),
        rule("networking.k8s.io", "networkpolicies", &["list"]),
    ];
    if scope.gvisor_loopback.is_some() && !scope.environments.is_empty() {
        roles.push(rule("", "pods/resize", &["patch"]));
    }
    scoped_rbac(scope, operator_identity(scope), roles)
}

/// Give a trusted node process only the observations it needs to authorize
/// local CRI execution. This identity cannot mutate or exec into Kubernetes Pods.
pub fn node_reader_rbac(scope: &Scope) -> Result<Value, ReconcileError> {
    scoped_rbac(
        scope,
        node_reader_identity(scope),
        vec![
            rule(GROUP, "podallocations", &["get"]),
            rule("", "pods", &["get"]),
        ],
    )
}

fn scoped_rbac(
    scope: &Scope,
    name: String,
    mut local_rules: Vec<PolicyRule>,
) -> Result<Value, ReconcileError> {
    scope.validate()?;
    let mut read_namespace = rule("", "namespaces", &["get"]);
    read_namespace.resource_names = Some(vec![scope.namespace.clone()]);
    let mut read_runtime_classes = rule("node.k8s.io", "runtimeclasses", &["get"]);
    read_runtime_classes.resource_names = Some(scope.runtime_classes.keys().cloned().collect());
    let mut cluster_rules = vec![read_namespace, read_runtime_classes];
    if name == operator_identity(scope)
        && let Some(volumes) = scope.managed_volumes.as_ref()
    {
        local_rules.push(rule("", "persistentvolumeclaims", &["get"]));
        cluster_rules.push(rule("", "persistentvolumes", &["get"]));
        let mut storage = rule("storage.k8s.io", "storageclasses", &["get"]);
        storage.resource_names = Some(vec![volumes.storage_class.clone()]);
        cluster_rules.push(storage);
        let mut csi = rule("storage.k8s.io", "csidrivers", &["get"]);
        csi.resource_names = Some(vec![volumes.provisioner.clone()]);
        cluster_rules.push(csi);
    }
    Ok(identity_rbac(
        &scope.namespace,
        name,
        local_rules,
        cluster_rules,
        None,
    ))
}

pub(crate) fn identity_rbac(
    namespace: &str,
    name: String,
    local_rules: Vec<PolicyRule>,
    cluster_rules: Vec<PolicyRule>,
    automount: Option<bool>,
) -> Value {
    let local_meta = ObjectMeta {
        name: Some(name.clone()),
        namespace: Some(namespace.into()),
        ..ObjectMeta::default()
    };
    let global_meta = ObjectMeta {
        name: Some(name.clone()),
        ..ObjectMeta::default()
    };
    let subject = Subject {
        kind: "ServiceAccount".into(),
        name: name.clone(),
        namespace: Some(namespace.into()),
        ..Subject::default()
    };
    let namespace_role = Role {
        metadata: local_meta.clone(),
        rules: Some(local_rules),
    };
    let cluster_role = ClusterRole {
        metadata: global_meta.clone(),
        rules: Some(cluster_rules),
        ..ClusterRole::default()
    };
    let local_binding = RoleBinding {
        metadata: local_meta.clone(),
        role_ref: RoleRef {
            api_group: Some(RBAC.into()),
            kind: "Role".into(),
            name: name.clone(),
        },
        subjects: Some(vec![subject.clone()]),
    };
    let cluster_binding = ClusterRoleBinding {
        metadata: global_meta,
        role_ref: RoleRef {
            api_group: Some(RBAC.into()),
            kind: "ClusterRole".into(),
            name,
        },
        subjects: Some(vec![subject]),
    };
    let service_account = ServiceAccount {
        metadata: local_meta,
        automount_service_account_token: automount,
        ..ServiceAccount::default()
    };
    json!({
        "apiVersion": "v1",
        "kind": "List",
        "items": [service_account, namespace_role, cluster_role, local_binding, cluster_binding]
    })
}

pub(crate) fn rule(group: &str, resource: &str, verbs: &[&str]) -> PolicyRule {
    PolicyRule {
        api_groups: Some(vec![group.into()]),
        resources: Some(vec![resource.into()]),
        verbs: verbs.iter().map(|verb| (*verb).into()).collect(),
        ..PolicyRule::default()
    }
}
