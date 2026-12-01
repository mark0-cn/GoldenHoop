use k8s_openapi::{
    api::networking::v1::{NetworkPolicy, NetworkPolicySpec},
    apimachinery::pkg::apis::meta::v1::LabelSelector,
};
use kube::{
    Api, Client,
    api::{ListParams, ObjectMeta},
};

use crate::{ReconcileError, Scope};

const POLICY_NAME: &str = "goldenhoop-default-deny";

/// Until per-allocation grants are supported, this namespace is dedicated to
/// sandbox Pods and admits no other NetworkPolicy. Policies are additive.
pub fn operator_network_policy(scope: &Scope) -> Result<NetworkPolicy, ReconcileError> {
    scope.validate()?;
    Ok(default_deny_policy(&scope.namespace))
}

pub(crate) fn default_deny_policy(namespace: &str) -> NetworkPolicy {
    NetworkPolicy {
        metadata: ObjectMeta {
            name: Some(POLICY_NAME.into()),
            namespace: Some(namespace.into()),
            ..ObjectMeta::default()
        },
        spec: Some(NetworkPolicySpec {
            pod_selector: Some(LabelSelector::default()),
            policy_types: Some(vec!["Ingress".into(), "Egress".into()]),
            ..NetworkPolicySpec::default()
        }),
    }
}

/// Verify the API baseline before creating a gated reservation. Standard
/// NetworkPolicy has no enforcement readiness signal; this cannot authorize
/// removing a Pod's scheduling gate.
pub(crate) async fn prove_default_deny(
    scope: &Scope,
    client: &Client,
) -> Result<(), ReconcileError> {
    let policies = Api::<NetworkPolicy>::namespaced(client.clone(), &scope.namespace)
        .list(&ListParams::default().limit(2))
        .await?;
    if policies
        .metadata
        .continue_
        .as_deref()
        .is_none_or(str::is_empty)
        && matches!(policies.items.as_slice(), [policy] if is_default_deny(&scope.namespace, policy))
    {
        Ok(())
    } else {
        Err(ReconcileError::NetworkUnverified)
    }
}

pub(crate) fn is_default_deny(namespace: &str, policy: &NetworkPolicy) -> bool {
    policy.metadata.namespace.as_deref() == Some(namespace)
        && policy.metadata.name.as_deref() == Some(POLICY_NAME)
        && policy
            .metadata
            .uid
            .as_deref()
            .is_some_and(|uid| !uid.is_empty())
        && policy.metadata.deletion_timestamp.is_none()
        && policy.spec.as_ref().is_some_and(|spec| {
            spec.pod_selector.as_ref().is_some_and(|selector| {
                selector
                    .match_labels
                    .as_ref()
                    .is_none_or(|labels| labels.is_empty())
                    && selector
                        .match_expressions
                        .as_ref()
                        .is_none_or(Vec::is_empty)
            }) && spec.ingress.as_ref().is_none_or(Vec::is_empty)
                && spec.egress.as_ref().is_none_or(Vec::is_empty)
                && spec.policy_types.as_ref().is_some_and(|types| {
                    types.len() == 2
                        && types.iter().any(|kind| kind == "Ingress")
                        && types.iter().any(|kind| kind == "Egress")
                })
        })
}
