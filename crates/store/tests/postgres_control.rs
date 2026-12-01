#![cfg(feature = "postgres")]

use std::collections::BTreeSet;

use goldenhoop_protocol::*;
use goldenhoop_runtime::RuntimeHandle;
use goldenhoop_store::postgres::{PostgresControl, RootBoot, RootCollection};
use sqlx::PgPool;
use uuid::Uuid;

#[tokio::test]
#[ignore = "requires a new disposable PostgreSQL database owned by a non-superuser"]
async fn postgres_control_authority() {
    let url = std::env::var("GOLDENHOOP_TEST_CONTROL_POSTGRES_URL").expect("test database URL");
    let inspection = PgPool::connect(&url)
        .await
        .expect("test database connection");
    assert!(
        sqlx::query_scalar::<_, bool>(
            "SELECT NOT rolsuper FROM pg_catalog.pg_roles WHERE rolname=current_user"
        )
        .fetch_one(&inspection)
        .await
        .unwrap()
    );
    assert!(
        sqlx::query_scalar::<_, bool>(
            "SELECT pg_catalog.to_regnamespace('goldenhoop_control') IS NULL"
        )
        .fetch_one(&inspection)
        .await
        .unwrap(),
        "the test requires a fresh database"
    );
    let (first, second) = tokio::join!(PostgresControl::open(&url), PostgresControl::open(&url));
    let (first, second) = (first.unwrap(), second.unwrap());
    let installation = first.installation_id();
    assert!(!installation.is_nil());
    assert_eq!(second.installation_id(), installation);

    let mut profile = RuntimeProfile {
        id: "metadata-test".into(),
        placement: Placement::Local,
        isolation: Isolation::Gvisor,
        availability: Availability::Available,
        capabilities: BTreeSet::from([Capability::NetworkIsolation, Capability::IsolatedSessions]),
        code_languages: Default::default(),
        max_resources: ResourceLimits {
            cpu_millis: 16_000,
            memory_bytes: 32 * 1024 * 1024 * 1024,
            pids: 4096,
        },
        max_ttl_seconds: 86_400,
        reason: None,
    };
    let base = CreateSandbox::new(&profile.id, "workload@sha256:test");
    let mut large = base.clone();
    large.resources.cpu_millis = 14_500;
    large.child_budget = Some(ResourceLimits {
        cpu_millis: 500,
        memory_bytes: 256 * 1024 * 1024,
        pids: 32,
    });
    let (a, b) = tokio::join!(
        first.create_root(&profile, &large, "same-root"),
        second.create_root(&profile, &large, "same-root"),
    );
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(a.sandbox.id, b.sandbox.id);
    assert_eq!(a.operation.id, b.operation.id);
    assert_eq!(a.sandbox.state, SandboxState::Pending);
    assert_eq!(a.operation.state, OperationState::Pending);
    let (root, cpu, child_cpu): (Uuid, i64, i64) = sqlx::query_as(
        "SELECT root_id,envelope_cpu,child_cpu FROM goldenhoop_control.sandbox_scopes
         WHERE sandbox_id=$1",
    )
    .bind(a.sandbox.id)
    .fetch_one(&inspection)
    .await
    .unwrap();
    assert_eq!((root, cpu, child_cpu), (a.sandbox.id, 15_000, 500));
    assert_eq!(
        second
            .create_root(&profile, &base, "same-root")
            .await
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );

    let mut rejected = base.clone();
    rejected.ttl_seconds = 0;
    assert_eq!(
        first
            .create_root(&profile, &rejected, "last-left")
            .await
            .unwrap_err()
            .code,
        ErrorCode::InvalidRequest
    );
    let (left, right) = tokio::join!(
        first.create_root(&profile, &base, "last-left"),
        second.create_root(&profile, &base, "last-right"),
    );
    let denied = match (left, right) {
        (Ok(_), Err(error)) | (Err(error), Ok(_)) => error,
        result => panic!("exactly one request should fit remaining CPU quota: {result:?}"),
    };
    assert_eq!(denied.code, ErrorCode::QuotaExceeded);
    let counts: (i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM goldenhoop_control.sandboxes),
                (SELECT count(*) FROM goldenhoop_control.operations),
                (SELECT count(*) FROM goldenhoop_control.sandbox_scopes),
                (SELECT count(*) FROM goldenhoop_control.idempotency),
                (SELECT count(*) FROM goldenhoop_control.audit)",
    )
    .fetch_one(&inspection)
    .await
    .unwrap();
    assert_eq!(counts, (2, 2, 2, 2, 4));
    assert_eq!(
        sqlx::query("TRUNCATE goldenhoop_control.audit")
            .execute(&inspection)
            .await
            .unwrap_err()
            .as_database_error()
            .and_then(|error| error.code())
            .as_deref(),
        Some("23514")
    );

    drop(first);
    drop(second);
    sqlx::query("GRANT USAGE ON SCHEMA goldenhoop_control TO PUBLIC")
        .execute(&inspection)
        .await
        .unwrap();
    assert_eq!(
        PostgresControl::open(&url).await.err().unwrap().code,
        ErrorCode::BackendUnavailable
    );
    sqlx::query("REVOKE USAGE ON SCHEMA goldenhoop_control FROM PUBLIC")
        .execute(&inspection)
        .await
        .unwrap();
    // Leave exactly the v1 schema and the original allocations in place.
    // No v2 dispatch has been made yet.
    let mut previous = inspection.begin().await.unwrap();
    sqlx::raw_sql(
        "DROP TRIGGER sandbox_preserve_root_generation ON goldenhoop_control.sandboxes;
         DROP FUNCTION goldenhoop_control.preserve_root_generation();
         DROP INDEX goldenhoop_control.root_one_pending_terminate;
         ALTER TABLE goldenhoop_control.sandboxes DROP CONSTRAINT root_handle_requires_dispatch,
             DROP CONSTRAINT terminal_cleanup_state, DROP COLUMN start_dispatch_id;
         UPDATE goldenhoop_control.metadata SET schema_version=1;",
    )
    .execute(&mut *previous)
    .await
    .unwrap();
    previous.commit().await.unwrap();
    let (reopened, replacement) =
        tokio::join!(PostgresControl::open(&url), PostgresControl::open(&url));
    let (reopened, replacement) = (reopened.unwrap(), replacement.unwrap());
    assert_eq!(reopened.installation_id(), installation);
    assert_eq!(replacement.installation_id(), installation);
    assert_eq!(
        sqlx::query_scalar::<_, i16>("SELECT schema_version FROM goldenhoop_control.metadata")
            .fetch_one(&inspection)
            .await
            .unwrap(),
        2
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM goldenhoop_control.audit")
            .fetch_one(&inspection)
            .await
            .unwrap(),
        4
    );
    let original = reopened.created(a.sandbox.id).await.unwrap();
    assert_eq!(original.operation.id, a.operation.id);
    profile.availability = Availability::Unavailable;
    assert_eq!(
        reopened
            .create_root(&profile, &large, "same-root")
            .await
            .unwrap()
            .sandbox
            .id,
        a.sandbox.id
    );
    profile.availability = Availability::Available;
    let id = a.sandbox.id;
    let (claim_a, claim_b) = tokio::join!(
        reopened.claim_root_boot(id),
        replacement.claim_root_boot(id)
    );
    let boot = match (claim_a.unwrap(), claim_b.unwrap()) {
        (Some(boot), None) | (None, Some(boot)) => boot,
        result => panic!("exactly one store should obtain startup dispatch: {result:?}"),
    };
    drop(reopened);
    drop(replacement);
    let recovered = PostgresControl::open(&url).await.unwrap();
    let work = recovered.root_work(id).await.unwrap();
    assert_eq!(work.boot, Some(boot));
    assert_eq!(work.stored.sandbox.state, SandboxState::Starting);
    assert_eq!(
        recovered.created(id).await.unwrap().operation.state,
        OperationState::Running
    );
    assert!(recovered.claim_root_boot(id).await.unwrap().is_none());
    let handle = RuntimeHandle {
        sandbox_id: id,
        profile: profile.id.clone(),
        backend_ref: "native-receipt-fixture".into(),
    };
    let wrong_boot = RootBoot {
        dispatch_id: Uuid::new_v4(),
        ..boot
    };
    assert_eq!(
        recovered
            .observe_root_running(wrong_boot, &handle)
            .await
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    recovered.observe_root_running(boot, &handle).await.unwrap();
    let ready = recovered.created(id).await.unwrap();
    assert_eq!(ready.sandbox.state, SandboxState::Running);
    assert_eq!(ready.operation.state, OperationState::Succeeded);

    let peer = PostgresControl::open(&url).await.unwrap();
    let (a_stop, b_stop) = tokio::join!(
        recovered.request_root_stop(id, "terminate-a"),
        peer.request_root_stop(id, "terminate-b"),
    );
    let stop = a_stop.unwrap();
    assert_eq!(b_stop.unwrap().id, stop.id);
    assert_eq!(stop.state, OperationState::Pending);
    assert_eq!(
        recovered.created(id).await.unwrap().sandbox.desired_state,
        DesiredState::Terminated
    );
    assert_eq!(
        recovered
            .observe_root_running(boot, &handle)
            .await
            .unwrap_err()
            .code,
        ErrorCode::InvalidState
    );
    assert_eq!(
        peer.complete_root_stop(id, None).await.unwrap_err().code,
        ErrorCode::InvalidState
    );
    for wrong in [
        RootCollection {
            boot: wrong_boot,
            handle: handle.clone(),
        },
        RootCollection {
            boot,
            handle: RuntimeHandle {
                backend_ref: "different-generation".into(),
                ..handle.clone()
            },
        },
    ] {
        assert_eq!(
            peer.complete_root_stop(id, Some(&wrong))
                .await
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
    }
    assert_eq!(
        peer.create_root(&profile, &base, "after-receipt")
            .await
            .unwrap_err()
            .code,
        ErrorCode::QuotaExceeded
    );
    let collected = RootCollection { boot, handle };
    peer.complete_root_stop(id, Some(&collected)).await.unwrap();
    recovered
        .complete_root_stop(id, Some(&collected))
        .await
        .unwrap();
    let finished = peer.request_root_stop(id, "terminate-a").await.unwrap();
    assert_eq!(
        (finished.id, finished.state),
        (stop.id, OperationState::Succeeded)
    );
    assert_eq!(
        peer.created(id).await.unwrap().sandbox.cleanup,
        CleanupState::Complete
    );
    assert!(
        peer.live_roots()
            .await
            .unwrap()
            .iter()
            .all(|root| root.stored.sandbox.id != id)
    );

    // Quota and the failed create's idempotency key become usable again
    // only after the original collected observation commits.
    let unopened = peer
        .create_root(&profile, &base, "after-receipt")
        .await
        .unwrap();
    let unopened_id = unopened.sandbox.id;
    peer.request_root_stop(unopened_id, "never-dispatched")
        .await
        .unwrap();
    assert!(
        recovered
            .claim_root_boot(unopened_id)
            .await
            .unwrap()
            .is_none()
    );
    peer.complete_root_stop(unopened_id, None).await.unwrap();
    let closed = recovered.created(unopened_id).await.unwrap();
    assert_eq!(closed.sandbox.state, SandboxState::Terminated);
    assert_eq!(closed.operation.state, OperationState::Cancelled);

    // Leave an unresolved dispatch for the independent process restart test.
    let remaining = recovered.live_roots().await.unwrap();
    let [remaining] = remaining.as_slice() else {
        panic!("expected one remaining root");
    };
    let remaining = remaining.stored.sandbox.id;
    recovered.claim_root_boot(remaining).await.unwrap().unwrap();
    recovered
        .request_root_stop(remaining, "after-uncertain-dispatch")
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "run after postgres_control_authority and an actual PostgreSQL process restart"]
async fn postgres_control_recovery() {
    let url = std::env::var("GOLDENHOOP_TEST_CONTROL_POSTGRES_URL").expect("test database URL");
    let reopened = PostgresControl::open(&url).await.unwrap();
    let active = reopened.live_roots().await.unwrap();
    let [root] = active.as_slice() else {
        panic!("expected one unresolved startup dispatch after restart");
    };
    let id = root.stored.sandbox.id;
    assert_eq!(root.boot.unwrap().sandbox_id, id);
    assert_eq!(root.stored.sandbox.state, SandboxState::Starting);
    assert_eq!(root.stored.sandbox.desired_state, DesiredState::Terminated);
    assert_eq!(root.stored.sandbox.cleanup, CleanupState::Pending);
    assert!(root.stored.handle.is_none());
    assert!(reopened.claim_root_boot(id).await.unwrap().is_none());
    assert_eq!(
        reopened
            .complete_root_stop(id, None)
            .await
            .unwrap_err()
            .code,
        ErrorCode::InvalidState,
    );
    assert_eq!(
        reopened
            .request_root_stop(id, "after-uncertain-dispatch")
            .await
            .unwrap()
            .state,
        OperationState::Pending,
    );
}
