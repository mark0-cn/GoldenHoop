use k8s_openapi::api::admissionregistration::v1::{
    ValidatingAdmissionPolicy, ValidatingAdmissionPolicyBinding,
};

use super::*;
use crate::{admission::gate_denied, operator_admission};

pub(super) async fn install(client: Client, scope: &Scope) {
    let manifest = operator_admission(scope).unwrap();
    let items = manifest["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    let policy: ValidatingAdmissionPolicy = serde_json::from_value(items[0].clone()).unwrap();
    let binding: ValidatingAdmissionPolicyBinding =
        serde_json::from_value(items[1].clone()).unwrap();
    let policies = Api::<ValidatingAdmissionPolicy>::all(client.clone());
    policies
        .create(&PostParams::default(), &policy)
        .await
        .unwrap();
    Api::<ValidatingAdmissionPolicyBinding>::all(client)
        .create(&PostParams::default(), &binding)
        .await
        .unwrap();
    timeout(Duration::from_secs(15), async {
        loop {
            let current = policies.get(&policy.name_any()).await.unwrap();
            if let Some(checking) = current.status.and_then(|status| status.type_checking) {
                assert!(
                    checking
                        .expression_warnings
                        .as_ref()
                        .is_none_or(Vec::is_empty),
                    "{checking:?}"
                );
                break;
            }
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("admission policy type checking did not settle");
}

pub(super) async fn await_active(fixture: &Fixture, scope: &Scope, allocation: &PodAllocation) {
    let intent = Intent::new(allocation, scope, &allocation.name_any()).unwrap();
    let pod = intent.pod(&allocation.spec);
    timeout(Duration::from_secs(15), async {
        loop {
            match crate::admission::prove_admission(scope, &fixture.pods, &pod).await {
                Ok(admitted) => {
                    intent.require_gate(&admitted, &allocation.spec).unwrap();
                    break;
                }
                Err(ReconcileError::AdmissionUnverified) => {
                    sleep(Duration::from_millis(100)).await;
                }
                Err(error) => panic!("admission dry run failed for the original Pod: {error}"),
            }
        }
    })
    .await
    .expect("API server did not enforce the installed admission policy");
    assert!(
        fixture
            .pods
            .get_opt(&allocation.name_any())
            .await
            .unwrap()
            .is_none()
    );
}

pub(super) async fn verify_updates(fixture: &Fixture, name: &str, original_uid: &str) {
    let pp = PatchParams {
        dry_run: true,
        ..PatchParams::default()
    };
    // Use administrative dry runs: a denial from the operator's RBAC would
    // not prove that admission itself keeps the gate.
    let removed = fixture
        .pods
        .patch(
            name,
            &pp,
            &Patch::Merge(json!({"spec": {"schedulingGates": []}})),
        )
        .await;
    assert!(
        matches!(removed, Err(kube::Error::Api(ref response)) if gate_denied(&fixture.scope, response)),
        "{removed:?}"
    );
    let relabeled = fixture
        .pods
        .patch(
            name,
            &pp,
            &Patch::Merge(json!({"metadata": {"labels": {(INSTALLATION_LABEL): null}}})),
        )
        .await;
    assert!(
        matches!(relabeled, Err(kube::Error::Api(ref response))
        if response.code == 403 && response.message.contains("GoldenHoop reservation identity")),
        "{relabeled:?}"
    );
    let pod = fixture.pods.get(name).await.unwrap();
    assert_eq!(pod.uid().as_deref(), Some(original_uid));
    assert_eq!(
        pod.labels().get(INSTALLATION_LABEL),
        Some(&fixture.scope.installation_id.to_string())
    );
    assert_eq!(pod.spec.unwrap().scheduling_gates.unwrap()[0].name, GATE);
    println!(
        "active admission witnessed without creating a dry-run Pod, and gate and binding identity changes denied"
    );
}
