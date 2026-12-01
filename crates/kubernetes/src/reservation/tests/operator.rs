use k8s_openapi::api::{
    authentication::v1::{TokenRequest, TokenRequestSpec},
    core::v1::Secret,
    networking::v1::NetworkPolicy,
    rbac::v1::{ClusterRole, ClusterRoleBinding, Role, RoleBinding},
};
use kube::{Resource, config::AuthInfo};
use serde::de::DeserializeOwned;
use tokio::{sync::oneshot, task::JoinHandle};

use super::*;
use crate::{
    OperatorError, operator_identity, operator_network_policy, operator_rbac, run_operator,
};

pub(super) async fn verify(admin_config: Config, fixture: &Fixture) {
    // A distinct installation within the disposable namespace lets the watch
    // observe old fixtures without acquiring any authority over those intents.
    let scope = Scope {
        installation_id: Uuid::new_v4(),
        ..fixture.scope.clone()
    };
    admission::install(Client::try_from(admin_config.clone()).unwrap(), &scope).await;
    let config = service_account_config(admin_config, &scope).await;
    let unprivileged = Client::try_from(config.clone()).unwrap();
    let namespaces: Api<Namespace> = Api::all(unprivileged.clone());
    let pinned_namespace = loop {
        match namespaces.get(&scope.namespace).await {
            Ok(namespace) => break namespace,
            Err(kube::Error::Api(response)) if response.code == 403 => {
                sleep(Duration::from_millis(100)).await;
            }
            Err(error) => panic!("operator namespace did not become available: {error}"),
        }
    };
    assert_eq!(
        pinned_namespace.uid().as_deref(),
        Some(scope.namespace_uid.as_str())
    );
    assert_forbidden(namespaces.get("kube-system").await);
    assert_forbidden(
        Api::<RuntimeClass>::all(unprivileged.clone())
            .get("unapproved-class")
            .await,
    );
    assert_forbidden(
        Api::<Pod>::namespaced(unprivileged.clone(), "kube-system")
            .list(&Default::default())
            .await,
    );
    assert_forbidden(
        Api::<Secret>::namespaced(unprivileged.clone(), &scope.namespace)
            .list(&Default::default())
            .await,
    );
    assert_forbidden(
        Api::<NetworkPolicy>::namespaced(unprivileged.clone(), "kube-system")
            .list(&Default::default())
            .await,
    );
    assert_forbidden(
        Api::<NetworkPolicy>::namespaced(unprivileged.clone(), &scope.namespace)
            .create(
                &PostParams {
                    dry_run: true,
                    ..Default::default()
                },
                &operator_network_policy(&scope).unwrap(),
            )
            .await,
    );
    assert_forbidden(
        Api::<Pod>::namespaced(unprivileged.clone(), "kube-system")
            .patch(
                "no-such-pod",
                &PatchParams::default(),
                &Patch::Merge(json!({})),
            )
            .await,
    );
    if scope.gvisor_loopback.is_none() {
        assert_forbidden(
            Api::<Pod>::namespaced(unprivileged, &scope.namespace)
                .patch(
                    "no-such-pod",
                    &PatchParams::default(),
                    &Patch::Merge(json!({})),
                )
                .await,
        );
    }

    // It was present before the process started. Reconciliation must use the
    // list on startup as well as subsequent watch events.
    let original = create_allocation(
        &fixture.allocations,
        &scope,
        Utc::now() + TimeDelta::minutes(2),
    )
    .await;
    admission::await_active(fixture, &scope, &original).await;
    let name = original.name_any();
    let (stop, task) = start(config.clone(), scope.clone());
    let original_pod = recorded(fixture, &name).await;
    assert!(original_pod.spec.as_ref().unwrap().node_name.is_none());

    let expiring = create_allocation(
        &fixture.allocations,
        &scope,
        Utc::now() + TimeDelta::seconds(8),
    )
    .await;
    let expiring_name = expiring.name_any();
    let uid = recorded(fixture, &expiring_name).await.uid().unwrap();
    loop {
        let current = fixture.allocations.get(&expiring_name).await.unwrap();
        if current.finalizers().is_empty()
            && current
                .status
                .as_ref()
                .is_some_and(|status| status.phase == AllocationPhase::Collected)
        {
            assert_eq!(
                current.status.unwrap().pod_uid.as_deref(),
                Some(uid.as_str())
            );
            break;
        }
        sleep(Duration::from_millis(100)).await;
    }
    assert!(
        fixture
            .pods
            .get_opt(&expiring_name)
            .await
            .unwrap()
            .is_none()
    );

    shutdown(stop, task).await;
    assert_eq!(
        fixture.pods.get(&name).await.unwrap().uid(),
        original_pod.uid()
    );
    fixture
        .allocations
        .delete(&name, &DeleteParams::default())
        .await
        .unwrap();
    assert!(
        fixture
            .allocations
            .get(&name)
            .await
            .unwrap()
            .metadata
            .deletion_timestamp
            .is_some()
    );
    let (stop, task) = start(config, scope);
    while fixture.allocations.get_opt(&name).await.unwrap().is_some() {
        sleep(Duration::from_millis(100)).await;
    }
    assert!(fixture.pods.get_opt(&name).await.unwrap().is_none());
    shutdown(stop, task).await;
    println!(
        "real service-account RBAC, startup listing, watch dispatch, idle TTL, restart cleanup and graceful shutdown passed"
    );
}

async fn recorded(fixture: &Fixture, name: &str) -> Pod {
    loop {
        let allocation = fixture.allocations.get(name).await.unwrap();
        if let Some(AllocationStatus {
            phase: AllocationPhase::Recorded,
            pod_uid,
            ..
        }) = allocation.status
        {
            let pod = fixture.pods.get(name).await.unwrap();
            assert!(pod_uid.is_some());
            assert_eq!(pod.uid(), pod_uid);
            return pod;
        }
        sleep(Duration::from_millis(100)).await;
    }
}

pub(super) fn start(
    config: Config,
    scope: Scope,
) -> (oneshot::Sender<()>, JoinHandle<Result<(), OperatorError>>) {
    let (stop, shutdown) = oneshot::channel();
    (
        stop,
        tokio::spawn(run_operator(config, scope, async {
            let _ = shutdown.await;
        })),
    )
}

pub(super) async fn shutdown(
    stop: oneshot::Sender<()>,
    task: JoinHandle<Result<(), OperatorError>>,
) {
    stop.send(()).expect("operator exited before shutdown");
    timeout(Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

fn assert_forbidden<T>(response: Result<T, kube::Error>) {
    assert!(matches!(response, Err(kube::Error::Api(err)) if err.code == 403));
}

pub(super) async fn service_account_config(mut config: Config, scope: &Scope) -> Config {
    let identity = operator_identity(scope);
    let manifest = operator_rbac(scope).unwrap();
    let token = install_token(&config, scope, &identity, &manifest).await;
    // Drop the administrator credential; this client uses only its scoped token.
    config.auth_info = AuthInfo {
        token: Some(token.into()),
        ..Default::default()
    };
    config
}

pub(super) async fn install_token(
    config: &Config,
    scope: &Scope,
    identity: &str,
    manifest: &serde_json::Value,
) -> String {
    let client = Client::try_from(config.clone()).unwrap();
    let accounts: Api<ServiceAccount> = Api::namespaced(client.clone(), &scope.namespace);
    for item in manifest["items"].as_array().unwrap() {
        match item["kind"].as_str().unwrap() {
            "ServiceAccount" => install(&accounts, item).await,
            "Role" => {
                install(
                    &Api::<Role>::namespaced(client.clone(), &scope.namespace),
                    item,
                )
                .await
            }
            "RoleBinding" => {
                install(
                    &Api::<RoleBinding>::namespaced(client.clone(), &scope.namespace),
                    item,
                )
                .await
            }
            "ClusterRole" => install(&Api::<ClusterRole>::all(client.clone()), item).await,
            "ClusterRoleBinding" => {
                install(&Api::<ClusterRoleBinding>::all(client.clone()), item).await
            }
            kind => panic!("unexpected administrative object: {kind}"),
        }
    }
    request_token(&accounts, identity).await
}

pub(super) async fn request_token(accounts: &Api<ServiceAccount>, identity: &str) -> String {
    let credential: TokenRequest = accounts
        .create_subresource(
            "token",
            identity,
            &PostParams::default(),
            &TokenRequest {
                spec: Some(TokenRequestSpec {
                    expiration_seconds: Some(600),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    credential.status.and_then(|status| status.token).unwrap()
}

async fn install<T>(api: &Api<T>, item: &serde_json::Value)
where
    T: Clone + std::fmt::Debug + DeserializeOwned + Serialize + Resource,
{
    let document: T = serde_json::from_value(item.clone()).unwrap();
    api.create(&PostParams::default(), &document).await.unwrap();
}
