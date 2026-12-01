use std::{
    env,
    net::SocketAddr,
    path::{Path, PathBuf},
    str::FromStr,
    sync::Arc,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use kube::{
    ResourceExt,
    api::{DeleteParams, ListParams, Patch, PatchParams, PostParams, Preconditions},
};
use rcgen::{
    BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio::{net::TcpListener, sync::oneshot, task::JoinHandle};

use crate::{FirecrackerNodeRouter, FirecrackerNodeServer, NodeRoute, RouteError};

use super::*;

async fn fixture_pool(url_file: &Path) -> sqlx::PgPool {
    let url = std::fs::read_to_string(url_file).unwrap();
    let options = PgConnectOptions::from_str(url.trim())
        .unwrap_or_else(|_| panic!("invalid fixture database options"));
    assert_eq!(options.get_host(), "127.0.0.1");
    assert_eq!(options.get_database(), Some("goldenhoop_fixture"));
    PgPoolOptions::new()
        .max_connections(3)
        .connect_with(options)
        .await
        .unwrap()
}

#[tokio::test]
#[ignore = "requires the disposable loopback PostgreSQL fixture"]
async fn real_postgres_serializes_create_and_stop() {
    use super::request::ReservationUpdate;

    let url = PathBuf::from(env::var_os("GH_VM_FIXTURE_DATABASE_FILE").unwrap());
    let a = fixture_pool(&url).await;
    let b = fixture_pool(&url).await;
    sqlx::raw_sql(NODE_VM_JOURNAL_SCHEMA)
        .execute(&a)
        .await
        .unwrap();
    let install = Uuid::new_v4();
    let left = NodeVmJournal::new(a.clone(), install).await.unwrap();
    let right = NodeVmJournal::new(b.clone(), install).await.unwrap();
    let scope = "d".repeat(64);
    let created = Utc::now();
    let request = NodeVmLaunchRequest {
        sandbox: Uuid::new_v4(),
        generation: 1,
        image: format!("sha256:{}", "a".repeat(64)),
        created_at: created,
        expires_at: created + chrono::TimeDelta::seconds(180),
        resources: ResourceLimits {
            cpu_millis: 500,
            memory_bytes: 256 * MIB,
            pids: 64,
        },
    };
    let id = request.sandbox;
    let (first, next) = tokio::join!(
        left.prepare_reservation(&scope, &request),
        right.prepare_reservation(&scope, &request),
    );
    let intent = first.unwrap().intent;
    assert_eq!(next.unwrap().intent, intent);
    let (first, next) = tokio::join!(
        left.claim_reservation(&scope, id),
        right.claim_reservation(&scope, id),
    );
    assert_ne!(first.unwrap(), next.unwrap());
    let pod_uid = Uuid::new_v4();
    right
        .update_reservation(&scope, id, ReservationUpdate::Record(pod_uid))
        .await
        .unwrap();
    assert!(matches!(
        left.update_reservation(&scope, id, ReservationUpdate::Record(Uuid::new_v4()))
            .await,
        Err(NodeVmWorkerError::Conflict)
    ));
    let placement = NodeVmPlacement {
        installation: install,
        sandbox: id,
        submission: intent.submission,
        generation: intent.generation,
        namespace_uid: Uuid::new_v4(),
        pod_uid,
        pod_resource_version: "5".into(),
        node: "fixture-worker".into(),
        node_uid: Uuid::new_v4(),
        node_boot_id: Uuid::new_v4(),
    };
    let (stopped, bound) = tokio::join!(
        left.update_reservation(&scope, id, ReservationUpdate::Stop),
        right.bind_reservation(&scope, id, placement.clone()),
    );
    assert!(stopped.unwrap().stop_requested);
    let boot_inserted = match bound {
        Ok(_) => {
            assert_eq!(left.read(id).await.unwrap().phase, NodeVmPhase::Collecting);
            true
        }
        Err(NodeVmWorkerError::Phase) => {
            assert!(matches!(
                left.read(id).await,
                Err(NodeVmWorkerError::Missing)
            ));
            false
        }
        Err(other) => panic!("unexpected bind result: {other}"),
    };
    assert!(matches!(
        right.bind_reservation(&scope, id, placement).await,
        Err(NodeVmWorkerError::Phase)
    ));
    assert!(!right.claim_reservation(&scope, id).await.unwrap());
    assert_eq!(
        right
            .prepare_reservation(&scope, &request)
            .await
            .unwrap()
            .intent,
        intent
    );
    assert!(matches!(
        left.read_reservation(&"e".repeat(64), id).await,
        Err(NodeVmWorkerError::Conflict)
    ));
    let unopened = NodeVmLaunchRequest {
        sandbox: Uuid::new_v4(),
        ..request.clone()
    };
    assert!(
        left.fence_reservation_creation(&scope, unopened.sandbox)
            .await
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        right.prepare_reservation(&scope, &unopened).await,
        Err(NodeVmWorkerError::Phase)
    ));
    assert!(matches!(
        right.read_reservation(&scope, unopened.sandbox).await,
        Err(NodeVmWorkerError::Missing)
    ));
    let racing = NodeVmLaunchRequest {
        sandbox: Uuid::new_v4(),
        ..request
    };
    let (prepared, fenced) = tokio::join!(
        left.prepare_reservation(&scope, &racing),
        right.fence_reservation_creation(&scope, racing.sandbox)
    );
    match (prepared, fenced.unwrap()) {
        (Ok(prepared), Some(original)) => {
            assert_eq!(prepared.intent, original.intent);
            assert_eq!(original.phase, NodeVmReservationPhase::Prepared);
        }
        (Err(NodeVmWorkerError::Phase), None) => {}
        _ => panic!("fence and prepare did not serialize on the original identity"),
    }
    #[cfg(feature = "runtime")]
    {
        let deadline = Utc::now() - chrono::TimeDelta::seconds(1);
        let expired = NodeVmLaunchRequest {
            sandbox: Uuid::new_v4(),
            generation: 9_007_199_254_740_991,
            created_at: deadline - chrono::TimeDelta::seconds(10),
            expires_at: deadline,
            ..racing
        };
        left.prepare_reservation(&scope, &expired).await.unwrap();
        let active = right
            .active_reservations(&scope, expired.generation, true)
            .await
            .unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].request, expired);
        assert!(matches!(
            right
                .active_reservations(&"e".repeat(64), expired.generation, false)
                .await,
            Err(NodeVmWorkerError::Conflict)
        ));
        assert!(
            right
                .active_reservations(&scope, 1, true)
                .await
                .unwrap()
                .is_empty()
        );
        println!(
            "FIRECRACKER_PUBLIC_SWEEP {}",
            json!({"preservedProbeGeneration": true, "foundExpiredRequest": true, "changedScopeRefused": true})
        );
    }
    println!(
        "FIRECRACKER_POSTGRES_EVIDENCE {}",
        json!({
            "submissionId": intent.submission, "podUid": pod_uid, "oneCommittedGrant": true,
            "replacementUidRefused": true, "bindAndStopSerialized": true, "bootInsertedDuringRace": boot_inserted,
            "changedScopeRefused": true, "lateBindAndGrantRefused": true,
            "unopenedFenced": true, "prepareAndUnopenedFenceSerialized": true,
        })
    );
    a.close().await;
    b.close().await;
}

async fn fixture_config(client: &Client, installation: Uuid) -> (NodeVmScope, String, Uuid) {
    let nodes = Api::<Node>::all(client.clone());
    let mut all = nodes.list(&ListParams::default()).await.unwrap().items;
    assert_eq!(all.len(), 2);
    let index = all
        .iter()
        .position(|node| node.name_any().ends_with("-worker"))
        .unwrap();
    let worker = all.swap_remove(index);
    let worker_name = worker.name_any();
    let worker_uid = worker.uid().unwrap().parse().unwrap();
    let other = all.pop().unwrap();
    nodes
        .patch(
            &worker_name,
            &PatchParams::default(),
            &Patch::Merge(json!({
                "metadata":{"labels":{(POOL_LABEL):"hardware"}}
            })),
        )
        .await
        .unwrap();
    let namespace = Api::<Namespace>::all(client.clone())
        .create(
            &PostParams::default(),
            &Namespace {
                metadata: ObjectMeta {
                    name: Some("node-vm-hardware".into()),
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
        installation,
        pool: "hardware".into(),
        reservation_image: env::var("GH_VM_FIXTURE_HOLDER_IMAGE").unwrap(),
        eligible_nodes: BTreeMap::from([
            (worker_name, worker_uid),
            (other.name_any(), other.uid().unwrap().parse().unwrap()),
        ]),
    };
    (
        scope,
        other.name_any(),
        other.uid().unwrap().parse().unwrap(),
    )
}

fn launch(image: &str, ttl: i64) -> NodeVmLaunchRequest {
    let created_at = Utc::now();
    NodeVmLaunchRequest {
        sandbox: Uuid::new_v4(),
        generation: 1,
        image: image.to_owned(),
        created_at,
        expires_at: created_at + chrono::TimeDelta::seconds(ttl),
        resources: ResourceLimits {
            cpu_millis: 500,
            memory_bytes: 256 * MIB,
            pids: 64,
        },
    }
}

async fn replace_holder(client: &Client, scope: &NodeVmScope, original: &NodeVmBoot) -> NodeVmBoot {
    let intent = &original.intent;
    let pods = Api::<Pod>::namespaced(client.clone(), &scope.namespace);
    let pod = pods
        .create(
            &PostParams::default(),
            &scope.reservation_pod(intent).unwrap(),
        )
        .await
        .unwrap();
    let uid = pod.uid().unwrap().parse().unwrap();
    let placement = tokio::time::timeout(Duration::from_secs(35), async {
        loop {
            if let Some(receipt) = scope.observe(client, intent, uid).await.unwrap() {
                break receipt;
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    })
    .await
    .unwrap();
    NodeVmBoot {
        placement,
        ..original.clone()
    }
}

async fn wait_boot(controller: &NodeVmController, sandbox: Uuid) -> NodeVmBoot {
    tokio::time::timeout(Duration::from_secs(38), async {
        loop {
            let observed = controller.reconcile(sandbox).await.unwrap();
            if let Some(boot) = observed.boot {
                break boot.boot;
            }
            tokio::time::sleep(Duration::from_millis(140)).await;
        }
    })
    .await
    .unwrap()
}

async fn prebind_stop_cases(
    controller: &NodeVmController,
    journal: &NodeVmJournal,
    pods: &Api<Pod>,
    scope: &NodeVmScope,
    image: &str,
) {
    let stopped = launch(image, 120);
    let prepared = controller.prepare(&stopped).await.unwrap();
    let withdrawn = controller.request_stop(stopped.sandbox).await.unwrap();
    assert_eq!(withdrawn.phase, NodeVmReservationPhase::Withdrawn);
    assert!(
        controller
            .reconcile(stopped.sandbox)
            .await
            .unwrap()
            .boot
            .is_none()
    );
    assert!(
        !journal
            .claim_reservation(&controller.scope_digest, stopped.sandbox)
            .await
            .unwrap()
    );
    assert!(
        pods.get_opt(&reservation_name(prepared.intent.submission))
            .await
            .unwrap()
            .is_none()
    );

    let pending = launch(image, 120);
    let prepared = controller.prepare(&pending).await.unwrap();
    assert!(
        journal
            .claim_reservation(&controller.scope_digest, pending.sandbox)
            .await
            .unwrap()
    );
    controller.request_stop(pending.sandbox).await.unwrap();
    let unknown = controller.reconcile(pending.sandbox).await.unwrap();
    assert_eq!(
        unknown.reservation.phase,
        NodeVmReservationPhase::Submitting
    );
    assert!(unknown.reservation.stop_requested && unknown.boot.is_none());
    // The authorized API write arrives after cancellation. The committed
    // stop admits collection of the exact held Pod and forbids native boot.
    let late = pods
        .create(
            &PostParams::default(),
            &scope.reservation_pod(&prepared.intent).unwrap(),
        )
        .await
        .unwrap();
    release(controller, pending.sandbox).await;
    assert!(pods.get_opt(&late.name_any()).await.unwrap().is_none());
    assert!(matches!(
        journal.read(pending.sandbox).await,
        Err(NodeVmWorkerError::Missing)
    ));
}

#[tokio::test]
#[ignore = "requires a disposable two-node kind cluster and loopback PostgreSQL"]
async fn real_kind_firecracker_reservation_recovers_lost_post() {
    let kube = crate::node_vm::tests::fixture_kube_config().await;
    let client = Client::try_from(kube.clone()).unwrap();
    let (scope, _, _) = fixture_config(&client, Uuid::new_v4()).await;
    let node = scope
        .eligible_nodes
        .keys()
        .find(|name| name.ends_with("-worker"))
        .unwrap();
    Api::<Node>::all(client.clone())
        .patch(
            node,
            &PatchParams::default(),
            &Patch::Merge(json!({"spec":{"unschedulable":true}})),
        )
        .await
        .unwrap();
    let url = PathBuf::from(env::var_os("GH_VM_FIXTURE_DATABASE_FILE").unwrap());
    let first = fixture_pool(&url).await;
    sqlx::raw_sql(NODE_VM_JOURNAL_SCHEMA)
        .execute(&first)
        .await
        .unwrap();
    let journal = NodeVmJournal::new(first.clone(), scope.installation)
        .await
        .unwrap();
    let build = |journal| {
        NodeVmController::new(journal, kube.clone(), kube.clone(), scope.clone()).unwrap()
    };
    let control = build(journal.clone());
    let pods = Api::<Pod>::namespaced(client.clone(), &scope.namespace);
    let image = format!("sha256:{}", "a".repeat(64));
    prebind_stop_cases(&control, &journal, &pods, &scope, &image).await;
    let input = launch(&image, 120);
    let prepared = control.prepare(&input).await.unwrap();
    let id = input.sandbox;
    assert!(
        journal
            .claim_reservation(&control.scope_digest, id)
            .await
            .unwrap()
    );
    let lost = pods
        .create(
            &PostParams::default(),
            &scope.reservation_pod(&prepared.intent).unwrap(),
        )
        .await
        .unwrap();
    let pod_uid: Uuid = lost.uid().unwrap().parse().unwrap();
    assert!(control.reservation(id).await.unwrap().pod_uid.is_none());
    drop((control, journal));
    first.close().await;
    let second = fixture_pool(&url).await;
    let journal = NodeVmJournal::new(second.clone(), scope.installation)
        .await
        .unwrap();
    let control = build(journal.clone());
    let original = control.reconcile(id).await.unwrap();
    assert_eq!(original.reservation.pod_uid, Some(pod_uid));
    assert_eq!(original.reservation.phase, NodeVmReservationPhase::Recorded);
    assert!(original.boot.is_none());
    assert!(
        !journal
            .claim_reservation(&control.scope_digest, id)
            .await
            .unwrap()
    );
    control.request_stop(id).await.unwrap();
    release(&control, id).await;
    assert!(pods.get_opt(&lost.name_any()).await.unwrap().is_none());
    assert!(matches!(
        journal.read(id).await,
        Err(NodeVmWorkerError::Missing)
    ));
    println!(
        "FIRECRACKER_RESERVATION_EVIDENCE {}",
        json!({
            "postReplyNotRecorded": true, "originalPodUidRecovered": pod_uid, "noSecondPostGrant": true,
            "withdrawnBeforeGrant": true, "latePostCollectedWithoutBoot": true,
            "originalHeldPodRemovedAfterStop": true
        })
    );
    second.close().await;
}

async fn request_holder_deletion(client: &Client, scope: &NodeVmScope, boot: &NodeVmBoot) -> Pod {
    let pods = Api::<Pod>::namespaced(client.clone(), &scope.namespace);
    let name = reservation_name(boot.intent.submission);
    pods.delete(
        &name,
        &DeleteParams {
            preconditions: Some(Preconditions {
                uid: Some(boot.placement.pod_uid.to_string()),
                resource_version: None,
            }),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let deleting = pods.get(&name).await.unwrap();
    assert_eq!(
        deleting.uid().as_deref(),
        Some(boot.placement.pod_uid.to_string().as_str())
    );
    assert!(deleting.metadata.deletion_timestamp.is_some());
    assert_eq!(deleting.finalizers(), [RESERVATION_HOLD]);
    deleting
}

async fn clean_unbound_fixture(client: &Client, scope: &NodeVmScope, boot: &NodeVmBoot) {
    let deleting = request_holder_deletion(client, scope, boot).await;
    let pods = Api::<Pod>::namespaced(client.clone(), &scope.namespace);
    let name = deleting.name_any();
    pods.patch(&name, &PatchParams::default(), &Patch::Merge(json!({
        "metadata":{"uid":deleting.uid(), "resourceVersion":deleting.resource_version(), "finalizers":[]}
    }))).await.unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        while pods.get_opt(&name).await.unwrap().is_some() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();
}

async fn release(controller: &NodeVmController, sandbox: Uuid) {
    tokio::time::timeout(Duration::from_secs(20), async {
        while controller
            .reconcile(sandbox)
            .await
            .unwrap()
            .reservation
            .phase
            != NodeVmReservationPhase::Released
        {
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
    })
    .await
    .unwrap();
}

struct Leaf {
    pem: String,
    key: String,
    pin: String,
}

fn authority(name: &str) -> (String, Issuer<'static, KeyPair>) {
    let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, name);
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    let key = KeyPair::generate().unwrap();
    (
        params.self_signed(&key).unwrap().pem(),
        Issuer::new(params, key),
    )
}

fn leaf(issuer: &Issuer<'_, KeyPair>, name: &str, use_for: ExtendedKeyUsagePurpose) -> Leaf {
    let key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::new(vec![name.into()]).unwrap();
    params.extended_key_usages = vec![use_for];
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    let cert = params.signed_by(&key, issuer).unwrap();
    Leaf {
        pem: cert.pem(),
        key: key.serialize_pem(),
        pin: hex::encode(Sha256::digest(cert.der())),
    }
}

struct Tls {
    node_ca: String,
    controller_ca: String,
    node: Leaf,
    controller: Leaf,
    unregistered: Leaf,
}

struct Listening {
    address: SocketAddr,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl Listening {
    async fn close(self) {
        self.stop.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(10), self.task)
            .await
            .unwrap()
            .unwrap();
    }
}

impl Tls {
    fn new() -> Self {
        let (node_ca, node_issuer) = authority("fixture-firecracker-node");
        let (controller_ca, controller_issuer) = authority("fixture-firecracker-controller");
        Self {
            node_ca,
            controller_ca,
            node: leaf(
                &node_issuer,
                "firecracker-node.test",
                ExtendedKeyUsagePurpose::ServerAuth,
            ),
            controller: leaf(
                &controller_issuer,
                "controller.test",
                ExtendedKeyUsagePurpose::ClientAuth,
            ),
            unregistered: leaf(
                &controller_issuer,
                "unregistered.test",
                ExtendedKeyUsagePurpose::ClientAuth,
            ),
        }
    }

    async fn listen(&self, worker: Arc<NodeVmWorker>) -> Listening {
        let server =
            FirecrackerNodeServer::new(worker, std::slice::from_ref(&self.controller.pin)).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (stop, stopping) = oneshot::channel();
        let (ca, pem, key) = (
            self.controller_ca.clone(),
            self.node.pem.clone(),
            self.node.key.clone(),
        );
        let task = tokio::spawn(async move {
            server
                .serve(
                    listener,
                    ca.as_bytes(),
                    pem.as_bytes(),
                    key.as_bytes(),
                    async {
                        let _ = stopping.await;
                    },
                )
                .await
                .unwrap();
        });
        Listening {
            address,
            stop,
            task,
        }
    }

    fn route(
        &self,
        journal: NodeVmJournal,
        boot: &NodeVmBoot,
        listening: &Listening,
        identity: &Leaf,
        pin: &str,
    ) -> FirecrackerNodeRouter {
        FirecrackerNodeRouter::new(
            journal,
            vec![NodeRoute {
                node: boot.placement.node.clone(),
                address: listening.address,
                tls_name: "firecracker-node.test".into(),
                certificate_sha256: pin.into(),
            }],
            self.node_ca.as_bytes(),
            identity.pem.as_bytes(),
            identity.key.as_bytes(),
        )
        .unwrap()
    }
}

async fn rpc(worker: &FirecrackerNodeRouter, boot: &NodeVmBoot, request: Value) -> Value {
    let operation = request["method"].as_str().unwrap_or("unknown").to_owned();
    let request: AgentRequest = serde_json::from_value(request).unwrap();
    let started = std::time::Instant::now();
    let reply = worker
        .rpc(boot.intent.sandbox, &request)
        .await
        .unwrap_or_else(|error| {
            panic!(
                "guest {operation} unconfirmed after {:?}: {error}",
                started.elapsed()
            )
        });
    let reply = serde_json::to_value(reply).unwrap();
    assert_eq!(reply["status"], "success", "guest {operation}: {reply:?}");
    reply["data"].clone()
}

fn record(cfg: &DriverConfig, boot: &NodeVmBoot) -> Value {
    let path = cfg
        .data_root
        .join("records")
        .join(format!("{}.json", boot.intent.submission));
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn verify_host_collection(cfg: &DriverConfig, boot: &NodeVmBoot, original: &Value) {
    let after = record(cfg, boot);
    assert_eq!(after["owner"], original["owner"]);
    assert_eq!(after["phase"], "collected");
    let generation: Uuid = original["owner"]["generation"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let suffix = format!("{}-{}", cfg.installation_id.simple(), generation.simple());
    assert!(
        !cfg.data_root
            .join("vm")
            .join(&generation.simple().to_string()[..12])
            .exists()
    );
    for cgroup in [format!("ghv-{suffix}"), format!("ghs-{suffix}")] {
        assert!(!Path::new("/sys/fs/cgroup").join(cgroup).exists());
    }
    for actor in ["process", "supervisor"] {
        let pid = original[actor]["pid"].as_u64().unwrap();
        let start = original[actor]["start_ticks"].as_u64().unwrap();
        let process = std::fs::read_to_string(format!("/proc/{pid}/stat"));
        assert!(match process {
            Ok(value) =>
                value
                    .rsplit_once(") ")
                    .unwrap()
                    .1
                    .split_whitespace()
                    .nth(19)
                    .unwrap()
                    .parse::<u64>()
                    .unwrap()
                    != start,
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        });
    }
}

#[tokio::test]
#[ignore = "requires a fresh two-node kind cluster, PostgreSQL and actual host-root KVM"]
async fn real_kind_firecracker_node_boot() {
    let kube = crate::node_vm::tests::fixture_kube_config().await;
    let client = Client::try_from(kube.clone()).unwrap();
    let cfg = DriverConfig::read(&PathBuf::from(
        env::var_os("GH_VM_FIXTURE_NATIVE_CONFIG").unwrap(),
    ))
    .unwrap();
    let url = PathBuf::from(env::var_os("GH_VM_FIXTURE_DATABASE_FILE").unwrap());
    let pool = fixture_pool(&url).await;
    sqlx::raw_sql(NODE_VM_JOURNAL_SCHEMA)
        .execute(&pool)
        .await
        .unwrap();
    let (scope, wrong_node, wrong_uid) = fixture_config(&client, cfg.installation_id).await;
    let journal = NodeVmJournal::new(pool.clone(), cfg.installation_id)
        .await
        .unwrap();
    let control = |journal| {
        NodeVmController::new(journal, kube.clone(), kube.clone(), scope.clone()).unwrap()
    };
    let controller = control(journal.clone());
    let pods = Api::<Pod>::namespaced(client.clone(), &scope.namespace);
    prebind_stop_cases(&controller, &journal, &pods, &scope, &cfg.image).await;

    let original_request = launch(&cfg.image, 240);
    let id = original_request.sandbox;
    let takeover_pool = fixture_pool(&url).await;
    let takeover = NodeVmJournal::new(takeover_pool.clone(), cfg.installation_id)
        .await
        .unwrap();
    let peer = control(takeover.clone());
    let (a, b) = tokio::join!(
        controller.prepare(&original_request),
        peer.prepare(&original_request)
    );
    let prepared = a.unwrap();
    assert_eq!(b.unwrap().intent, prepared.intent);
    let mut changed = original_request.clone();
    changed.resources.cpu_millis += 1;
    assert!(matches!(
        peer.prepare(&changed).await,
        Err(NodeVmWorkerError::Conflict)
    ));
    let (a, b) = tokio::join!(
        journal.claim_reservation(&controller.scope_digest, id),
        takeover.claim_reservation(&peer.scope_digest, id),
    );
    assert_ne!(a.unwrap(), b.unwrap());
    let lost = pods
        .create(
            &PostParams::default(),
            &scope.reservation_pod(&prepared.intent).unwrap(),
        )
        .await
        .unwrap();
    let old_uid: Uuid = lost.uid().unwrap().parse().unwrap();
    assert!(peer.reservation(id).await.unwrap().pod_uid.is_none());
    let boot = wait_boot(&peer, id).await;
    assert_eq!(boot.placement.pod_uid, old_uid);
    drop((peer, takeover));
    takeover_pool.close().await;
    let wrong = NodeVmWorker::new(
        journal.clone(),
        client.clone(),
        scope.clone(),
        wrong_node,
        wrong_uid,
        cfg.clone(),
    )
    .unwrap();
    assert!(matches!(
        wrong.start(id).await,
        Err(NodeVmWorkerError::Ownership)
    ));
    assert_eq!(journal.read(id).await.unwrap().phase, NodeVmPhase::Placed);
    let worker = |journal| {
        NodeVmWorker::new(
            journal,
            client.clone(),
            scope.clone(),
            boot.placement.node.clone(),
            boot.placement.node_uid,
            cfg.clone(),
        )
        .unwrap()
    };
    let tls = Tls::new();
    let listener = tls.listen(Arc::new(worker(journal.clone()))).await;
    let rogue = tls.route(
        journal.clone(),
        &boot,
        &listener,
        &tls.unregistered,
        &tls.node.pin,
    );
    assert!(matches!(rogue.start(id).await, Err(RouteError::Denied)));
    let wrong_pin = tls.route(
        journal.clone(),
        &boot,
        &listener,
        &tls.controller,
        &tls.unregistered.pin,
    );
    assert!(matches!(
        wrong_pin.start(id).await,
        Err(RouteError::Connection)
    ));
    assert_eq!(journal.read(id).await.unwrap().phase, NodeVmPhase::Placed);
    let first = tls.route(
        journal.clone(),
        &boot,
        &listener,
        &tls.controller,
        &tls.node.pin,
    );
    let original = first.start(id).await.unwrap();
    println!("node firecracker: original manager start confirmed");
    let original_native = record(&cfg, &boot);
    let execution = Uuid::new_v4();
    let script = "from pathlib import Path\nfrom time import sleep\nroot = Path('/workspace')\n\
        (root/'entered').write_text('entered')\nwhile not (root/'release').is_file(): sleep(.05)\n\
        with (root/'marker').open('a') as f: f.write('once\\n')\nprint('node-boot', end='')\n";
    let command = json!({"argv":["python3","-c",script], "timeout_seconds":160,
                        "max_output_bytes":4096});
    rpc(
        &first,
        &boot,
        json!({"method":"start","id":execution,"command":command}),
    )
    .await;
    let entered = AgentRequest::ReadFile {
        path: "entered".into(),
        max_bytes: 64,
    };
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if matches!(
                first.rpc(id, &entered).await.unwrap(),
                AgentReply::Success(_)
            ) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();
    println!("node firecracker: guest command entered");
    listener.close().await;
    drop((first, journal, controller, wrong, rogue, wrong_pin));
    pool.close().await;
    let pool = fixture_pool(&url).await;
    let journal = NodeVmJournal::new(pool, cfg.installation_id).await.unwrap();
    let controller = control(journal.clone());
    let local = Arc::new(worker(journal.clone()));
    let listener = tls.listen(local.clone()).await;
    let second = tls.route(
        journal.clone(),
        &boot,
        &listener,
        &tls.controller,
        &tls.node.pin,
    );
    assert_eq!(second.start(id).await.unwrap(), original);
    assert_eq!(record(&cfg, &boot)["process"], original_native["process"]);
    println!("node firecracker: original VM confirmed after reconnect");
    assert_eq!(
        second.inspect(id).await.unwrap().state,
        ObservedState::Running
    );
    let waiting = rpc(&second, &boot, json!({"method":"inspect","id":execution})).await;
    assert_eq!(waiting["value"]["state"], "running");
    rpc(
        &second,
        &boot,
        json!({"method":"write_file","path":"release","data_base64":"MQ=="}),
    )
    .await;
    let released = rpc(
        &second,
        &boot,
        json!({"method":"read_file","path":"release","max_bytes":64}),
    )
    .await;
    assert_eq!(released["value"]["data_base64"], "MQ==");
    println!("node firecracker: command release file verified");
    let mut last = Value::Null;
    let wait = tokio::time::timeout(Duration::from_secs(40), async {
        loop {
            last = rpc(&second, &boot, json!({"method":"inspect","id":execution})).await;
            if matches!(
                last["value"]["state"].as_str(),
                Some("succeeded" | "failed" | "cancelled" | "timed_out")
            ) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    })
    .await;
    let events = rpc(
        &second,
        &boot,
        json!({"method":"events","id":execution,"after":0}),
    )
    .await;
    assert!(
        wait.is_ok()
            && last["value"]["state"] == "succeeded"
            && last["value"]["exit_code"] == 0
            && last["value"]["cleanup"] == "complete",
        "original execution did not complete: state={last} events={events}"
    );
    assert_eq!(
        events["value"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["kind"] == "completed")
            .count(),
        1
    );
    let file = rpc(
        &second,
        &boot,
        json!({"method":"read_file","path":"marker","max_bytes":64}),
    )
    .await;
    assert_eq!(
        STANDARD
            .decode(file["value"]["data_base64"].as_str().unwrap())
            .unwrap(),
        b"once\n"
    );

    request_holder_deletion(&client, &scope, &boot).await;
    assert!(matches!(
        journal.release_reservation(&client, &scope, id).await,
        Err(NodeVmWorkerError::Phase)
    ));
    assert!(matches!(second.collect(id).await, Err(RouteError::Denied)));
    assert!(second.start(id).await.is_err());
    controller.request_stop(id).await.unwrap();
    let receipt = second.collect(id).await.unwrap();
    assert_eq!(
        receipt,
        FixedBootClosure::NativeCollected {
            closure: goldenhoop_runtime::InitialBootClosure {
                handle: original,
                ever_ready: true
            }
        }
    );
    verify_host_collection(&cfg, &boot, &original_native);
    println!("node firecracker: original VMM and host resources verified absent");
    assert_eq!(second.collect(id).await.unwrap(), receipt);
    release(&controller, id).await;
    let replacement = replace_holder(&client, &scope, &boot).await;
    assert_ne!(replacement.placement.pod_uid, boot.placement.pod_uid);
    let retained = controller.reconcile(id).await.unwrap();
    assert_eq!(retained.reservation.phase, NodeVmReservationPhase::Released);
    assert_eq!(
        retained.boot.unwrap().boot.placement.pod_uid,
        boot.placement.pod_uid
    );
    assert!(
        journal
            .release_reservation(&client, &scope, id)
            .await
            .unwrap()
    );
    let pods = Api::<Pod>::namespaced(client.clone(), &scope.namespace);
    assert_eq!(
        pods.get(&reservation_name(boot.intent.submission))
            .await
            .unwrap()
            .uid()
            .unwrap(),
        replacement.placement.pod_uid.to_string()
    );
    clean_unbound_fixture(&client, &scope, &replacement).await;

    let unused = launch(&cfg.image, 120);
    controller.prepare(&unused).await.unwrap();
    let unused = wait_boot(&controller, unused.sandbox).await;
    let pin = local.local_scope(&unused).unwrap();
    let prepared = journal
        .mutate(unused.intent.sandbox, Mutation::Start(&pin))
        .await
        .unwrap();
    let late = prepared.boot.native().unwrap();
    controller
        .request_stop(unused.intent.sandbox)
        .await
        .unwrap();
    assert_eq!(
        second.collect(unused.intent.sandbox).await.unwrap(),
        FixedBootClosure::UnstartedFenced
    );
    assert!(local.driver.create(&late.0, &late.1).await.is_err());
    assert!(
        local
            .driver
            .fixed_boot_handle(&late.0, &late.1)
            .await
            .unwrap()
            .is_none()
    );
    release(&controller, unused.intent.sandbox).await;

    let expiring = launch(&cfg.image, 120);
    controller.prepare(&expiring).await.unwrap();
    let expiring = wait_boot(&controller, expiring.sandbox).await;
    let ttl = expiring.intent.sandbox;
    let pin = local.local_scope(&expiring).unwrap();
    let pending = journal.mutate(ttl, Mutation::Start(&pin)).await.unwrap();
    let (native, request) = pending.boot.native().unwrap();
    // The native reply has not been committed to the controller journal.
    let acknowledged_by_manager = local.driver.create(&native, &request).await.unwrap();
    let original_ttl = record(&cfg, &expiring);
    assert!(journal.read(ttl).await.unwrap().handle.is_none());
    assert_eq!(second.start(ttl).await.unwrap(), acknowledged_by_manager);
    assert_eq!(record(&cfg, &expiring)["process"], original_ttl["process"]);
    assert!(matches!(
        local.collect_expired(ttl).await,
        Err(NodeVmWorkerError::Phase)
    ));
    let remaining = (expiring.intent.expires_at - Utc::now())
        .to_std()
        .unwrap_or_default();
    tokio::time::sleep(remaining + Duration::from_millis(150)).await;
    let stopped = controller.reconcile(ttl).await.unwrap();
    assert!(stopped.reservation.stop_requested);
    assert_eq!(stopped.reservation.phase, NodeVmReservationPhase::Recorded);
    assert!(matches!(
        local.collect_expired(ttl).await.unwrap(),
        FixedBootClosure::NativeCollected { .. }
    ));
    verify_host_collection(&cfg, &expiring, &original_ttl);
    release(&controller, ttl).await;
    listener.close().await;
    assert_eq!(second.collect(id).await.unwrap(), receipt);

    assert_eq!(journal.read(id).await.unwrap().phase, NodeVmPhase::Closed);
    assert_eq!(
        journal.read(unused.intent.sandbox).await.unwrap().phase,
        NodeVmPhase::Closed
    );
    assert_eq!(journal.read(ttl).await.unwrap().phase, NodeVmPhase::Closed);
    println!(
        "FIRECRACKER_NODE_EVIDENCE {}",
        json!({
            "originalPodUid": boot.placement.pod_uid, "replacementPodUid": replacement.placement.pod_uid,
            "nodeUid": boot.placement.node_uid, "nodeBootId": boot.placement.node_boot_id,
            "nativeGeneration": original_native["owner"]["generation"], "executionId": execution,
            "wrongNodeRefused": true, "originalGuestRecovered": true, "commandRanOnce": true,
            "inFlightExecutionRecovered": true, "unrecordedStartReplyRecovered": true,
            "replacementBindingRefused": true, "lateManagerCallFenced": true,
            "unregisteredControllerRefused": true, "wrongNodeCertificateRefused": true,
            "reservationHeldUntilNativeReceipt": true, "replacementReservationUntouched": true,
            "receiptRecoveredWithNodeOffline": true,
            "singleKubernetesPostGrant": true, "originalReservationAfterLostReply": true,
            "unsubmittedWithdrawn": true, "lateReservationReleasedWithoutNativeBoot": true,
            "originalCollected": true, "ttlCollected": true,
        })
    );
}
