use std::{env, time::Duration};

use kube::{
    Config, ResourceExt,
    api::{DeleteParams, ListParams, Patch, PatchParams, PostParams},
    config::{KubeConfigOptions, Kubeconfig},
};
use serde_json::json;

use super::*;

#[tokio::test]
#[ignore = "requires an owned, disposable two-node kind cluster"]
async fn real_kind_places_only_on_the_registered_node() {
    let client = fixture_client().await;
    tokio::time::timeout(Duration::from_secs(90), verify(client))
        .await
        .unwrap();
}

pub(super) async fn fixture_client() -> Client {
    Client::try_from(fixture_kube_config().await).unwrap()
}

pub(super) async fn fixture_kube_config() -> Config {
    let context = env::var("GH_VM_FIXTURE_CONTEXT").unwrap();
    assert!(context.starts_with("kind-gh-m5-vm-"));
    let kubeconfig = Kubeconfig::read_from(env::var("GH_VM_FIXTURE_KUBECONFIG").unwrap()).unwrap();
    assert_eq!(kubeconfig.contexts.len(), 1);
    assert_eq!(
        kubeconfig.current_context.as_deref(),
        Some(context.as_str())
    );
    let config = Config::from_custom_kubeconfig(kubeconfig, &KubeConfigOptions::default())
        .await
        .unwrap();
    assert_eq!(config.cluster_url.host(), Some("127.0.0.1"));
    crate::reservation::configure_kube_tls();
    config
}

pub(super) async fn finalize_unmanaged_fixture(pods: &Api<Pod>, name: &str, original_uid: &str) {
    tokio::time::timeout(Duration::from_secs(15), async {
        // This cleanup is only for fixture Pods with no native manager. Refetch
        // after a conflict: the kubelet can update status between GET and PATCH.
        loop {
            let pod = pods.get(name).await.unwrap();
            assert_eq!(pod.uid().as_deref(), Some(original_uid));
            assert!(pod.metadata.deletion_timestamp.is_some());
            assert_eq!(pod.finalizers(), [RESERVATION_HOLD]);
            let version = pod
                .resource_version()
                .expect("fixture has no resource version");
            let patch = Patch::Merge(json!({"metadata": {
                "uid": original_uid, "resourceVersion": version, "finalizers": []
            }}));
            match pods.patch(name, &PatchParams::default(), &patch).await {
                Ok(_) => break,
                Err(kube::Error::Api(error)) if error.code == 409 => {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                Err(error) => panic!("could not release the unmanaged fixture hold: {error}"),
            }
        }
        while let Some(pod) = pods.get_opt(name).await.unwrap() {
            assert_eq!(pod.uid().as_deref(), Some(original_uid));
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("unmanaged fixture Pod still exists after cleanup");
}

async fn verify(client: Client) {
    let nodes = Api::<Node>::all(client.clone());
    let all = nodes.list(&ListParams::default()).await.unwrap();
    assert_eq!(all.items.len(), 2);
    let worker = all
        .items
        .iter()
        .find(|node| node.name_any().ends_with("-worker"))
        .unwrap();
    let node = worker.name_any();
    let node_uid = worker.uid().unwrap().parse::<Uuid>().unwrap();
    for item in all {
        nodes
            .patch(
                &item.name_any(),
                &PatchParams::default(),
                &Patch::Merge(json!({
                    "metadata": { "labels": { (POOL_LABEL): "fixture" } },
                    "spec": { "unschedulable": item.name_any() == node, "taints": [] }
                })),
            )
            .await
            .unwrap();
    }
    let namespaces = Api::<Namespace>::all(client.clone());
    let namespace = namespaces
        .create(
            &PostParams::default(),
            &Namespace {
                metadata: ObjectMeta {
                    name: Some("node-vm-placement".into()),
                    labels: Some(BTreeMap::from([(
                        "pod-security.kubernetes.io/enforce".into(),
                        "restricted".into(),
                    )])),
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let scope = NodeVmScope {
        namespace: namespace.name_any(),
        namespace_uid: namespace.uid().unwrap().parse().unwrap(),
        installation: Uuid::new_v4(),
        pool: "fixture".into(),
        reservation_image: env::var("GH_VM_FIXTURE_HOLDER_IMAGE").unwrap(),
        eligible_nodes: BTreeMap::from([(node.clone(), node_uid)]),
    };
    let intent = NodeVmIntent {
        sandbox: Uuid::new_v4(),
        submission: Uuid::new_v4(),
        generation: 1,
        expires_at: Utc::now() + chrono::Duration::minutes(2),
        host_cpu_millis: 1000,
        host_memory_mib: 1024,
    };
    let pods = Api::<Pod>::namespaced(client.clone(), &scope.namespace);
    let template = scope.reservation_pod(&intent).unwrap();
    let original = pods
        .create(&PostParams::default(), &template)
        .await
        .unwrap();
    let pod = original.name_any();
    let uid = original.uid().unwrap().parse().unwrap();
    loop {
        let pending = pods.get(&pod).await.unwrap();
        if pending
            .status
            .iter()
            .flat_map(|s| s.conditions.iter().flatten())
            .any(|condition| {
                condition.type_ == "PodScheduled"
                    && condition.reason.as_deref() == Some("Unschedulable")
            })
        {
            assert!(pending.spec.unwrap().node_name.is_none());
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(
        scope
            .observe(&client, &intent, uid)
            .await
            .unwrap()
            .is_none()
    );
    nodes
        .patch(
            &node,
            &PatchParams::default(),
            &Patch::Merge(json!({"spec": {"unschedulable": false}})),
        )
        .await
        .unwrap();
    let receipt = loop {
        if let Some(receipt) = scope.observe(&client, &intent, uid).await.unwrap() {
            break receipt;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    };
    assert_eq!(
        (receipt.node.as_str(), receipt.node_uid, receipt.pod_uid),
        (node.as_str(), node_uid, uid)
    );
    let mut wrong_scope = scope.clone();
    wrong_scope
        .eligible_nodes
        .insert(node.clone(), Uuid::new_v4());
    assert!(matches!(
        wrong_scope.observe(&client, &intent, uid).await,
        Err(NodeVmPlacementError::Ownership)
    ));
    pods.delete(&pod, &DeleteParams::default()).await.unwrap();
    // This placement-only fixture never calls a native manager.
    finalize_unmanaged_fixture(&pods, &pod, &original.uid().unwrap()).await;
    let mut changed_budget = template.clone();
    let larger_cpu = BTreeMap::from([("cpu".into(), Quantity("2".into()))]);
    changed_budget.spec.as_mut().unwrap().resources = Some(ResourceRequirements {
        requests: Some(larger_cpu.clone()),
        limits: Some(larger_cpu),
        ..Default::default()
    });
    let replacement = pods
        .create(&PostParams::default(), &changed_budget)
        .await
        .unwrap();
    assert_ne!(replacement.uid(), original.uid());
    assert!(matches!(
        scope.observe(&client, &intent, uid).await,
        Err(NodeVmPlacementError::Ownership)
    ));
    let replacement_uid = replacement.uid().unwrap().parse().unwrap();
    assert!(matches!(
        scope.observe(&client, &intent, replacement_uid).await,
        Err(NodeVmPlacementError::Ownership)
    ));
    println!(
        "{}",
        json!({
            "originalPodUid": uid, "registeredNode": node, "registeredNodeUid": node_uid,
            "nodeBootId": receipt.node_boot_id, "replacementPodUid": replacement.uid(),
            "unregisteredSamePoolStayedUnscheduled": true, "wrongNodeUidRefused": true,
            "replacedPodRefused": true, "changedPodBudgetRefused": true, "reservationHeldBeforeRelease": true
        })
    );
}
