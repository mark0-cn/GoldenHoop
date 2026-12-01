//! Administrative Kubernetes manifests with live installation identity checks.
use std::time::Duration;

use k8s_openapi::{
    api::{
        core::v1::{Namespace, Node},
        networking::v1::NetworkPolicy,
        node::v1::RuntimeClass,
        storage::v1::{CSIDriver, StorageClass},
    },
    apiextensions_apiserver::pkg::apis::apiextensions::v1::CustomResourceDefinition,
    apimachinery::pkg::apis::meta::v1::ObjectMeta,
};
use kube::{Api, Client, ResourceExt, api::ListParams};
use serde_json::{Value, json};

use crate::{
    NodeVmPlacementError, NodeVmScope, ReconcileError, Scope, VolumeError,
    admission::dedicated_operator_admission, allocation_crd, control_admission, control_rbac,
    guard::LOOPBACK_HANDLER, network, node_reader_rbac, node_vm::POOL_LABEL, operator_rbac, rbac,
    reservation::KATA_QEMU_HANDLER, volume_admission, volume_writer_rbac,
};

#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    #[error("installation prerequisite differs: {0}")]
    Prerequisite(String),
    #[error("installation identity checks exceeded their deadline")]
    Deadline,
    #[error("a Kubernetes manifest has an unexpected shape")]
    Manifest,
    #[error(transparent)]
    Api(#[from] kube::Error),
    #[error(transparent)]
    Reservation(#[from] ReconcileError),
    #[error(transparent)]
    Volume(#[from] VolumeError),
    #[error(transparent)]
    Firecracker(#[from] NodeVmPlacementError),
}

fn prerequisite(message: impl Into<String>) -> InstallError {
    InstallError::Prerequisite(message.into())
}

fn original(meta: &ObjectMeta, uid: &str) -> bool {
    !uid.is_empty() && meta.uid.as_deref() == Some(uid) && meta.deletion_timestamp.is_none()
}

async fn namespace_boundary(
    client: &Client,
    name: &str,
    uid: &str,
    enforcement: &str,
) -> Result<(), InstallError> {
    if matches!(
        name,
        "default" | "kube-system" | "kube-public" | "kube-node-lease"
    ) {
        return Err(prerequisite("the workload namespace must be dedicated"));
    }
    let ns = Api::<Namespace>::all(client.clone()).get(name).await?;
    if !original(&ns.metadata, uid)
        || ns
            .labels()
            .get("pod-security.kubernetes.io/enforce")
            .map(String::as_str)
            != Some(enforcement)
    {
        return Err(prerequisite(format!(
            "namespace {name} UID or {enforcement} Pod Security label"
        )));
    }
    let policies = Api::<NetworkPolicy>::namespaced(client.clone(), name)
        .list(&ListParams::default().limit(2))
        .await?;
    if policies
        .metadata
        .continue_
        .as_deref()
        .is_some_and(|value| !value.is_empty())
    {
        return Err(prerequisite(format!(
            "unexpected network policies in {name}"
        )));
    }
    match policies.items.as_slice() {
        [] => Ok(()),
        [policy] if network::is_default_deny(name, policy) => Ok(()),
        _ => Err(prerequisite(format!(
            "unexpected network policies in {name}"
        ))),
    }
}

fn extend(items: &mut Vec<Value>, manifest: Value) -> Result<(), InstallError> {
    let children = manifest
        .get("items")
        .and_then(Value::as_array)
        .ok_or(InstallError::Manifest)?;
    items.extend(children.iter().cloned());
    Ok(())
}

fn generate_pod_manifests(scope: &Scope) -> Result<Value, InstallError> {
    let mut items = vec![json!(network::default_deny_policy(&scope.namespace))];
    // The gate and its bindings precede any grant to its scoped writers.
    extend(&mut items, dedicated_operator_admission(scope)?)?;
    extend(&mut items, control_admission(scope)?)?;
    if let Some(volume) = &scope.managed_volumes {
        extend(&mut items, volume_admission(volume)?)?;
        extend(&mut items, volume_writer_rbac(volume)?)?;
    }
    extend(&mut items, operator_rbac(scope)?)?;
    extend(&mut items, control_rbac(scope)?)?;
    extend(&mut items, node_reader_rbac(scope)?)?;
    Ok(json!({"apiVersion":"v1","kind":"List","items":items}))
}

/// Observe the original namespace, RuntimeClasses, CRD and optional storage
/// before emitting scoped gVisor/Kata reservation and storage installation objects.
/// This renders declarations only; it never applies them or returns credentials.
pub async fn pod_installation_manifests(
    client: &Client,
    scope: &Scope,
) -> Result<Value, InstallError> {
    scope.validate()?;
    tokio::time::timeout(Duration::from_secs(35), async {
        // The pinned guest supervisor starts with the small capability set
        // required to launch user commands under a separate workload UID.
        let supervised = scope.agent_image.is_some()
            || scope
                .kata_detached
                .as_ref()
                .is_some_and(|profile| profile.agent.is_some());
        let enforcement = if supervised { "baseline" } else { "restricted" };
        namespace_boundary(client, &scope.namespace, &scope.namespace_uid, enforcement).await?;
        let expected = allocation_crd();
        let crd = Api::<CustomResourceDefinition>::all(client.clone())
            .get(&expected.name_any())
            .await?;
        if crd.metadata.deletion_timestamp.is_some()
            || crd.spec.group != expected.spec.group
            || crd.spec.scope != expected.spec.scope
            || !expected.spec.versions.iter().all(|want| {
                crd.spec.versions.iter().any(|version| {
                    version.name == want.name && version.served && version.storage == want.storage
                })
            })
            || !crd
                .status
                .as_ref()
                .and_then(|status| status.conditions.as_ref())
                .is_some_and(|conditions| {
                    conditions.iter().any(|condition| {
                        condition.type_ == "Established" && condition.status == "True"
                    })
                })
        {
            return Err(prerequisite(
                "PodAllocation CRD not established in the expected scope",
            ));
        }
        let runtimes = Api::<RuntimeClass>::all(client.clone());
        for (name, uid) in &scope.runtime_classes {
            let class = runtimes.get(name).await?;
            if !original(&class.metadata, uid)
                || (scope.pins_nvidia_pool(name) && !crate::gpu::has_nvidia_pool(&class))
                || scope.gvisor_loopback.as_ref().is_some_and(|gvisor| {
                    gvisor.runtime_class == *name && class.handler != LOOPBACK_HANDLER
                })
                || scope.kata_detached.as_ref().is_some_and(|kata| {
                    kata.runtime_class == *name && class.handler != KATA_QEMU_HANDLER
                })
            {
                return Err(prerequisite(format!(
                    "RuntimeClass {name} UID, handler or node pool"
                )));
            }
        }
        if let Some(volume) = &scope.managed_volumes {
            let class = Api::<StorageClass>::all(client.clone())
                .get(&volume.storage_class)
                .await?;
            let csi = Api::<CSIDriver>::all(client.clone())
                .get(&volume.provisioner)
                .await?;
            if !original(&class.metadata, &volume.storage_class_uid.to_string())
                || class.provisioner != volume.provisioner
                || class.reclaim_policy.as_deref() != Some("Delete")
                || !volume
                    .mount_driver_uid
                    .is_some_and(|uid| original(&csi.metadata, &uid.to_string()))
            {
                return Err(prerequisite(
                    "storage class/CSI identity, provisioner or deletion policy",
                ));
            }
        }
        generate_pod_manifests(scope)
    })
    .await
    .map_err(|_| InstallError::Deadline)?
}

fn generate_firecracker_manifests(scope: &NodeVmScope) -> Result<Value, InstallError> {
    let mut items = vec![json!(network::default_deny_policy(&scope.namespace))];
    let mut namespace = rbac::rule("", "namespaces", &["get"]);
    namespace.resource_names = Some(vec![scope.namespace.clone()]);
    let mut nodes = rbac::rule("", "nodes", &["get"]);
    nodes.resource_names = Some(scope.eligible_nodes.keys().cloned().collect());
    extend(
        &mut items,
        rbac::identity_rbac(
            &scope.namespace,
            format!("goldenhoop-vm-writer-{}", scope.installation.simple()),
            vec![rbac::rule(
                "",
                "pods",
                &["get", "create", "delete", "patch"],
            )],
            vec![namespace.clone()],
            Some(false),
        ),
    )?;
    extend(
        &mut items,
        rbac::identity_rbac(
            &scope.namespace,
            format!("goldenhoop-vm-reader-{}", scope.installation.simple()),
            vec![rbac::rule("", "pods", &["get"])],
            vec![namespace, nodes],
            Some(false),
        ),
    )?;
    Ok(json!({"apiVersion":"v1","kind":"List","items":items}))
}

/// Emit the dedicated Firecracker reservation writer and observation-only
/// identities after checking the exact namespace and registered Node objects.
/// This does not attest KVM, launch a VM, or change the node pool labels.
pub async fn firecracker_installation_manifests(
    client: &Client,
    scope: &NodeVmScope,
) -> Result<Value, InstallError> {
    scope.validate()?;
    tokio::time::timeout(Duration::from_secs(35), async {
        namespace_boundary(
            client,
            &scope.namespace,
            &scope.namespace_uid.to_string(),
            "restricted",
        )
        .await?;
        let api = Api::<Node>::all(client.clone());
        for (name, expected) in &scope.eligible_nodes {
            let node = api.get(name).await?;
            if !original(&node.metadata, &expected.to_string())
                || node.labels().get(POOL_LABEL) != Some(&scope.pool)
            {
                return Err(prerequisite(format!(
                    "Firecracker pool label or Node {name} UID"
                )));
            }
        }
        generate_firecracker_manifests(scope)
    })
    .await
    .map_err(|_| InstallError::Deadline)?
}
