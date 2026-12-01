//! Real job, PVC, and PostgreSQL observations in the scoped kind fixture.
use std::str::FromStr;

use base64::{Engine, engine::general_purpose::STANDARD};
use goldenhoop_protocol::{AgentReply, AgentRequest, AgentResponse, CleanupState, CommandSpec};
use k8s_openapi::api::core::v1::{PersistentVolume, PersistentVolumeClaim};
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};

use super::*;
use crate::{
    ALLOCATION_JOURNAL_SCHEMA, DurableKubeVolumes, DurablePhase, DurableReservations, JournalError,
    KUBERNETES_VOLUME_ATTACHMENT_SCHEMA, KUBERNETES_VOLUME_JOURNAL_SCHEMA, KubernetesVolumeIntent,
    KubernetesVolumeMount, KubernetesVolumePhase, ReservationKey, VolumeError, volume_admission,
    volume_writer_identity, volume_writer_rbac,
};

const MARKER: &str = "volumes/data/original.txt";
const PAYLOAD: &[u8] = b"goldenhoop-csi-original\x00\xff";

pub(super) async fn verify(
    worker: &FixtureNode<'_>,
    fixture: &Fixture,
    admin: Config,
    control: ControlReservations,
    image: &str,
) {
    let options = PgConnectOptions::from_str(&env::var("GH_VOLUME_FIXTURE_POSTGRES").unwrap())
        .expect("fixture requires a local PostgreSQL connection");
    assert_eq!(options.get_host(), "127.0.0.1");
    assert_eq!(options.get_database(), Some("goldenhoop_fixture"));
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await
        .unwrap();
    for schema in [
        ALLOCATION_JOURNAL_SCHEMA,
        KUBERNETES_VOLUME_JOURNAL_SCHEMA,
        KUBERNETES_VOLUME_ATTACHMENT_SCHEMA,
    ] {
        sqlx::raw_sql(schema).execute(&pool).await.unwrap();
    }
    let scope = fixture.scope.managed_volumes.clone().unwrap();
    let client = Client::try_from(admin.clone()).unwrap();
    for item in volume_admission(&scope).unwrap()["items"]
        .as_array()
        .unwrap()
    {
        match item["kind"].as_str().unwrap() {
            "ValidatingAdmissionPolicy" => {
                Api::<ValidatingAdmissionPolicy>::all(client.clone())
                    .create(
                        &PostParams::default(),
                        &serde_json::from_value(item.clone()).unwrap(),
                    )
                    .await
                    .unwrap();
            }
            "ValidatingAdmissionPolicyBinding" => {
                Api::<ValidatingAdmissionPolicyBinding>::all(client.clone())
                    .create(
                        &PostParams::default(),
                        &serde_json::from_value(item.clone()).unwrap(),
                    )
                    .await
                    .unwrap();
            }
            _ => panic!("unexpected fixture policy"),
        }
    }
    let token = operator::install_token(
        &admin,
        &fixture.scope,
        &volume_writer_identity(&scope),
        &volume_writer_rbac(&scope).unwrap(),
    )
    .await;
    let mut writer = admin;
    writer.auth_info = AuthInfo {
        token: Some(token.into()),
        ..Default::default()
    };
    let provider = DurableKubeVolumes::new(pool.clone(), writer, scope.clone())
        .await
        .unwrap();
    let original = KubernetesVolumeIntent {
        installation_id: scope.installation_id,
        volume_id: Uuid::new_v4(),
        generation: Uuid::new_v4(),
        creation: Uuid::new_v4(),
        capacity_bytes: 4 * 1024 * 1024,
    };
    provider.prepare(&original).await.unwrap();
    timeout(Duration::from_secs(30), async {
        loop {
            match provider.reconcile(&original).await {
                Ok(row) if row.phase == KubernetesVolumePhase::Ready => break,
                Ok(_) | Err(VolumeError::Admission) => {}
                Err(error) => panic!("unexpected volume creation error: {error:?}"),
            }
            sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .expect("original CSI claim did not become ready");
    let backing = provider.record(&original).await.unwrap().backing.unwrap();
    let raw_claim = Api::<PersistentVolumeClaim>::namespaced(client.clone(), &scope.namespace);
    let raw_pv = Api::<PersistentVolume>::all(client);

    let mut unused = request(
        image,
        provider
            .prepare_mount(&original, Uuid::new_v4(), "data".into(), false)
            .await
            .unwrap(),
    );
    let unused_id = unused.volume_mounts[0].attachment_id;
    let direct = control.prepare(unused.clone()).unwrap();
    assert!(matches!(
        control.submit_once(&direct).await,
        Err(crate::ControlError::Intent)
    ));
    assert!(
        fixture
            .allocations
            .get_opt(&direct.name())
            .await
            .unwrap()
            .is_none()
    );
    let journal = DurableReservations::new(pool.clone(), control)
        .await
        .unwrap();
    let unused_key = journal.prepare(unused.clone()).await.unwrap().key;
    assert!(!released(&pool, unused_id).await);
    assert_eq!(
        journal.request_collection(unused_key).await.unwrap().phase,
        DurablePhase::Withdrawn
    );
    assert!(released(&pool, unused_id).await);
    unused.sandbox_id = Uuid::new_v4();
    assert!(matches!(
        journal.prepare(unused).await,
        Err(JournalError::VolumeUnavailable)
    ));

    let writable = provider
        .prepare_mount(&original, Uuid::new_v4(), "data".into(), false)
        .await
        .unwrap();
    let writable_id = writable.attachment_id;
    let first = journal
        .prepare(request(image, writable.clone()))
        .await
        .unwrap()
        .key;
    let (rw_name, rw_uid) = bound(&journal, fixture, first).await;
    let readonly = provider
        .prepare_mount(&original, Uuid::new_v4(), "data".into(), true)
        .await
        .unwrap();
    let readonly_id = readonly.attachment_id;
    let second_request = request(image, readonly.clone());
    assert!(matches!(
        journal.prepare(second_request.clone()).await,
        Err(JournalError::VolumeUnavailable)
    ));
    assert!(matches!(
        provider.request_collection(&original).await,
        Err(VolumeError::Conflict)
    ));
    assert!(!released(&pool, writable_id).await);
    let a = agent::Client {
        worker,
        name: &rw_name,
        uid: &rw_uid,
    };
    assert!(matches!(
        a.rpc(&AgentRequest::WriteFile {
            path: MARKER.into(),
            data_base64: STANDARD.encode(PAYLOAD)
        })
        .await,
        AgentReply::Success(AgentResponse::Ok)
    ));
    assert_marker(&a).await;
    let old_dir = csi_dir(&rw_uid, &writable);
    worker.run(&["test", "-d", &old_dir], None).await;
    // Persist the stop before collection and refuse to reuse the claim early.
    journal.request_collection(first).await.unwrap();
    assert!(matches!(
        journal.prepare(second_request.clone()).await,
        Err(JournalError::VolumeUnavailable)
    ));
    let first_receipt = collect(&journal, first).await;
    worker.run(&["test", "!", "-e", &old_dir], None).await;
    assert!(!released(&pool, writable_id).await);
    assert!(matches!(
        journal.prepare(second_request.clone()).await,
        Err(JournalError::VolumeUnavailable)
    ));
    acknowledge(&journal, first).await;
    assert!(released(&pool, writable_id).await);
    assert!(
        fixture
            .allocations
            .get_opt(&rw_name)
            .await
            .unwrap()
            .is_none()
    );
    assert!(fixture.pods.get_opt(&rw_name).await.unwrap().is_none());
    assert_eq!(
        raw_claim
            .get(&original.claim_name())
            .await
            .unwrap()
            .uid()
            .unwrap(),
        backing.claim_uid.to_string()
    );
    assert_eq!(
        raw_pv
            .get(&backing.persistent_volume)
            .await
            .unwrap()
            .uid()
            .unwrap(),
        backing.persistent_volume_uid.to_string()
    );

    let second = journal.prepare(second_request).await.unwrap().key;
    let (ro_name, ro_uid) = bound(&journal, fixture, second).await;
    assert_ne!(rw_uid, ro_uid);
    let a = agent::Client {
        worker,
        name: &ro_name,
        uid: &ro_uid,
    };
    assert_marker(&a).await;
    let id = Uuid::new_v4();
    let code = r#"
import errno, os, sys
try:
    fd = os.open(sys.argv[1], os.O_WRONLY)
except OSError as exc:
    assert exc.errno == errno.EROFS, exc
else:
    os.close(fd)
    raise AssertionError("CSI mount writable inside original sandbox")
"#;
    let command = CommandSpec::new(["python3", "-c", code, MARKER]);
    a.rpc(&AgentRequest::Start { id, command })
        .await
        .into_result()
        .unwrap();
    timeout(Duration::from_secs(10), async {
        loop {
            let AgentResponse::Execution(row) = a
                .rpc(&AgentRequest::Inspect { id })
                .await
                .into_result()
                .unwrap()
            else {
                panic!("missing read-only probe execution")
            };
            if row.state.is_terminal() {
                if row.exit_code != Some(0) {
                    let events = a.rpc(&AgentRequest::Events { id, after: 0 }).await;
                    panic!("read-only mount probe failed: {row:?}: {events:?}");
                }
                assert_eq!(row.cleanup, CleanupState::Complete);
                break;
            }
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("read-only mount verification did not finish");
    assert_marker(&a).await;
    journal.request_collection(second).await.unwrap();
    let second_receipt = collect(&journal, second).await;
    assert!(!released(&pool, readonly_id).await);
    acknowledge(&journal, second).await;
    assert!(released(&pool, readonly_id).await);
    worker
        .run(&["test", "!", "-e", &csi_dir(&ro_uid, &readonly)], None)
        .await;
    assert!(
        fixture
            .allocations
            .get_opt(&ro_name)
            .await
            .unwrap()
            .is_none()
    );
    assert!(fixture.pods.get_opt(&ro_name).await.unwrap().is_none());
    provider.request_collection(&original).await.unwrap();
    timeout(Duration::from_secs(40), async {
        while provider.reconcile(&original).await.unwrap().phase != KubernetesVolumePhase::Collected
        {
            sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .expect("CSI provisioner did not reclaim the original backing");
    assert!(
        raw_claim
            .get_opt(&original.claim_name())
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        raw_pv
            .get_opt(&backing.persistent_volume)
            .await
            .unwrap()
            .is_none()
    );
    let handle: Uuid = writable
        .csi_handle
        .parse()
        .expect("fixture hostpath handle");
    worker
        .run(
            &[
                "test",
                "!",
                "-e",
                &format!("/var/lib/csi-hostpath-data/{handle}"),
            ],
            None,
        )
        .await;
    println!(
        "goldenhoop-original-csi-handoff={}",
        json!({
            "original_pvc_uid":backing.claim_uid, "original_pv_uid":backing.persistent_volume_uid,
            "first_pod_uid":rw_uid, "next_pod_uid":ro_uid, "first_allocation_uid":first_receipt.allocation_uid,
            "next_allocation_uid":second_receipt.allocation_uid, "first_attachment":writable_id,
            "next_attachment":readonly_id, "withdrawn_without_api_released":true,
            "released_attachment_identity_reuse_denied":true,
            "direct_submission_without_journal_denied":true,
            "simultaneous_holder_and_provider_delete_denied":true, "retry_while_collecting_denied":true,
        "retry_after_original_unmount_before_ack_denied":true,
            "data_persisted_in_distinct_read_only_pod":true, "workload_write_errno":"EROFS",
            "native_unpublish_and_database_ack_observed":true, "original_csi_backing_reclaimed":true,
        })
    );
}

fn request(image: &str, mount: KubernetesVolumeMount) -> ReservationRequest {
    ReservationRequest {
        sandbox_id: Uuid::new_v4(),
        generation: 1,
        expires_at: Utc::now() + TimeDelta::minutes(3),
        image: image.into(),
        cpu_millis: 250,
        memory_mib: 384,
        confirm_native_exit: true,
        supervised_agent: true,
        host_task_limit: Some(256),
        volume_mounts: vec![mount],
        gpu_count: None,
    }
}

fn csi_dir(uid: &str, mount: &KubernetesVolumeMount) -> String {
    format!(
        "/var/lib/kubelet/pods/{uid}/volumes/kubernetes.io~csi/{}",
        mount.persistent_volume
    )
}

async fn bound(
    journal: &DurableReservations,
    fixture: &Fixture,
    key: ReservationKey,
) -> (String, String) {
    timeout(Duration::from_secs(35), async {
        loop {
            let state = journal.reconcile(key).await.unwrap();
            if let Some(receipt) = state.receipt {
                let cr = fixture.allocations.get(&receipt.allocation).await.unwrap();
                if let Some(status) = cr.status.filter(|s| s.phase == AllocationPhase::Released)
                    && let Some(bound) = status.native_binding
                {
                    assert_eq!(
                        fixture
                            .pods
                            .get(&receipt.allocation)
                            .await
                            .unwrap()
                            .uid()
                            .unwrap(),
                        bound.pod_uid
                    );
                    break (receipt.allocation, bound.pod_uid);
                }
            }
            sleep(Duration::from_millis(175)).await;
        }
    })
    .await
    .expect("original gVisor sandbox and CSI mount were not attested")
}

async fn collect(journal: &DurableReservations, key: ReservationKey) -> crate::AllocationReceipt {
    timeout(Duration::from_secs(35), async {
        loop {
            let row = journal.reconcile(key).await.unwrap();
            if row.phase == DurablePhase::ApiCollected {
                let obs = row.collection.unwrap();
                assert!(obs.pod_object_collected);
                let status = obs.status.unwrap();
                assert!(status.termination.is_some());
                assert!(status.volume_mounts_collected);
                break obs.receipt;
            }
            sleep(Duration::from_millis(175)).await;
        }
    })
    .await
    .expect("original allocations and CSI mounts did not reach collection")
}

async fn acknowledge(journal: &DurableReservations, key: ReservationKey) {
    timeout(Duration::from_secs(15), async {
        while journal.reconcile(key).await.unwrap().phase != DurablePhase::Acknowledged {
            sleep(Duration::from_millis(175)).await;
        }
    })
    .await
    .expect("original allocation receipt was not acknowledged");
}

async fn released(pool: &PgPool, id: Uuid) -> bool {
    sqlx::query_scalar(
        "SELECT released FROM goldenhoop_kube_volume_leases_v1 WHERE attachment_id=$1",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn assert_marker(client: &agent::Client<'_>) {
    let AgentResponse::File { data_base64 } = client
        .rpc(&AgentRequest::ReadFile {
            path: MARKER.into(),
            max_bytes: 1024,
        })
        .await
        .into_result()
        .unwrap()
    else {
        panic!("missing original CSI data")
    };
    assert_eq!(STANDARD.decode(data_base64).unwrap(), PAYLOAD);
}
