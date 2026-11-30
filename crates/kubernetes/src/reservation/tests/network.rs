use k8s_openapi::api::networking::v1::{NetworkPolicy, NetworkPolicyEgressRule};

use super::*;
use crate::operator_network_policy;

pub(super) async fn install_and_verify(client: Client, fixture: &Fixture, name: &str) {
    let policies = Api::<NetworkPolicy>::namespaced(client, &fixture.scope.namespace);
    let baseline = operator_network_policy(&fixture.scope).unwrap();
    let mut open = baseline.clone();
    open.spec.as_mut().unwrap().egress = Some(vec![NetworkPolicyEgressRule::default()]);

    assert_undispatched(fixture, name).await;
    let mut observed = policies
        .create(&PostParams::default(), &open)
        .await
        .unwrap();
    assert_undispatched(fixture, name).await;

    observed.spec = baseline.spec;
    policies
        .replace(&observed.name_any(), &PostParams::default(), &observed)
        .await
        .unwrap();
    open.metadata.name = Some("fixture-additive-allow-policy".into());
    let extra = policies
        .create(&PostParams::default(), &open)
        .await
        .unwrap();
    assert_undispatched(fixture, name).await;
    policies
        .delete(
            &extra.name_any(),
            &DeleteParams {
                preconditions: Some(Preconditions {
                    uid: extra.uid(),
                    resource_version: extra.metadata.resource_version.clone(),
                }),
                ..DeleteParams::default()
            },
        )
        .await
        .unwrap();
    assert!(policies.get_opt(&extra.name_any()).await.unwrap().is_none());
}

async fn assert_undispatched(fixture: &Fixture, name: &str) {
    assert!(matches!(
        fixture.reconciler.reconcile(name).await,
        Err(ReconcileError::NetworkUnverified)
    ));
    assert!(fixture.pods.get_opt(name).await.unwrap().is_none());
    assert!(
        fixture
            .allocations
            .get(name)
            .await
            .unwrap()
            .status
            .is_none(),
        "a rejected namespace policy must not consume the allocation's dispatch"
    );
}
