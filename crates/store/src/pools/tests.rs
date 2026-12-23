use super::*;

fn runtime(placement: Placement) -> RuntimeProfile {
    RuntimeProfile {
        id: match placement {
            Placement::Local => "local-gvisor",
            Placement::Kubernetes => "kubernetes-gvisor",
        }
        .into(),
        placement,
        isolation: Isolation::Gvisor,
        availability: Availability::Available,
        capabilities: [
            Capability::Commands,
            Capability::Files,
            Capability::NetworkIsolation,
            Capability::WarmPool,
        ]
        .into(),
        code_languages: Default::default(),
        max_resources: ResourceLimits::default(),
        max_ttl_seconds: 3600,
        reason: None,
    }
}

fn template(profile: &RuntimeProfile) -> CreateSandboxPool {
    let mut template = CreateSandbox::new(profile.id.clone(), format!("sha256:{}", "a".repeat(64)));
    template.ttl_seconds = 900;
    CreateSandboxPool {
        template,
        idle_replicas: 3,
        min_remaining_seconds: 120,
    }
}

#[test]
fn local_standbys_require_an_immutable_image_and_no_private_mounts_or_budgets() {
    let profile = runtime(Placement::Local);
    let mut spec = template(&profile);
    let image = spec.template.image.clone();
    validate_pool(&profile, &spec).unwrap();
    for invalid in [
        "python:latest",
        "sha256:abc",
        &format!("sha256:{}", "A".repeat(64)),
    ] {
        spec.template.image = invalid.into();
        assert!(validate_pool(&profile, &spec).is_err());
    }
    spec.template.image = image;
    spec.template.child_budget = Some(ResourceLimits::default());
    assert!(validate_pool(&profile, &spec).is_err());
    spec.template.child_budget = None;
    spec.template
        .metadata
        .insert("desktop.policy".into(), "v1".into());
    spec.template
        .metadata
        .insert("desktop.idle_seconds".into(), "5000".into());
    assert!(validate_pool(&profile, &spec).is_err());
}

async fn refill(store: &Store, pool: Uuid, worker: Uuid, slots: Option<u32>) {
    sqlx::query("UPDATE sandbox_pools SET next_refill_ms=0 WHERE id=$1")
        .bind(pool.to_string())
        .execute(&store.pool)
        .await
        .unwrap();
    store
        .refill_sandbox_pool_with_capacity(pool, worker, Ok(()), slots)
        .await
        .unwrap();
}

fn desktop_pool() -> (RuntimeProfile, CreateSandboxPool) {
    let mut profile = runtime(Placement::Local);
    profile.id = "local-firecracker".into();
    profile.isolation = Isolation::Firecracker;
    profile.capabilities.insert(Capability::MemorySnapshot);
    let mut spec = template(&profile);
    spec.template.ttl_seconds = DESKTOP_TTL_SECONDS;
    spec.template.resources.memory_bytes = 512 * 1024 * 1024;
    spec.template
        .required_capabilities
        .insert(Capability::MemorySnapshot);
    (profile, spec)
}

#[tokio::test]
async fn only_claimed_desktops_can_enroll_and_replay_after_pool_retirement() {
    let store = Store::memory().await.unwrap();
    let (profile, mut spec) = desktop_pool();
    spec.idle_replicas = 1;
    let worker = worker_for_pool(&store, &profile).await;
    let pool = store
        .create_sandbox_pool(&profile, &spec, "desktop")
        .await
        .unwrap()
        .id;
    let id = ready_standby(&store, pool, worker).await;
    let handle = store.sandbox(id).await.unwrap().handle.unwrap();
    assert_eq!(
        store
            .register_verified_desktop_binding(id, &handle)
            .await
            .unwrap_err()
            .code,
        ErrorCode::InvalidState
    );
    let claimed = store.claim_sandbox_pool(pool, "claim").await.unwrap();
    assert_eq!(claimed.allocation.sandbox.id, id);
    store.retire_sandbox_pool(pool).await.unwrap();
    let binding = store
        .register_verified_desktop_binding(id, &handle)
        .await
        .unwrap();
    assert_eq!(binding.sandbox_id, id);
    assert_eq!(
        store
            .claim_sandbox_pool(pool, "claim")
            .await
            .unwrap()
            .allocation
            .sandbox
            .id,
        id
    );
    assert_eq!(
        store
            .register_verified_desktop_binding(id, &handle)
            .await
            .unwrap(),
        binding
    );
    let plan = store
        .desktop_hibernate_plan(id, binding.generation, &KeyResources::All)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(plan.source_id, id);
}

#[test]
fn desktop_standbys_require_a_clean_default_shape_and_time_to_start_the_display() {
    let (profile, mut spec) = desktop_pool();
    spec.template.required_capabilities.clear();
    assert!(validate_pool(&profile, &spec).is_err());
    spec.template
        .required_capabilities
        .insert(Capability::MemorySnapshot);
    validate_pool(&profile, &spec).unwrap();
    spec.min_remaining_seconds = 119;
    assert!(validate_pool(&profile, &spec).is_err());
    spec.min_remaining_seconds = 600;
    spec.template.resources.cpu_millis = 250;
    assert!(validate_pool(&profile, &spec).is_err());
    spec.template.resources.cpu_millis = 1000;
    spec.template
        .metadata
        .insert("workspace".into(), "prior-customer".into());
    assert!(validate_pool(&profile, &spec).is_err());
    spec.template.metadata.clear();
    spec.template
        .metadata
        .insert("goldenhoop.pool.min_idle".into(), "1".into());
    validate_pool(&profile, &spec).unwrap();
}

async fn worker_for_pool(store: &Store, profile: &RuntimeProfile) -> Uuid {
    let id = Uuid::new_v4();
    store
        .register_worker(&WorkerRegistration {
            id,
            endpoint: "http://127.0.0.1:17".into(),
            token: "private-worker".into(),
            heartbeat: Utc::now(),
            profiles: vec![profile.clone()],
        })
        .await
        .unwrap();
    id
}

async fn ready_standby(store: &Store, pool: Uuid, worker: Uuid) -> Uuid {
    refill(store, pool, worker, None).await;
    let mut standby = store.work().await.unwrap().pop().unwrap();
    let id = standby.sandbox.id;
    standby.handle = Some(goldenhoop_runtime::RuntimeHandle {
        sandbox_id: id,
        profile: standby.sandbox.profile.clone(),
        backend_ref: "original-runtime".into(),
    });
    standby.sandbox.state = SandboxState::Starting;
    store.observe(standby.clone()).await.unwrap();
    store
        .finish_operations(id, "create", OperationState::Running, None)
        .await
        .unwrap();
    standby.sandbox.state = SandboxState::Running;
    store.observe(standby).await.unwrap();
    store
        .finish_operations(id, "create", OperationState::Succeeded, None)
        .await
        .unwrap();
    store
        .mark_warm_sandbox_ready(id, worker, Utc::now())
        .await
        .unwrap();
    id
}

#[tokio::test]
async fn clock_changes_require_a_new_observation_before_an_idle_slot_can_be_claimed() {
    let store = Store::memory().await.unwrap();
    let profile = runtime(Placement::Local);
    let worker = worker_for_pool(&store, &profile).await;
    let pool = store
        .create_sandbox_pool(&profile, &template(&profile), "pool")
        .await
        .unwrap()
        .id;
    let id = ready_standby(&store, pool, worker).await;
    for seconds in [-60, 60] {
        let invalid = Utc::now() + chrono::Duration::seconds(seconds);
        sqlx::query("UPDATE sandbox_pool_slots SET ready_at_ms=$1 WHERE sandbox_id=$2")
            .bind(invalid.timestamp_millis())
            .bind(id.to_string())
            .execute(&store.pool)
            .await
            .unwrap();
        store
            .mark_warm_sandbox_ready(id, worker, invalid)
            .await
            .unwrap();
        assert_eq!(store.sandbox_pool(pool).await.unwrap().ready, 0);
        assert_eq!(
            store
                .claim_sandbox_pool(pool, "retry")
                .await
                .unwrap_err()
                .code,
            ErrorCode::QuotaExceeded
        );
        store
            .mark_warm_sandbox_ready(id, worker, Utc::now())
            .await
            .unwrap();
        assert_eq!(store.sandbox_pool(pool).await.unwrap().ready, 1);
    }
    assert_eq!(
        store
            .claim_sandbox_pool(pool, "retry")
            .await
            .unwrap()
            .allocation
            .sandbox
            .id,
        id
    );
    store.close().await;
}

#[tokio::test]
async fn demand_grows_fresh_inventory_and_pressure_reduces_only_unclaimed_slots() {
    for placement in [Placement::Local, Placement::Kubernetes] {
        let store = Store::memory().await.unwrap();
        let profile = runtime(placement);
        let worker = worker_for_pool(&store, &profile).await;
        let mut spec = template(&profile);
        spec.template
            .metadata
            .insert("goldenhoop.pool.min_idle".into(), "1".into());
        spec.template
            .metadata
            .insert("goldenhoop.pool.forecast".into(), "5m".into());
        let pool = store
            .create_sandbox_pool(&profile, &spec, "pool")
            .await
            .unwrap()
            .id;
        let claimed = ready_standby(&store, pool, worker).await;
        let claim = store.claim_sandbox_pool(pool, "claim").await.unwrap();
        assert_eq!(claim.allocation.sandbox.id, claimed);
        refill(&store, pool, worker, None).await;
        refill(&store, pool, worker, None).await;
        let status = store.sandbox_pool(pool).await.unwrap();
        assert_eq!(
            (status.starting, status.collecting, status.claimed),
            (2, 0, 1)
        );
        assert!(store.sandbox_pool_work().await.unwrap().is_empty());
        if placement == Placement::Local {
            let status = store.installation_quota().await.unwrap();
            let request = UpdateInstallationQuota {
                installation_id: status.installation_id,
                expected_revision: status.revision,
                limits: InstallationQuota {
                    max_sandboxes: 3,
                    ..status.limits
                },
            };
            store.update_installation_quota(&request).await.unwrap();
            refill(&store, pool, worker, None).await;
        } else {
            refill(&store, pool, worker, Some(0)).await;
        }
        let status = store.sandbox_pool(pool).await.unwrap();
        assert_eq!(
            (status.starting, status.collecting, status.claimed),
            (1, 1, 1)
        );
        assert_eq!(store.installation_quota().await.unwrap().used.sandboxes, 3);
        let replay = store.claim_sandbox_pool(pool, "claim").await.unwrap();
        assert_eq!(replay.allocation.sandbox.id, claimed);
        assert_eq!(
            replay.allocation.sandbox.desired_state,
            DesiredState::Running
        );
        store.close().await;
    }
}

#[tokio::test]
async fn fixed_target_does_not_depend_on_node_samples() {
    let store = Store::memory().await.unwrap();
    let profile = runtime(Placement::Kubernetes);
    let worker = worker_for_pool(&store, &profile).await;
    let spec = template(&profile);
    let pool = store
        .create_sandbox_pool(&profile, &spec, "fixed")
        .await
        .unwrap()
        .id;
    for _ in 0..4 {
        refill(&store, pool, worker, Some(0)).await;
    }
    assert_eq!(store.sandbox_pool(pool).await.unwrap().starting, 3);
    store.close().await;
}

#[tokio::test]
async fn dashboard_hides_standby_and_pool_page_matches_individual_statistics() {
    let store = Store::memory().await.unwrap();
    let profile = runtime(Placement::Local);
    let mut spec = template(&profile);
    let worker = worker_for_pool(&store, &profile).await;
    let first = store
        .create_sandbox_pool(&profile, &spec, "first")
        .await
        .unwrap();
    spec.min_remaining_seconds = 180;
    let second = store
        .create_sandbox_pool(&profile, &spec, "second")
        .await
        .unwrap();
    let idle = ready_standby(&store, first.id, worker).await;
    store.retire_sandbox_pool(second.id).await.unwrap();
    let page = store.sandbox_pools(None, 50).await.unwrap();
    assert_eq!(page.items.len(), 2);
    for value in page.items {
        let expected = store.sandbox_pool(value.id).await.unwrap();
        assert_eq!(value.ready, expected.ready);
        assert_eq!(value.collecting, expected.collecting);
        assert_eq!(value.claimed, expected.claimed);
    }
    let dashboard = serde_json::to_value(store.sandbox_overview().await.unwrap()).unwrap();
    assert_eq!(dashboard["active"], 0);
    assert!(store.current_workbench().await.unwrap().0.is_empty());
    store
        .claim_sandbox_pool(first.id, "claim-one")
        .await
        .unwrap();
    let dashboard = serde_json::to_value(store.sandbox_overview().await.unwrap()).unwrap();
    assert_eq!(dashboard["active"], 1);
    assert_eq!(dashboard["items"][0]["id"], idle.to_string());
}

#[tokio::test]
async fn dashboard_window_is_bounded_after_ten_thousand_archived_rows() {
    let db = Store::memory().await.unwrap();
    let profile = runtime(Placement::Local);
    let spec = template(&profile).template;
    let (first, fresh) = db.admit_sandbox(&profile, &spec, "window").await.unwrap();
    assert!(fresh);
    let (replay, fresh) = db.admit_sandbox(&profile, &spec, "window").await.unwrap();
    assert!(!fresh);
    assert_eq!(first.sandbox.id, replay.sandbox.id);
    // A history row would fail to decode if fetched by the live-set query.
    sqlx::raw_sql("WITH RECURSIVE seq(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM seq WHERE n<10000)
       INSERT INTO sandboxes(id,desired,state,cleanup,payload,request,cpu_millis,memory_bytes,pids,create_operation)
          SELECT 'archived-'||n,'terminated','terminated','complete','{}','{}',1,1,1,'done-'||n FROM seq;
       INSERT INTO sandbox_scopes(sandbox_id,root_id,depth,envelope_cpu,envelope_memory,envelope_pids)
          SELECT id,id,0,1,1,1 FROM sandboxes WHERE cleanup='complete';").execute(&db.pool).await.unwrap();
    let overview = db.sandbox_overview().await.unwrap();
    assert_eq!(overview.active, 1);
    assert_eq!(overview.items[0].sandbox.id, first.sandbox.id);
    for i in 0..10 {
        db.create_sandbox(&profile, &spec, &format!("new-{i}"))
            .await
            .unwrap();
    }
    let overview = db.sandbox_overview().await.unwrap();
    assert_eq!(overview.active, 11);
    assert_eq!(overview.items.len(), 8);
    let (current, desktops) = db.current_workbench().await.unwrap();
    assert_eq!(current.len(), 11);
    assert!(current.iter().any(|s| s.id == first.sandbox.id));
    assert!(desktops.is_empty());
}
