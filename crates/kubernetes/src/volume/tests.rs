//! Exercise Kubernetes admission, PostgreSQL recovery, and real provisioner
//! reclamation in an isolated kind cluster.
use std::{
    env,
    io::Write,
    process::{Command, Stdio},
    str::FromStr,
    time::Duration,
};

use k8s_openapi::api::{
    authentication::v1::{TokenRequest, TokenRequestSpec},
    core::v1::{Namespace, PersistentVolume, PersistentVolumeClaim, Pod, Secret, ServiceAccount},
    storage::v1::StorageClass,
};
use kube::{
    Api, Client, Config, ResourceExt,
    api::{DeleteParams, Patch, PatchParams, PostParams},
    config::{AuthInfo, KubeConfigOptions, Kubeconfig},
};
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio::time::{sleep, timeout};

use super::*;

const STORAGE: &str = "gh-fixture-csi-immediate";
const NS: &str = "gh-managed-volumes";
const PROVISIONER: &str = "hostpath.csi.k8s.io";
const TEST_HOLD: &str = "evidence.goldenhoop.io/observe-reclaim";

fn decode<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).unwrap()
}

fn intent(installation_id: Uuid) -> KubernetesVolumeIntent {
    KubernetesVolumeIntent {
        installation_id,
        volume_id: Uuid::new_v4(),
        generation: Uuid::new_v4(),
        creation: Uuid::new_v4(),
        capacity_bytes: 4 * 1024 * 1024,
    }
}

#[test]
fn volume_intents_refuse_cross_scope_and_unaligned_capacity() {
    let scope = KubernetesVolumeScope {
        installation_id: Uuid::new_v4(),
        namespace: NS.into(),
        namespace_uid: Uuid::new_v4(),
        storage_class: STORAGE.into(),
        storage_class_uid: Uuid::new_v4(),
        provisioner: PROVISIONER.into(),
        mount_driver_uid: None,
    };
    assert!(scope.validate().is_ok());
    let mut request = intent(scope.installation_id);
    assert_eq!(
        request.claim_name(),
        format!("ghv-{}", request.volume_id.simple())
    );
    assert!(request.validate(&scope).is_ok());
    request.capacity_bytes += 1;
    assert!(matches!(request.validate(&scope), Err(VolumeError::Intent)));
    request.capacity_bytes -= 1;
    request.installation_id = Uuid::new_v4();
    assert!(matches!(request.validate(&scope), Err(VolumeError::Intent)));
}

#[tokio::test]
#[ignore = "requires a disposable kind cluster with CSI hostpath and loopback PostgreSQL"]
async fn real_kind_csi_recovers_original_volume_and_waits_for_backing_reclaim() {
    let path = env::var("GH_VOLUME_FIXTURE_KUBECONFIG").expect("fixture kubeconfig");
    let context = env::var("GH_VOLUME_FIXTURE_CONTEXT").expect("fixture context");
    let cluster = context
        .strip_prefix("kind-gh-m5-res-vol-")
        .expect("scoped fixture");
    let docker_name = format!("gh-m5-res-vol-{cluster}-control-plane");
    let config = Kubeconfig::read_from(&path).unwrap();
    assert_eq!(config.contexts.len(), 1);
    assert_eq!(config.current_context.as_deref(), Some(context.as_str()));
    let admin = Config::from_custom_kubeconfig(config, &KubeConfigOptions::default())
        .await
        .unwrap();
    assert_eq!(admin.cluster_url.host(), Some("127.0.0.1"));
    crate::reservation::configure_kube_tls();
    let opts = PgConnectOptions::from_str(&env::var("GH_VOLUME_FIXTURE_POSTGRES").unwrap())
        .expect("valid local PostgreSQL settings");
    assert_eq!(opts.get_host(), "127.0.0.1");
    assert_eq!(opts.get_database(), Some("goldenhoop_fixture"));
    timeout(
        Duration::from_secs(110),
        verify(&path, &context, &docker_name, admin, opts),
    )
    .await
    .expect("CSI fixture exhausted its time budget");
}

async fn verify(path: &str, context: &str, node: &str, admin: Config, options: PgConnectOptions) {
    use KubernetesVolumePhase as Phase;
    let client = Client::try_from(admin.clone()).unwrap();
    let namespaces = Api::<Namespace>::all(client.clone());
    let namespace = namespaces
        .create(
            &PostParams::default(),
            &decode(json!({
                "apiVersion":"v1","kind":"Namespace","metadata":{"name":NS}
            })),
        )
        .await
        .unwrap();
    let classes = Api::<StorageClass>::all(client.clone());
    let class = classes
        .create(
            &PostParams::default(),
            &decode(json!({
                "apiVersion":"storage.k8s.io/v1","kind":"StorageClass","metadata":{"name":STORAGE},
                "provisioner":PROVISIONER,"reclaimPolicy":"Delete","volumeBindingMode":"Immediate"
            })),
        )
        .await
        .unwrap();
    let scope = KubernetesVolumeScope {
        installation_id: Uuid::new_v4(),
        namespace: NS.into(),
        namespace_uid: namespace.uid().unwrap().parse().unwrap(),
        storage_class: STORAGE.into(),
        storage_class_uid: class.uid().unwrap().parse().unwrap(),
        provisioner: PROVISIONER.into(),
        mount_driver_uid: None,
    };
    apply(path, context, &volume_admission(&scope).unwrap());
    apply(path, context, &volume_writer_rbac(&scope).unwrap());
    let response: TokenRequest = Api::<ServiceAccount>::namespaced(client.clone(), NS)
        .create_subresource(
            "token",
            &volume_writer_identity(&scope),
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
    let token = response.status.unwrap().token.unwrap();
    let mut writer = admin;
    writer.auth_info = AuthInfo {
        token: Some(token.into()),
        ..Default::default()
    };
    let admin_claims = Api::<PersistentVolumeClaim>::namespaced(client.clone(), NS);
    let volumes = Api::<PersistentVolume>::all(client.clone());
    let writer_client = Client::try_from(writer.clone()).unwrap();
    let writer_claims = Api::<PersistentVolumeClaim>::namespaced(writer_client.clone(), NS);
    assert_forbidden(
        Api::<Secret>::namespaced(writer_client.clone(), NS)
            .get("not-a-secret")
            .await,
    );
    assert_forbidden(
        Api::<Pod>::namespaced(writer_client, NS)
            .get("not-a-pod")
            .await,
    );
    let left_pool = pool(&options).await;
    let right_pool = pool(&options).await;
    sqlx::raw_sql(KUBERNETES_VOLUME_JOURNAL_SCHEMA)
        .execute(&left_pool)
        .await
        .unwrap();
    let left = DurableKubeVolumes::new(left_pool.clone(), writer.clone(), scope.clone())
        .await
        .unwrap();
    let right = DurableKubeVolumes::new(right_pool.clone(), writer.clone(), scope.clone())
        .await
        .unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, String>("SHOW synchronous_commit")
            .fetch_one(&left_pool)
            .await
            .unwrap(),
        "off"
    );
    let real = intent(scope.installation_id);
    let name = real.claim_name();
    wait_policy(&left, &real).await;
    let prepared = left.prepare(&real).await.unwrap();
    assert_eq!(prepared.phase, Phase::Prepared);
    assert!(admin_claims.get_opt(&name).await.unwrap().is_none());
    let mut unrelated = left.native.claim(&real);
    unrelated.metadata.name = Some("unrelated-test-claim".into());
    unrelated.metadata.labels = None;
    unrelated.metadata.finalizers = None;
    unrelated.spec.as_mut().unwrap().storage_class_name = Some("".into());
    let foreign = admin_claims
        .create(&PostParams::default(), &unrelated)
        .await
        .unwrap();
    assert_forbidden(
        writer_claims
            .delete(&foreign.name_any(), &DeleteParams::default())
            .await,
    );
    assert_eq!(
        admin_claims.get(&foreign.name_any()).await.unwrap().uid(),
        foreign.uid()
    );
    admin_claims
        .delete(&foreign.name_any(), &DeleteParams::default())
        .await
        .unwrap();
    assert_forbidden(
        admin_claims
            .create(&PostParams::default(), &left.native.claim(&real))
            .await,
    );
    let forged_pod: Pod = decode(
        json!({"apiVersion":"v1","kind":"Pod","metadata":{"name":"forged-volume-user"},
        "spec":{"containers":[{"name":"test","image":"example.invalid/test:never","volumeMounts":[
            {"mountPath":"/data","name":"test"}
        ]}],"volumes":[{"name":"test","persistentVolumeClaim":{"claimName":name}}]}}),
    );
    assert_forbidden(
        Api::<Pod>::namespaced(client.clone(), NS)
            .create(&PostParams::default(), &forged_pod)
            .await,
    );
    let mut altered = real.clone();
    altered.creation = Uuid::new_v4();
    assert!(matches!(
        right.prepare(&altered).await,
        Err(VolumeError::Conflict)
    ));

    let no_create = intent(scope.installation_id);
    assert_eq!(
        right.request_collection(&no_create).await.unwrap().phase,
        Phase::Withdrawn
    );
    assert_eq!(
        left.prepare(&no_create).await.unwrap().phase,
        Phase::Withdrawn
    );
    assert_eq!(
        left.reconcile(&no_create).await.unwrap().phase,
        Phase::Withdrawn
    );
    assert!(
        admin_claims
            .get_opt(&no_create.claim_name())
            .await
            .unwrap()
            .is_none()
    );
    let lost = intent(scope.installation_id);
    left.prepare(&lost).await.unwrap();
    assert!(left.claim_dispatch(&lost).await.unwrap());
    assert_eq!(
        right.request_collection(&lost).await.unwrap().phase,
        Phase::Dispatching
    );
    assert_eq!(
        right.reconcile(&lost).await.unwrap().phase,
        Phase::Dispatching
    );
    assert!(
        admin_claims
            .get_opt(&lost.claim_name())
            .await
            .unwrap()
            .is_none()
    );

    let (a, b) = tokio::join!(left.claim_dispatch(&real), right.claim_dispatch(&real));
    assert_ne!(a.unwrap(), b.unwrap());
    // Deliver the granted POST, and discard the response without storing its
    // ID. A new process starts with only the durable Dispatching record.
    left.native.submit(&real).await.unwrap();
    let actual = admin_claims.get(&name).await.unwrap();
    let claim_uid = actual.uid().unwrap();
    assert_eq!(right.record(&real).await.unwrap().phase, Phase::Dispatching);
    assert!(right.record(&real).await.unwrap().claim_uid.is_none());
    drop((left, right));
    left_pool.close().await;
    right_pool.close().await;

    let restarted_pool = pool(&options).await;
    let restarted = DurableKubeVolumes::new(restarted_pool.clone(), writer.clone(), scope.clone())
        .await
        .unwrap();
    let ready = wait_phase(&restarted, &real, Phase::Ready).await;
    assert_eq!(ready.claim_uid.unwrap().to_string(), claim_uid);
    let original = ready.backing.unwrap();
    let pv = volumes.get(&original.persistent_volume).await.unwrap();
    assert_eq!(
        pv.uid().unwrap(),
        original.persistent_volume_uid.to_string()
    );
    let handle = pv
        .spec
        .as_ref()
        .unwrap()
        .csi
        .as_ref()
        .unwrap()
        .volume_handle
        .clone();
    let volume_handle = Uuid::parse_str(&handle).unwrap();
    assert_eq!(handle, volume_handle.to_string());
    assert!(backing_present(node, volume_handle));

    // A fixture hold keeps the original PV observable even after the CSI
    // controller has called DeleteVolume. The journal must remain pending.
    set_fixture_hold(&volumes, &original, true).await;
    let deleting = restarted.request_collection(&real).await.unwrap();
    assert_eq!(deleting.phase, Phase::Deleting);
    assert_eq!(deleting.backing, Some(original.clone()));
    wait_until(Duration::from_secs(35), async {
        loop {
            let status = restarted.reconcile(&real).await.unwrap();
            assert_eq!(status.phase, Phase::Deleting);
            if admin_claims.get_opt(&name).await.unwrap().is_none() {
                return;
            }
            sleep(Duration::from_millis(200)).await;
        }
    })
    .await;
    let still_held = volumes.get(&original.persistent_volume).await.unwrap();
    assert_eq!(still_held.uid(), pv.uid());
    assert!(still_held.finalizers().iter().any(|f| f == TEST_HOLD));
    assert_eq!(
        restarted.reconcile(&real).await.unwrap().phase,
        Phase::Deleting
    );
    set_fixture_hold(&volumes, &original, false).await;
    let complete = wait_phase(&restarted, &real, Phase::Collected).await;
    assert_eq!(complete.backing, Some(original.clone()));
    assert!(!backing_present(node, volume_handle));
    assert!(admin_claims.get_opt(&name).await.unwrap().is_none());
    assert!(
        volumes
            .get_opt(&original.persistent_volume)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        restarted.prepare(&real).await.unwrap().phase,
        Phase::Collected
    );
    assert_forbidden(
        admin_claims
            .create(&PostParams::default(), &restarted.native.claim(&real))
            .await,
    );
    drop(restarted);
    restarted_pool.close().await;
    let final_pool = pool(&options).await;
    let reopened = DurableKubeVolumes::new(final_pool.clone(), writer, scope)
        .await
        .unwrap();
    assert_eq!(
        reopened.record(&real).await.unwrap().backing,
        Some(original.clone())
    );
    assert_eq!(
        reopened.reconcile(&real).await.unwrap().phase,
        Phase::Collected
    );
    println!(
        "goldenhoop-kubernetes-csi-volume={}",
        json!({
            "volume_id":real.volume_id,"claim_name":name,"original":original,"backing_handle":volume_handle,
            "single_post_decision":true,"lost_create_reply_recovered_original":true,
            "stop_before_grant_fenced":true,"ambiguous_missing_stayed_dispatched":true,
            "unrelated_claim_preserved":true,"pod_mount_and_replacement_denied":true,
            "claim_absence_alone_not_collection":true,"original_backing_directory_collected":true,
            "receipt_reopened_after_collection":true
        })
    );
    drop(reopened);
    final_pool.close().await;
}

async fn pool(options: &PgConnectOptions) -> sqlx::PgPool {
    PgPoolOptions::new()
        .max_connections(2)
        .after_connect(|conn, _| {
            Box::pin(async move {
                sqlx::query("SET synchronous_commit='off'")
                    .execute(conn)
                    .await?;
                Ok(())
            })
        })
        .connect_with(options.clone())
        .await
        .unwrap()
}

async fn wait_policy(provider: &DurableKubeVolumes, intent: &KubernetesVolumeIntent) {
    let result = timeout(Duration::from_secs(20), async {
        loop {
            match provider.native.verify_create(intent).await {
                Ok(()) => return Ok(()),
                Err(VolumeError::Admission) => sleep(Duration::from_millis(250)).await,
                Err(e) => return Err(e),
            }
        }
    })
    .await
    .expect("expected the live volume admission guard");
    result.unwrap();
}

async fn set_fixture_hold(
    volumes: &Api<PersistentVolume>,
    original: &KubernetesVolumeBacking,
    held: bool,
) {
    let uid = original.persistent_volume_uid.to_string();
    wait_until(Duration::from_secs(15), async {
        loop {
            let pv = volumes.get(&original.persistent_volume).await.unwrap();
            assert_eq!(pv.uid().as_deref(), Some(uid.as_str()));
            let already_held = pv.finalizers().iter().any(|f| f == TEST_HOLD);
            if held == already_held {
                return;
            }
            let mut finalizers = pv.finalizers().to_vec();
            finalizers.retain(|value| value != TEST_HOLD);
            if held {
                finalizers.push(TEST_HOLD.into());
            }
            let patch = Patch::Merge(json!({"metadata": {
                "uid":uid,"resourceVersion":pv.resource_version(),"finalizers":finalizers
            }}));
            match volumes
                .patch(&original.persistent_volume, &PatchParams::default(), &patch)
                .await
            {
                Ok(_) => return,
                Err(kube::Error::Api(error)) if error.code == 409 => {
                    sleep(Duration::from_millis(100)).await;
                }
                Err(error) => panic!("could not update fixture observation hold: {error}"),
            }
        }
    })
    .await;
}

async fn wait_phase(
    provider: &DurableKubeVolumes,
    intent: &KubernetesVolumeIntent,
    phase: KubernetesVolumePhase,
) -> KubernetesVolumeRecord {
    wait_until(Duration::from_secs(35), async {
        loop {
            let observed = provider.reconcile(intent).await.unwrap();
            if observed.phase == phase {
                return observed;
            }
            sleep(Duration::from_millis(250)).await;
        }
    })
    .await
}

async fn wait_until<T>(duration: Duration, run: impl std::future::Future<Output = T>) -> T {
    timeout(duration, run)
        .await
        .expect("no terminal observation for the original managed volume")
}

fn apply(config: &str, context: &str, object: &Value) {
    let mut child = Command::new("kubectl")
        .args([
            "--kubeconfig",
            config,
            "--context",
            context,
            "apply",
            "-f",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(object).unwrap())
        .unwrap();
    assert!(child.wait().unwrap().success());
}

fn assert_forbidden<T>(response: Result<T, kube::Error>) {
    assert!(matches!(response, Err(kube::Error::Api(err)) if err.code == 403));
}

fn backing_present(node: &str, handle: Uuid) -> bool {
    let path = format!("/var/lib/csi-hostpath-data/{handle}");
    let observed = Command::new("docker")
        .args(["exec", node, "test", "-d", &path])
        .output()
        .unwrap();
    match observed.status.code() {
        Some(0) => true,
        Some(1) if observed.stderr.is_empty() => false,
        _ => panic!("could not inspect the original CSI directory"),
    }
}
