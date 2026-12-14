use std::str::FromStr;

use chrono::TimeDelta;
use kube::{
    Api, Config, ResourceExt,
    api::{DeleteParams, Preconditions},
};
use serde_json::json;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio::time::sleep;

use super::*;
use crate::{AllocationPhase, PodAllocation, Scope, control::RECEIPT_HOLD};

pub(crate) async fn verify(
    writer: Config,
    scope: &Scope,
    allocations: &Api<PodAllocation>,
    image: &str,
    url: &str,
) {
    let options = PgConnectOptions::from_str(url)
        .unwrap_or_else(|_| panic!("invalid fixture database options"));
    assert_eq!(options.get_host(), "127.0.0.1");
    assert_eq!(options.get_database(), Some("goldenhoop_fixture"));
    let left_pool = pool(&options).await;
    sqlx::raw_sql(ALLOCATION_JOURNAL_SCHEMA)
        .execute(&left_pool)
        .await
        .unwrap();
    let right_pool = pool(&options).await;
    let left = controller(&left_pool, &writer, scope).await;
    let right = controller(&right_pool, &writer, scope).await;
    assert_eq!(
        sqlx::query_scalar::<_, String>("SHOW synchronous_commit")
            .fetch_one(&left_pool)
            .await
            .unwrap(),
        "off",
        "fixture sessions intentionally differ from the journal's synchronous transactions",
    );
    let request = ReservationRequest {
        sandbox_id: Uuid::new_v4(),
        generation: 1,
        expires_at: Utc::now() + TimeDelta::minutes(3),
        image: image.into(),
        cpu_millis: 250,
        memory_mib: 128,
        confirm_native_exit: false,
        supervised_agent: false,
        host_task_limit: None,
        volume_mounts: Vec::new(),
        gpu_count: None,
    };
    let fenced = verify_preparation_fence(&left, &right, &request).await;
    let fenced_name = format!("ghp-{}", fenced.sandbox_id.simple());
    assert!(allocations.get_opt(&fenced_name).await.unwrap().is_none());
    let (first, second) = tokio::join!(
        left.prepare(request.clone()),
        right.prepare(request.clone())
    );
    let prepared = first.unwrap();
    assert_eq!(prepared.phase, DurablePhase::Prepared);
    assert_eq!(prepared.intent.spec, second.unwrap().intent.spec);
    let key = prepared.key;
    let name = prepared.intent.name();
    assert!(allocations.get_opt(&name).await.unwrap().is_none());
    let altered = ReservationRequest {
        cpu_millis: 500,
        ..request.clone()
    };
    assert!(matches!(
        right.prepare(altered).await,
        Err(JournalError::Conflict)
    ));
    let next = ReservationRequest {
        generation: 2,
        ..request.clone()
    };
    assert!(matches!(
        right.prepare(next.clone()).await,
        Err(JournalError::ActiveGeneration)
    ));

    let (a, b) = tokio::join!(left.claim_dispatch(key), right.claim_dispatch(key));
    assert_ne!(
        a.unwrap(),
        b.unwrap(),
        "exactly one committed write may authorize create"
    );
    assert_eq!(
        right.read(key).await.unwrap().phase,
        DurablePhase::Dispatching
    );
    // Execute the winner's authorized POST, then drop its actual result before
    // storing a receipt. Keep only the committed PostgreSQL record.
    let control = ControlReservations::new(writer.clone(), scope.clone()).unwrap();
    drop(control.submit_once(&prepared.intent).await.unwrap());
    let actual = allocations.get(&name).await.unwrap().uid().unwrap();
    drop((left, right));
    left_pool.close().await;
    right_pool.close().await;
    let recovered_pool = pool(&options).await;
    let recovered = controller(&recovered_pool, &writer, scope).await;
    let bound = recovered.reconcile(key).await.unwrap();
    assert_eq!(bound.phase, DurablePhase::Bound);
    assert_eq!(bound.receipt.as_ref().unwrap().allocation_uid, actual);
    assert_eq!(bound.intent.spec, prepared.intent.spec);
    let initial_pod = timeout(Duration::from_secs(20), async {
        loop {
            if let Some(status) = recovered.observe(key).await.unwrap().status
                && status.phase == AllocationPhase::Released
            {
                break status.pod_uid.unwrap();
            }
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        recovered.reconcile(key).await.unwrap().receipt,
        bound.receipt
    );

    let stale = DeleteParams {
        dry_run: true,
        preconditions: Some(Preconditions {
            uid: Some(actual.clone()),
            resource_version: Some("1".into()),
        }),
        ..Default::default()
    };
    assert!(matches!(
        crate::control::write_original(allocations.delete(&name, &stale)).await,
        Err(ControlError::ConcurrentChange)
    ));

    let decision = recovered.request_collection(key).await.unwrap();
    assert_eq!(decision.phase, DurablePhase::Collecting);
    assert!(
        allocations
            .get(&name)
            .await
            .unwrap()
            .metadata
            .deletion_timestamp
            .is_none()
    );
    let collected = advance_to(&recovered, key, DurablePhase::ApiCollected).await;
    assert_eq!(
        collected
            .collection
            .as_ref()
            .unwrap()
            .status
            .as_ref()
            .unwrap()
            .pod_uid
            .as_deref(),
        Some(initial_pod.as_str())
    );
    assert_eq!(
        allocations.get(&name).await.unwrap().finalizers(),
        [RECEIPT_HOLD]
    );
    drop(recovered);
    recovered_pool.close().await;

    let resumed_pool = pool(&options).await;
    let resumed = controller(&resumed_pool, &writer, scope).await;
    let before_ack = resumed.read(key).await.unwrap();
    assert_eq!(before_ack.phase, DurablePhase::ApiCollected);
    assert_eq!(before_ack.receipt, collected.receipt);
    assert_eq!(
        serde_json::to_value(&before_ack.collection).unwrap(),
        serde_json::to_value(&collected.collection).unwrap(),
    );
    let acknowledged = advance_to(&resumed, key, DurablePhase::Acknowledged).await;
    assert!(allocations.get_opt(&name).await.unwrap().is_none());
    assert!(acknowledged.collection.is_some());
    assert_eq!(
        resumed.prepare(request.clone()).await.unwrap().phase,
        DurablePhase::Acknowledged
    );
    assert!(matches!(
        resumed.prepare(next).await,
        Err(JournalError::ActiveGeneration)
    ));

    // A grant committed before the writer dies may have been sent. A fresh
    // controller must leave absent, uncertain work fenced after a stop.
    let uncertain = resumed
        .prepare(ReservationRequest {
            sandbox_id: Uuid::new_v4(),
            ..request.clone()
        })
        .await
        .unwrap();
    assert!(resumed.claim_dispatch(uncertain.key).await.unwrap());
    assert!(
        resumed
            .request_collection(uncertain.key)
            .await
            .unwrap()
            .stop_requested
    );
    drop(resumed);
    resumed_pool.close().await;
    let final_pool = pool(&options).await;
    let final_control = controller(&final_pool, &writer, scope).await;
    let unconfirmed = final_control.reconcile(uncertain.key).await.unwrap();
    assert_eq!(unconfirmed.phase, DurablePhase::Dispatching);
    assert!(unconfirmed.stop_requested && unconfirmed.receipt.is_none());
    assert!(
        allocations
            .get_opt(&uncertain.intent.name())
            .await
            .unwrap()
            .is_none()
    );
    assert!(!final_control.claim_dispatch(uncertain.key).await.unwrap());

    let never = final_control
        .prepare(ReservationRequest {
            sandbox_id: Uuid::new_v4(),
            ..request.clone()
        })
        .await
        .unwrap();
    assert_eq!(
        final_control
            .request_collection(never.key)
            .await
            .unwrap()
            .phase,
        DurablePhase::Withdrawn
    );
    assert_eq!(
        final_control.reconcile(never.key).await.unwrap().phase,
        DurablePhase::Withdrawn
    );
    assert!(
        allocations
            .get_opt(&never.intent.name())
            .await
            .unwrap()
            .is_none()
    );

    let ordinary = final_control
        .prepare(ReservationRequest {
            sandbox_id: Uuid::new_v4(),
            ..request
        })
        .await
        .unwrap();
    let typical = final_control.reconcile(ordinary.key).await.unwrap();
    assert_eq!(typical.phase, DurablePhase::Bound);
    assert_eq!(
        typical.receipt.as_ref().unwrap().allocation_uid,
        allocations
            .get(&ordinary.intent.name())
            .await
            .unwrap()
            .uid()
            .unwrap()
    );
    final_control
        .request_collection(ordinary.key)
        .await
        .unwrap();
    advance_to(&final_control, ordinary.key, DurablePhase::Acknowledged).await;
    assert!(
        allocations
            .get_opt(&ordinary.intent.name())
            .await
            .unwrap()
            .is_none()
    );
    final_pool.close().await;

    println!(
        "goldenhoop-postgres-reservation={}",
        json!({
            "allocation":name, "allocation_uid":actual, "original_pod_uid":initial_pod,
            "submission_id":acknowledged.receipt.unwrap().submission_id,
            "one_create_grant_across_two_pools":true, "changed_intent_and_competing_generation_refused":true,
            "recovered_after_discarded_kubernetes_reply_with_fresh_pool":true,
            "collection_persisted_before_kubernetes_acknowledgement":true,
        "acknowledged_original_remains_name_fenced":true,
        "kubernetes_stale_version_conflict_is_distinct":true,
            "unknown_dispatch_stays_fenced_after_reopen_and_stop":true,
            "withdrawn_before_dispatch_created_no_kubernetes_object":true,
            "uninterrupted_create_collection_and_acknowledgement":true,
            "test_managed_kubernetes_receipts_remaining":0,
            "postgres_fixture_uses_session_async_commit_and_journal_forces_sync":true
        })
    );
}

async fn verify_preparation_fence(
    left: &DurableReservations,
    right: &DurableReservations,
    sample: &ReservationRequest,
) -> ReservationKey {
    let request = ReservationRequest {
        sandbox_id: Uuid::new_v4(),
        ..sample.clone()
    };
    let key = ReservationKey {
        sandbox_id: request.sandbox_id,
        generation: request.generation,
    };
    assert!(right.fence_collection(key).await.unwrap().is_none());
    assert!(matches!(
        left.prepare(request).await,
        Err(JournalError::Closed)
    ));
    assert!(left.get(key).await.unwrap().is_none());
    assert!(!left.claim_dispatch(key).await.unwrap());

    let racing = ReservationRequest {
        sandbox_id: Uuid::new_v4(),
        ..sample.clone()
    };
    let key = ReservationKey {
        sandbox_id: racing.sandbox_id,
        ..key
    };
    let (prepare, close) = tokio::join!(left.prepare(racing.clone()), right.fence_collection(key));
    match (prepare, close.unwrap()) {
        (Ok(_), Some(row)) => assert_eq!(row.phase, DurablePhase::Withdrawn),
        (Err(JournalError::Closed), None) => {}
        other => panic!("inconsistent prepare and close outcome: {other:?}"),
    }
    assert!(!left.claim_dispatch(key).await.unwrap());
    println!(
        "goldenhoop-kube-preparation-fence={}",
        json!({
            "closed_before_prepare":true, "concurrent_prepare_and_close_fenced":true,
            "no_kubernetes_create_authorized":true,
        })
    );
    key
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL fixture at GH_KIND_POSTGRES_FIXTURE_URL"]
async fn real_postgres_fences_unopened_generation() {
    let url = std::env::var("GH_KIND_POSTGRES_FIXTURE_URL").unwrap();
    let options = PgConnectOptions::from_str(&url).unwrap();
    assert_eq!(options.get_host(), "127.0.0.1");
    assert_eq!(options.get_database(), Some("goldenhoop_fixture"));
    let left_pool = pool(&options).await;
    sqlx::raw_sql(ALLOCATION_JOURNAL_SCHEMA)
        .execute(&left_pool)
        .await
        .unwrap();
    let right_pool = pool(&options).await;
    let class = "gh-fence-fixture";
    let kata_class = "gh-kata-fence-fixture";
    let image = format!("example.invalid/workload@sha256:{}", "42".repeat(32));
    let scope = Scope {
        namespace: "gh-disposable-fence".into(),
        namespace_uid: Uuid::new_v4().to_string(),
        installation_id: Uuid::new_v4(),
        runtime_classes: [
            (class.into(), Uuid::new_v4().to_string()),
            (kata_class.into(), Uuid::new_v4().to_string()),
        ]
        .into(),
        gvisor_nvidia: None,
        gvisor_loopback: Some(crate::GvisorLoopback {
            runtime_class: class.into(),
            guard_image: image.clone(),
        }),
        kata_detached: Some(crate::KataDetached {
            runtime_class: kata_class.into(),
            guard_image: format!("example.invalid/guard@sha256:{}", "73".repeat(32)),
            agent: Some(crate::KataAgent {
                image: image.clone(),
                guest_task_limit: 96,
            }),
        }),
        environments: Default::default(),
        agent_image: Some(image.clone()),
        managed_volumes: None,
    };
    let writer = Config::new("https://127.0.0.1:1".parse().unwrap());
    let left = controller(&left_pool, &writer, &scope).await;
    let right = controller(&right_pool, &writer, &scope).await;
    let request = ReservationRequest {
        sandbox_id: Uuid::new_v4(),
        generation: 1,
        expires_at: Utc::now() + TimeDelta::minutes(3),
        image,
        cpu_millis: 250,
        memory_mib: 384,
        confirm_native_exit: false,
        supervised_agent: false,
        host_task_limit: None,
        volume_mounts: Vec::new(),
        gpu_count: None,
    };
    let key = verify_preparation_fence(&left, &right, &request).await;
    let kata = ReservationRequest {
        sandbox_id: Uuid::new_v4(),
        confirm_native_exit: true,
        supervised_agent: true,
        ..request.clone()
    };
    let (first, second) = tokio::join!(
        left.prepare_kata(kata.clone()),
        right.prepare_kata(kata.clone())
    );
    let original = first.unwrap();
    assert_eq!(original.intent.spec, second.unwrap().intent.spec);
    assert_eq!(original.intent.spec.runtime_class, kata_class);
    assert_eq!(original.intent.spec.guest_task_limit, Some(96));
    assert_eq!(original.intent.spec.host_task_limit, None);
    assert!(matches!(
        left.prepare(kata.clone()).await,
        Err(JournalError::Conflict)
    ));
    assert!(matches!(
        right
            .fence_collection_for(original.key, Some(Isolation::Gvisor))
            .await,
        Err(JournalError::Conflict)
    ));
    let unchanged = left.read(original.key).await.unwrap();
    assert_eq!(unchanged.phase, DurablePhase::Prepared);
    assert!(!unchanged.stop_requested);
    assert!(matches!(
        left.prepare_kata(ReservationRequest {
            sandbox_id: Uuid::new_v4(),
            host_task_limit: Some(96),
            ..kata.clone()
        })
        .await,
        Err(JournalError::Control(ControlError::Intent))
    ));
    let stopped = right.request_collection(original.key).await.unwrap();
    assert_eq!(stopped.phase, DurablePhase::Withdrawn);
    assert!(!left.claim_dispatch(original.key).await.unwrap());
    drop((left, right));
    left_pool.close().await;
    right_pool.close().await;
    let reopened = pool(&options).await;
    let controller = controller(&reopened, &writer, &scope).await;
    let replay = controller
        .prepare(ReservationRequest {
            sandbox_id: key.sandbox_id,
            ..request
        })
        .await;
    assert!(matches!(
        replay,
        Err(JournalError::Closed)
            | Ok(DurableReservation {
                phase: DurablePhase::Withdrawn,
                ..
            })
    ));
    assert!(!controller.claim_dispatch(key).await.unwrap());
    let kata_replay = controller.prepare_kata(kata.clone()).await.unwrap();
    assert_eq!(kata_replay.phase, DurablePhase::Withdrawn);
    assert_eq!(kata_replay.intent.spec, original.intent.spec);
    assert!(matches!(
        controller.prepare(kata).await,
        Err(JournalError::Conflict)
    ));
    assert!(!controller.claim_dispatch(kata_replay.key).await.unwrap());
    println!(
        "goldenhoop-kube-preparation-reconnect={{\"late_prepare_denied_after_reconnect\":true,\"original_kata_intent_and_runtime_fence_retained\":true}}"
    );
}

async fn pool(options: &PgConnectOptions) -> PgPool {
    PgPoolOptions::new()
        .max_connections(3)
        .acquire_timeout(Duration::from_secs(4))
        .after_connect(|connection, _| {
            Box::pin(async move {
                sqlx::query("SET synchronous_commit = 'off'")
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect_with(options.clone())
        .await
        .unwrap_or_else(|_| panic!("could not connect to the disposable PostgreSQL fixture"))
}

async fn controller(pool: &PgPool, writer: &Config, scope: &Scope) -> DurableReservations {
    DurableReservations::new(
        pool.clone(),
        ControlReservations::new(writer.clone(), scope.clone()).unwrap(),
    )
    .await
    .unwrap()
}

async fn advance_to(
    journal: &DurableReservations,
    key: ReservationKey,
    phase: DurablePhase,
) -> DurableReservation {
    timeout(Duration::from_secs(22), async {
        loop {
            let observation = journal.reconcile(key).await.unwrap();
            if observation.phase == phase {
                break observation;
            }
            sleep(Duration::from_millis(120)).await;
        }
    })
    .await
    .expect("the PostgreSQL-backed lifecycle did not reach the expected phase")
}
