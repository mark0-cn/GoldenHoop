#![cfg(feature = "postgres")]

use std::collections::BTreeSet;

use goldenhoop_protocol::*;
use goldenhoop_store::postgres::PostgresControl;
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
    let reopened = PostgresControl::open(&url).await.unwrap();
    assert_eq!(reopened.installation_id(), installation);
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
}
