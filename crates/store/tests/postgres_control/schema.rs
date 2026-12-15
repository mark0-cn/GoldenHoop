use chrono::{Duration, Utc};
use goldenhoop_protocol::*;
use goldenhoop_runtime::RuntimeHandle;
use goldenhoop_store::postgres::{PostgresControl, RootBoot, RootCollection};
use sqlx::{Acquire, PgPool, Postgres, Transaction};
use uuid::Uuid;

async fn rejects(tx: &mut Transaction<'_, Postgres>, sql: &'static str, reason: &str) {
    let mut candidate = tx.begin().await.unwrap();
    let error = sqlx::raw_sql(sql)
        .execute(&mut *candidate)
        .await
        .unwrap_err();
    let error = error.as_database_error().unwrap();
    assert_eq!(error.code().as_deref(), Some("23514"));
    assert_eq!(error.message(), reason);
    candidate.rollback().await.unwrap();
}

pub(super) async fn check_shared_guards(pool: &PgPool, sandbox: Uuid) {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL search_path TO pg_catalog, goldenhoop_control, pg_temp")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("SELECT pg_catalog.set_config('goldenhoop.fixture_root',$1,true)")
        .bind(sandbox.to_string())
        .execute(&mut *tx)
        .await
        .unwrap();
    let structure: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM pg_catalog.pg_tables WHERE schemaname='goldenhoop_control'),
           (SELECT count(*) FROM pg_catalog.pg_trigger t JOIN pg_catalog.pg_class c ON t.tgrelid=c.oid
            JOIN pg_catalog.pg_namespace n ON c.relnamespace=n.oid
            WHERE NOT t.tgisinternal AND n.nspname='goldenhoop_control')",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(structure, (58, 64)); // Includes workspaces, preset history and sealed service connections.
    let nested = r#"{"argv":["echo","你好"],"timeout_seconds":12}"#;
    let extract: (String, String, bool) = sqlx::query_as(
        "SELECT json_extract($1,'$.definition.startup'),json_type($1,'$.definition.startup'),json_valid($1)",
    )
    .bind(format!(r#"{{"definition":{{"startup":{nested}}}}}"#))
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(extract, (nested.into(), "object".into(), true));

    sqlx::raw_sql(
        "INSERT INTO operations (id,resource_id,kind,state,payload)
             VALUES ('fixture-artifact-op','fixture-artifact','artifact','pending','{}');
         INSERT INTO sandbox_pools (id,profile,spec,created_at)
             VALUES ('fixture-pool','fixture-profile','{}','fixture-time');
         INSERT INTO sandbox_pool_slots (sandbox_id,pool_id,expires_at_ms)
             VALUES (current_setting('goldenhoop.fixture_root'),'fixture-pool',300);
         UPDATE sandbox_pool_slots SET claimed_at='initial-claim' WHERE pool_id='fixture-pool';
         INSERT INTO managed_volumes
             (id,installation_id,generation,creation_id,profile,capacity_bytes,
              request_sha256,request,phase,dispatched,reference,created_at)
             VALUES ('fixture-volume','fixture-installation','fixture-generation','fixture-create',
                 'fixture-profile',4194304,'fixture-hash','{}','ready',1,'{}','fixture-time');
         INSERT INTO managed_volume_attachments
             (id,volume_id,target_id,mount_name,read_only,request_sha256,request,created_at)
             VALUES ('fixture-writer','fixture-volume',current_setting('goldenhoop.fixture_root'),
                 'writer',0,'fixture-hash','{}','fixture-time');",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    rejects(
        &mut tx,
        "UPDATE sandbox_pool_slots SET claimed_at='second-claim' WHERE pool_id='fixture-pool'",
        "pool slot already has its only claim",
    )
    .await;
    rejects(
        &mut tx,
        "INSERT INTO managed_volume_attachments
         (id,volume_id,target_id,mount_name,read_only,request_sha256,request,created_at)
         VALUES ('fixture-reader','fixture-volume',current_setting('goldenhoop.fixture_root'),
                 'reader',1,'fixture-hash','{}','fixture-time')",
        "volume writer requires exclusive original attachment",
    )
    .await;
    sqlx::raw_sql(
        "INSERT INTO credential_bindings (id,sandbox_id,revision,fingerprint,payload,sealed)
             VALUES ('fixture-credential',current_setting('goldenhoop.fixture_root'),2,
                'fixture-fingerprint','{\"state\":\"active\"}','fixture-sealed');
         INSERT INTO credential_cas(sandbox_id,public_pem,public_sha256,sealed)
             VALUES (current_setting('goldenhoop.fixture_root'),'fixture-ca','fixture-hash','fixture-sealed');
         UPDATE sandboxes SET state='terminated',cleanup='complete'
             WHERE id=current_setting('goldenhoop.fixture_root');",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    let retired: (bool, bool, String, String, bool) = sqlx::query_as(
        "SELECT sealed IS NULL,fingerprint='',json_extract(payload,'$.state'),
             json_extract(payload,'$.applied_revision'),
             NOT EXISTS(SELECT 1 FROM credential_cas WHERE sandbox_id=credential_bindings.sandbox_id)
         FROM credential_bindings WHERE id='fixture-credential'",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(retired, (true, true, "revoked".into(), "2".into(), true));
    let events: Vec<String> = sqlx::query_scalar(
        "SELECT json_extract(event,'$.action') FROM audit WHERE
             json_extract(event,'$.sandbox_id')=current_setting('goldenhoop.fixture_root')
             ORDER BY sequence DESC LIMIT 2",
    )
    .fetch_all(&mut *tx)
    .await
    .unwrap();
    assert_eq!(events, ["sandbox", "credential"]);
    tx.rollback().await.unwrap();
}

#[tokio::test]
#[ignore = "requires a second fresh disposable PostgreSQL database to seed the v2 layout"]
async fn postgres_control_upgrade_from_v2() {
    let url =
        std::env::var("GOLDENHOOP_TEST_CONTROL_POSTGRES_LEGACY_URL").expect("legacy database URL");
    let pool = PgPool::connect(&url).await.unwrap();
    let (non_superuser, uninitialized): (bool, bool) = sqlx::query_as(
        "SELECT NOT rolsuper,pg_catalog.to_regnamespace('goldenhoop_control') IS NULL
         FROM pg_catalog.pg_roles WHERE rolname=current_user",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        non_superuser && uninitialized,
        "the test requires a fresh database"
    );

    let installation = Uuid::new_v4();
    let id = Uuid::new_v4();
    let dispatch = Uuid::new_v4();
    let op_id = Uuid::new_v4();
    let now = Utc::now();
    let request = CreateSandbox::new("fixture", "legacy-pin");
    let sandbox = Sandbox {
        gpu_count: None,
        id,
        profile: request.profile.clone(),
        image: request.image.clone(),
        state: SandboxState::Running,
        desired_state: DesiredState::Running,
        cleanup: CleanupState::Pending,
        created_at: now,
        expires_at: now + Duration::minutes(30),
        observed_at: Some(now),
        resources: request.resources.clone(),
        metadata: request.metadata.clone(),
        reason: None,
    };
    let operation = Operation {
        id: op_id,
        resource_id: id,
        state: OperationState::Succeeded,
        created_at: now,
        finished_at: Some(now),
        error: None,
    };
    let handle = RuntimeHandle {
        sandbox_id: id,
        profile: request.profile.clone(),
        backend_ref: "legacy-exact-runtime".into(),
    };
    let mut tx = pool.begin().await.unwrap();
    for sql in [
        include_str!("../../src/postgres/schema.sql"),
        include_str!("../../src/postgres/schema-v2.sql"),
    ] {
        sqlx::raw_sql(sql).execute(&mut *tx).await.unwrap();
    }
    sqlx::query("INSERT INTO goldenhoop_control.metadata VALUES(true,2,$1)")
        .bind(installation)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO goldenhoop_control.sandboxes
         (id,desired,state,cleanup,payload,request,handle,ever_running,
          cpu_millis,memory_bytes,pids,create_operation,start_dispatch_id)
         VALUES ($1,'running','running','pending',$2,$3,$4,true,1000,1073741824,256,$5,$6)",
    )
    .bind(id)
    .bind(serde_json::to_string(&sandbox).unwrap())
    .bind(serde_json::to_string(&request).unwrap())
    .bind(serde_json::to_string(&handle).unwrap())
    .bind(op_id)
    .bind(dispatch)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query("INSERT INTO goldenhoop_control.operations VALUES($1,$2,'create','succeeded',$3)")
        .bind(op_id)
        .bind(id)
        .bind(serde_json::to_string(&operation).unwrap())
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO goldenhoop_control.sandbox_scopes
         (sandbox_id,root_id,depth,envelope_cpu,envelope_memory,envelope_pids,child_cpu,child_memory,child_pids)
         VALUES($1,$1,0,1000,1073741824,256,0,0,0)",
    )
    .bind(id)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO goldenhoop_control.idempotency VALUES('sandboxes:create','legacy-key',$1,$2)",
    )
    .bind(goldenhoop_core::request_fingerprint(&request).unwrap())
    .bind(id)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO goldenhoop_control.audit(timestamp,event,observation)
         VALUES ('2026-01-01 00:00:00.123456+00','{\"event\":\"legacy\"}','{\"state\":\"running\"}')",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let (a, b) = tokio::join!(PostgresControl::open(&url), PostgresControl::open(&url));
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(
        (a.installation_id(), b.installation_id()),
        (installation, installation)
    );
    let root = a.root_work(id).await.unwrap();
    let boot = RootBoot {
        sandbox_id: id,
        dispatch_id: dispatch,
    };
    assert_eq!(root.boot, Some(boot));
    assert_eq!(root.stored.handle.as_ref(), Some(&handle));
    assert_eq!(root.stored.create_operation, op_id);
    assert!(root.stored.ever_running);
    assert!(b.claim_root_boot(id).await.unwrap().is_none());
    let audit: (i64, String, String, String) =
        sqlx::query_as("SELECT sequence,timestamp,event,observation FROM goldenhoop_control.audit")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        audit,
        (
            1,
            "2026-01-01T00:00:00.123456Z".into(),
            r#"{"event":"legacy"}"#.into(),
            r#"{"state":"running"}"#.into()
        )
    );
    assert_eq!(a.created(id).await.unwrap().operation.id, op_id);
    let unavailable = RuntimeProfile {
        id: request.profile.clone(),
        placement: Placement::Local,
        isolation: Isolation::Gvisor,
        availability: Availability::Unavailable,
        capabilities: Default::default(),
        code_languages: Default::default(),
        max_resources: ResourceLimits::default(),
        max_ttl_seconds: 1800,
        reason: None,
    };
    assert_eq!(
        b.create_root(&unavailable, &request, "legacy-key")
            .await
            .unwrap()
            .operation
            .id,
        op_id,
    );
    a.request_root_stop(id, "legacy-stop").await.unwrap();
    b.complete_root_stop(id, Some(&RootCollection { boot, handle }))
        .await
        .unwrap();
    assert_eq!(
        a.created(id).await.unwrap().sandbox.cleanup,
        CleanupState::Complete
    );
}
