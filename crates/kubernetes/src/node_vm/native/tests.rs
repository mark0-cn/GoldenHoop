use std::{
    env,
    path::{Path, PathBuf},
    str::FromStr,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use kube::{
    ResourceExt,
    api::{DeleteParams, ListParams, Patch, PatchParams, PostParams, Preconditions},
};
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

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

async fn fixture_config(client: &Client, cfg: &DriverConfig) -> (NodeVmScope, String, Uuid) {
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
        installation: cfg.installation_id,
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

async fn place(
    client: &Client,
    scope: &NodeVmScope,
    cfg: &DriverConfig,
    ttl: i64,
    same: Option<&NodeVmBoot>,
) -> NodeVmBoot {
    let created_at = Utc::now();
    let resources = ResourceLimits {
        cpu_millis: 500,
        memory_bytes: 256 * MIB,
        pids: 64,
    };
    let intent = same
        .map(|boot| boot.intent.clone())
        .unwrap_or_else(|| NodeVmIntent {
            sandbox: Uuid::new_v4(),
            submission: Uuid::new_v4(),
            generation: 1,
            expires_at: created_at + chrono::TimeDelta::seconds(ttl),
            host_cpu_millis: 500,
            host_memory_mib: 544,
        });
    let pods = Api::<Pod>::namespaced(client.clone(), &scope.namespace);
    let pod = pods
        .create(
            &PostParams::default(),
            &scope.reservation_pod(&intent).unwrap(),
        )
        .await
        .unwrap();
    let uid = pod.uid().unwrap().parse().unwrap();
    let placement = tokio::time::timeout(Duration::from_secs(35), async {
        loop {
            if let Some(receipt) = scope.observe(client, &intent, uid).await.unwrap() {
                break receipt;
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    })
    .await
    .unwrap();
    NodeVmBoot {
        intent,
        placement,
        image: cfg.image.clone(),
        created_at: same.map_or(created_at, |boot| boot.created_at),
        resources,
    }
}

async fn delete_holder(client: &Client, scope: &NodeVmScope, boot: &NodeVmBoot) {
    let pods = Api::<Pod>::namespaced(client.clone(), &scope.namespace);
    let name = format!("ghvm-{}", boot.intent.submission.simple());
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
    tokio::time::timeout(Duration::from_secs(15), async {
        while pods.get_opt(&name).await.unwrap().is_some() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();
}

async fn rpc(worker: &NodeVmWorker, boot: &NodeVmBoot, request: Value) -> Value {
    let request: AgentRequest = serde_json::from_value(request).unwrap();
    let reply =
        serde_json::to_value(worker.rpc(boot.intent.sandbox, &request).await.unwrap()).unwrap();
    assert_eq!(reply["status"], "success", "{reply:?}");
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
    let client = crate::node_vm::tests::fixture_client().await;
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
    let (scope, wrong_node, wrong_uid) = fixture_config(&client, &cfg).await;
    let journal = NodeVmJournal::new(pool.clone(), cfg.installation_id)
        .await
        .unwrap();
    let boot = place(&client, &scope, &cfg, 180, None).await;
    let id = boot.intent.sandbox;
    journal.bind(&client, &scope, &boot).await.unwrap();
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
    let first = worker(journal.clone());
    let original = first.start(id).await.unwrap();
    let original_native = record(&cfg, &boot);
    let execution = Uuid::new_v4();
    let command = json!({"argv":["/bin/sh","-c",
        "printf entered > entered; while [ ! -f release ]; do sleep .05; done; printf 'once\\n' >> marker; printf node-boot"],
        "timeout_seconds":45, "max_output_bytes":4096});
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
    drop((first, journal, wrong));
    pool.close().await;
    let pool = fixture_pool(&url).await;
    let journal = NodeVmJournal::new(pool, cfg.installation_id).await.unwrap();
    let second = worker(journal.clone());
    assert_eq!(second.start(id).await.unwrap(), original);
    assert_eq!(record(&cfg, &boot)["process"], original_native["process"]);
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
    let data = tokio::time::timeout(Duration::from_secs(25), async {
        loop {
            let data = rpc(&second, &boot, json!({"method":"inspect","id":execution})).await;
            if data["value"]["state"] == "succeeded" {
                break data;
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(data["value"]["exit_code"], 0);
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

    delete_holder(&client, &scope, &boot).await;
    let replacement = place(&client, &scope, &cfg, 180, Some(&boot)).await;
    assert_ne!(replacement.placement.pod_uid, boot.placement.pod_uid);
    assert!(matches!(
        journal.bind(&client, &scope, &replacement).await,
        Err(NodeVmWorkerError::Conflict)
    ));
    assert!(second.start(id).await.is_err());
    journal.request_stop(id).await.unwrap();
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
    assert_eq!(second.collect(id).await.unwrap(), receipt);
    delete_holder(&client, &scope, &replacement).await;

    let unused = place(&client, &scope, &cfg, 120, None).await;
    journal.bind(&client, &scope, &unused).await.unwrap();
    let pin = second.local_scope(&unused).unwrap();
    let prepared = journal
        .mutate(unused.intent.sandbox, Mutation::Start(&pin))
        .await
        .unwrap();
    let late = prepared.boot.native().unwrap();
    journal.request_stop(unused.intent.sandbox).await.unwrap();
    assert_eq!(
        second.collect(unused.intent.sandbox).await.unwrap(),
        FixedBootClosure::UnstartedFenced
    );
    assert!(second.driver.create(&late.0, &late.1).await.is_err());
    assert!(
        second
            .driver
            .fixed_boot_handle(&late.0, &late.1)
            .await
            .unwrap()
            .is_none()
    );
    delete_holder(&client, &scope, &unused).await;

    let expiring = place(&client, &scope, &cfg, 60, None).await;
    journal.bind(&client, &scope, &expiring).await.unwrap();
    let ttl = expiring.intent.sandbox;
    let pin = second.local_scope(&expiring).unwrap();
    let pending = journal.mutate(ttl, Mutation::Start(&pin)).await.unwrap();
    let (native, request) = pending.boot.native().unwrap();
    // The native reply has not been committed to the controller journal.
    let acknowledged_by_manager = second.driver.create(&native, &request).await.unwrap();
    let original_ttl = record(&cfg, &expiring);
    assert!(journal.read(ttl).await.unwrap().handle.is_none());
    assert_eq!(second.start(ttl).await.unwrap(), acknowledged_by_manager);
    assert_eq!(record(&cfg, &expiring)["process"], original_ttl["process"]);
    assert!(matches!(
        second.collect_expired(ttl).await,
        Err(NodeVmWorkerError::Phase)
    ));
    let remaining = (expiring.intent.expires_at - Utc::now())
        .to_std()
        .unwrap_or_default();
    tokio::time::sleep(remaining + Duration::from_millis(150)).await;
    assert!(matches!(
        second.collect_expired(ttl).await.unwrap(),
        FixedBootClosure::NativeCollected { .. }
    ));
    verify_host_collection(&cfg, &expiring, &original_ttl);
    delete_holder(&client, &scope, &expiring).await;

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
            "originalCollected": true, "ttlCollected": true,
        })
    );
}
