//! Real worker/SQLite/reopen, explicitly synthetic VM and agent observations.
use super::*;
use async_trait::async_trait;
use futures_util::FutureExt;
use goldenhoop_store::{StoredTemplateVersion, TemplateDefinition};
mod memory;
use std::{
    collections::HashSet,
    future::Future,
    panic::AssertUnwindSafe,
    path::PathBuf,
    sync::{
        Mutex as StdMutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

fn profile() -> RuntimeProfile {
    serde_json::from_value(serde_json::json!({"id":"startup-worker-fixture","placement":"local","isolation":"firecracker","availability":"available","capabilities":["commands","files","pause","network_isolation","rootfs_snapshot","memory_snapshot","template_startup"],"max_resources":{"cpu_millis":4000,"memory_bytes":4294967296_u64,"pids":1024},"max_ttl_seconds":3600})).unwrap()
}
fn missing() -> ApiError {
    ApiError::new(ErrorCode::NotFound, "synthetic original execution absent")
}
fn lost() -> ApiError {
    ApiError::new(
        ErrorCode::BackendUnavailable,
        "synthetic transport reply lost",
    )
}

#[test]
fn startup_future_frames_remain_bounded_on_default_worker_threads() {
    fn root<F: Future>(_: impl FnOnce(&'static Worker) -> F) -> usize {
        std::mem::size_of::<F>()
    }
    fn linked<F: Future>(
        _: impl FnOnce(&'static Worker, &'static RuntimeHandle, &'static dyn WorkerDriver) -> F,
    ) -> usize {
        std::mem::size_of::<F>()
    }
    let reconcile = root(|w| w.reconcile(Uuid::nil()));
    let startup = linked(|w, h, d| w.sync_template_startup(h, d));
    let failed = linked(|w, h, d| w.fail_template_startup(h, d, "diagnostic"));
    eprintln!(
        "STARTUP_FUTURE_BYTES={{\"reconcile\":{reconcile},\"startup\":{startup},\"failed\":{failed}}}"
    );
    assert!(
        startup < 16 * 1024 && failed < 16 * 1024,
        "nested futures exceed the bounded worker frame budget"
    );
}
#[derive(Default)]
struct Backend {
    copies: StdMutex<HashMap<Uuid, RootfsRestoreObservation>>,
    memory: StdMutex<HashMap<Uuid, RuntimeHandle>>,
    closed: StdMutex<HashSet<Uuid>>,
    paused: StdMutex<HashSet<Uuid>>,
    jobs: StdMutex<HashMap<Uuid, (Execution, Vec<ExecutionEvent>)>>,
    starts: AtomicUsize,
    legacy: AtomicBool,
    pending: AtomicBool,
    launch_before_reply: AtomicBool,
    lose_inspect: AtomicBool,
    succeeded: AtomicBool,
    failed: AtomicBool,
    lose_start: AtomicBool,
    lose_close: AtomicBool,
}
impl Backend {
    fn complete(&self, id: Uuid, state: ExecutionState) {
        let mut jobs = self.jobs.lock().unwrap();
        let (record, events) = jobs.get_mut(&id).unwrap();
        record.state = state;
        record.exit_code = if state == ExecutionState::Succeeded {
            Some(0)
        } else {
            None
        };
        record.finished_at = Some(Utc::now());
        record.cleanup = CleanupState::Complete;
        events.push(ExecutionEvent {
            execution_id: id,
            sequence: events.len() as u64 + 1,
            timestamp: Utc::now(),
            kind: EventKind::Completed,
            data: serde_json::to_value(record).unwrap(),
        });
    }
    fn launch_pending(&self, id: Uuid) {
        let mut jobs = self.jobs.lock().unwrap();
        let (record, events) = jobs.get_mut(&id).unwrap();
        record.state = ExecutionState::Running;
        record.started_at = Some(Utc::now());
        record.cleanup = CleanupState::Pending;
        events.push(ExecutionEvent {
            execution_id: id,
            sequence: 1,
            timestamp: Utc::now(),
            kind: EventKind::Started,
            data: serde_json::json!({"synthetic":true}),
        });
    }
}
#[async_trait]
impl RootfsRestoreOps for Backend {
    fn validate_rootfs_restore(&self, request: &RootfsRestoreRequest) -> Result<(), ApiError> {
        request.validate_identity()
    }
    async fn restore_rootfs(
        &self,
        r: &RootfsRestoreRequest,
    ) -> Result<RootfsRestoreObservation, ApiError> {
        r.validate_identity()?;
        if self.closed.lock().unwrap().contains(&r.target.id) {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "synthetic target spent",
            ));
        }
        let mut copies = self.copies.lock().unwrap();
        Ok(copies
            .entry(r.target.id)
            .or_insert_with(|| {
                let handle = RuntimeHandle {
                    sandbox_id: r.target.id,
                    profile: r.target.profile.clone(),
                    backend_ref: Uuid::new_v4().to_string(),
                };
                RootfsRestoreObservation {
                    handle: handle.clone(),
                    materialization: RootfsMaterialization {
                        snapshot_id: r.snapshot_id,
                        restoration: r.restoration,
                        source: r.source.clone(),
                        target: handle,
                        request_sha256: r.fingerprint().unwrap(),
                        receipt: serde_json::json!({"synthetic_copy":r.target.id}),
                    },
                }
            })
            .clone())
    }
    async fn collect_rootfs_restore(&self, r: &RootfsRestoreRequest) -> Result<(), ApiError> {
        if self.lose_close.swap(false, Ordering::SeqCst) {
            return Err(lost());
        }
        self.closed.lock().unwrap().insert(r.target.id);
        Ok(())
    }
}

#[async_trait]
impl MemoryRestoreOps for Backend {
    fn validate_memory_restore(&self, request: &MemoryRestoreRequest) -> Result<(), ApiError> {
        request.validate_identity()
    }
    async fn restore_memory(&self, r: &MemoryRestoreRequest) -> Result<RuntimeHandle, ApiError> {
        r.validate_identity()?;
        Ok(self
            .memory
            .lock()
            .unwrap()
            .entry(r.target.id)
            .or_insert_with(|| RuntimeHandle {
                sandbox_id: r.target.id,
                profile: r.target.profile.clone(),
                backend_ref: format!("synthetic-memory-{}", Uuid::new_v4()),
            })
            .clone())
    }
    async fn collect_memory_restore(&self, r: &MemoryRestoreRequest) -> Result<(), ApiError> {
        self.closed.lock().unwrap().insert(r.target.id);
        Ok(())
    }
}

#[async_trait]
impl RuntimeDriver for Backend {
    fn operations(&self) -> RuntimeOperations<'_> {
        RuntimeOperations {
            rootfs_restore: Some(self),
            memory_restore: Some(self),
            ..RuntimeOperations::default()
        }
    }

    async fn probe(&self) -> RuntimeProfile {
        profile()
    }
    async fn create(&self, _: &Sandbox, _: &CreateSandbox) -> Result<RuntimeHandle, ApiError> {
        panic!("startup attempted ordinary sandbox create")
    }

    async fn inspect(&self, h: &RuntimeHandle) -> Result<RuntimeObservation, ApiError> {
        assert!(
            self.copies
                .lock()
                .unwrap()
                .get(&h.sandbox_id)
                .is_some_and(|v| v.handle == *h)
                || self.memory.lock().unwrap().get(&h.sandbox_id) == Some(h)
        );
        Ok(RuntimeObservation {
            state: if self.closed.lock().unwrap().contains(&h.sandbox_id) {
                ObservedState::Missing
            } else if self.paused.lock().unwrap().contains(&h.sandbox_id) {
                ObservedState::Paused
            } else {
                ObservedState::Running
            },
            exit_code: None,
            oom_killed: None,
            observed_at: Utc::now(),
        })
    }
    async fn pause(&self, h: &RuntimeHandle) -> Result<(), ApiError> {
        self.paused.lock().unwrap().insert(h.sandbox_id);
        Ok(())
    }
    async fn resume(&self, h: &RuntimeHandle) -> Result<(), ApiError> {
        self.paused.lock().unwrap().remove(&h.sandbox_id);
        Ok(())
    }
    async fn remove(&self, h: &RuntimeHandle) -> Result<(), ApiError> {
        assert!(self.closed.lock().unwrap().contains(&h.sandbox_id));
        Ok(())
    }
    async fn discover(&self) -> Result<Vec<RuntimeHandle>, ApiError> {
        Ok(self
            .copies
            .lock()
            .unwrap()
            .values()
            .map(|v| v.handle.clone())
            .collect())
    }
}
#[async_trait]
impl AgentTransport for Backend {
    async fn rpc(&self, h: &RuntimeHandle, r: &AgentRequest) -> Result<AgentResponse, ApiError> {
        match r {
            AgentRequest::Ping => Ok(AgentResponse::Pong {
                version: "synthetic".into(),
            }),
            AgentRequest::TaskOwnership {} => {
                if self.legacy.load(Ordering::SeqCst) {
                    Ok(AgentResponse::Pong {
                        version: "9999".into(),
                    })
                } else {
                    Ok(AgentResponse::TaskOwnership(TaskOwnershipInfo {
                        protocol: 1,
                        rooted_cgroup2: true,
                        max_parallel_commands: 4,
                    }))
                }
            }
            AgentRequest::Inspect { id } => {
                let jobs = self.jobs.lock().unwrap();
                let (record, _) = jobs.get(id).ok_or_else(missing)?;
                if self.lose_inspect.swap(false, Ordering::SeqCst) {
                    return Err(lost());
                }
                Ok(AgentResponse::Execution(record.clone()))
            }
            AgentRequest::Events { id, after } => self
                .jobs
                .lock()
                .unwrap()
                .get(id)
                .map(|v| {
                    AgentResponse::Events(
                        v.1.iter()
                            .filter(|e| e.sequence > *after)
                            .cloned()
                            .collect(),
                    )
                })
                .ok_or_else(missing),
            AgentRequest::Start { id, .. } => {
                self.starts.fetch_add(1, Ordering::SeqCst);
                let pending = self.pending.load(Ordering::SeqCst);
                let record = Execution {
                    id: *id,
                    sandbox_id: h.sandbox_id,
                    state: if pending {
                        ExecutionState::Pending
                    } else {
                        ExecutionState::Running
                    },
                    exit_code: None,
                    created_at: Utc::now(),
                    started_at: if pending { None } else { Some(Utc::now()) },
                    finished_at: None,
                    output_truncated: false,
                    cleanup: if pending {
                        CleanupState::NotRequired
                    } else {
                        CleanupState::Pending
                    },
                    reason: None,
                };
                let events = if pending {
                    Vec::new()
                } else {
                    vec![ExecutionEvent {
                        execution_id: *id,
                        sequence: 1,
                        timestamp: Utc::now(),
                        kind: EventKind::Started,
                        data: serde_json::json!({"synthetic":true}),
                    }]
                };
                assert!(
                    self.jobs
                        .lock()
                        .unwrap()
                        .insert(*id, (record, events))
                        .is_none(),
                    "startup Start was replayed"
                );
                if self.succeeded.load(Ordering::SeqCst) {
                    self.complete(*id, ExecutionState::Succeeded);
                }
                if self.failed.load(Ordering::SeqCst) {
                    self.complete(*id, ExecutionState::Failed);
                }
                if self.lose_start.swap(false, Ordering::SeqCst) {
                    return Err(lost());
                }
                let reply = self.jobs.lock().unwrap().get(id).unwrap().0.clone();
                if self.launch_before_reply.swap(false, Ordering::SeqCst) {
                    self.launch_pending(*id);
                }
                Ok(AgentResponse::Execution(reply))
            }
            AgentRequest::Cancel { id } => {
                self.complete(*id, ExecutionState::Cancelled);
                Ok(AgentResponse::Execution(
                    self.jobs.lock().unwrap().get(id).unwrap().0.clone(),
                ))
            }
            _ => panic!("unexpected synthetic startup request"),
        }
    }
}
#[async_trait]
impl WorkerDriver for Backend {
    async fn profile_snapshot(&self) -> RuntimeProfile {
        profile()
    }
    async fn reap_expired(&self) -> Result<Vec<Uuid>, ApiError> {
        Ok(Vec::new())
    }
}
fn worker(
    store: Store,
    backend: Arc<Backend>,
    artifacts: goldenhoop_artifacts::BlobStore,
) -> Arc<Worker> {
    Arc::new(Worker {
        store,
        drivers: HashMap::from([(profile().id, backend as Arc<dyn WorkerDriver>)]),
        registration: WorkerRegistration {
            id: Uuid::new_v4(),
            endpoint: "http://127.0.0.1:1".into(),
            token: "startup-worker-synthetic-token-0123456789".into(),
            heartbeat: Utc::now(),
            profiles: vec![profile()],
        },
        locks: Mutex::new(HashMap::new()),
        wake: tokio::sync::Notify::new(),
        execution_offsets: Mutex::new(HashMap::new()),
        cancellations: Mutex::new(HashMap::new()),
        context_closures: Mutex::new(HashMap::new()),
        artifacts,
        artifact_concurrency: Arc::new(Semaphore::new(2)),
        metrics: Default::default(),
        snapshot_concurrency: Arc::new(Semaphore::new(1)),
        template_concurrency: Arc::new(Semaphore::new(2)),
        network_controller_image: None,
        network_options: None,
        credentials: None,
        network_tasks: Mutex::new(HashMap::new()),
        #[cfg(all(target_os = "linux", target_arch = "x86_64", feature = "kubernetes"))]
        desktop_placement: None,
        desktop_streams: Default::default(),
    })
}
type Pools = Arc<StdMutex<Vec<Store>>>;
async fn checked<F, Fut>(test: F)
where
    F: FnOnce(Arc<Worker>, Arc<Backend>, PathBuf, Pools) -> Fut,
    Fut: Future<Output = ()>,
{
    let fixture_base = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.test-work/m4-startup-82c81233");
    std::fs::create_dir_all(&fixture_base).unwrap();
    let dir = tempfile::Builder::new()
        .prefix("gh-startup-worker-")
        .tempdir_in(&fixture_base)
        .unwrap();
    let root = dir.path().to_owned();
    let path = root.join("state.db");
    std::fs::write(root.join("task-owner.json"),serde_json::to_vec(&serde_json::json!({"owner":"82c81233-1892-4f44-a148-40ee9160e340","scope":"startup-worker-test","path":root})).unwrap()).unwrap();
    let store = Store::open(&path).await.unwrap();
    let pools = Arc::new(StdMutex::new(vec![store.clone()]));
    let backend = Arc::new(Backend::default());
    let blobs =
        goldenhoop_artifacts::BlobStore::local(&root.join("blobs"), store.installation_id())
            .unwrap();
    let w = worker(store, backend.clone(), blobs);
    // Keep nested worker futures out of the default Windows test thread stack.
    let outcome = AssertUnwindSafe(Box::pin(test(w.clone(), backend, path, pools.clone())))
        .catch_unwind()
        .await;
    let opened = std::mem::take(&mut *pools.lock().unwrap());
    for store in opened {
        store.close().await;
    }
    drop(w);
    dir.close().unwrap();
    assert!(!root.exists());
    if let Err(error) = outcome {
        std::panic::resume_unwind(error);
    }
}
async fn target(
    w: &Worker,
    backend: &Backend,
) -> (StoredTemplateVersion, Uuid, Uuid, RuntimeHandle) {
    target_with_ttl(w, backend, 600).await
}

async fn target_with_ttl(
    w: &Worker,
    backend: &Backend,
    ttl: u64,
) -> (StoredTemplateVersion, Uuid, Uuid, RuntimeHandle) {
    let mut request = CreateSandbox::new(profile().id, "sha256:synthetic-startup");
    request.ttl_seconds = ttl;
    let source = w
        .store
        .create_sandbox(&profile(), &request, "source")
        .await
        .unwrap()
        .sandbox;
    let mut stored = w.store.sandbox(source.id).await.unwrap();
    stored.sandbox.state = SandboxState::Starting;
    w.store.observe(stored.clone()).await.unwrap();
    let h = RuntimeHandle {
        sandbox_id: source.id,
        profile: profile().id,
        backend_ref: "synthetic-source".into(),
    };
    stored.handle = Some(h.clone());
    stored.sandbox.state = SandboxState::Running;
    w.store.observe(stored).await.unwrap();
    let snapshot = w
        .store
        .create_snapshot(
            &profile(),
            source.id,
            &CreateSnapshot {
                kind: SnapshotKind::Rootfs,
            },
            "capture",
        )
        .await
        .unwrap()
        .snapshot;
    w.store
        .begin_snapshot_capture(snapshot.id, &h)
        .await
        .unwrap();
    w.store
        .rootfs_source_released(snapshot.id, &h)
        .await
        .unwrap();
    let manifest = SnapshotManifest {
        format_version: 1,
        id: snapshot.id,
        source_sandbox_id: source.id,
        kind: SnapshotKind::Rootfs,
        driver: profile().id,
        architecture: "x86_64".into(),
        image_digest: source.image,
        objects: std::collections::BTreeMap::from([(
            "disk".into(),
            format!("sha256:{}", "d".repeat(64)),
        )]),
        runtime_version: "synthetic-startup".into(),
        created_at: snapshot.created_at,
    };
    w.store
        .snapshot_capture_ready(
            snapshot.id,
            &h,
            &manifest,
            &serde_json::json!({"synthetic_capture":snapshot.id}),
        )
        .await
        .unwrap();
    let template = w.store.create_template("startup", "catalog").await.unwrap();
    let version = w
        .store
        .create_template_version(
            template.id,
            snapshot.id,
            &TemplateDefinition {
                defaults: request,
                startup: Some(CommandSpec::new(["resident-startup"])),
            },
            None,
            &profile(),
            "version",
        )
        .await
        .unwrap();
    w.store
        .begin_template_publication(version.pin.version)
        .await
        .unwrap();
    w.store
        .template_publication_ready(
            version.pin.version,
            &RootfsPinObservation {
                request_sha256: version.pin.fingerprint().unwrap(),
                manifest: version.pin.manifest.clone(),
                phase: RootfsPinPhase::Held,
                content_verified: true,
                startup: Some(goldenhoop_runtime::RootfsStartupEvidence {
                    request_sha256: version.pin.fingerprint().unwrap(),
                    boot_sha256: "b".repeat(64),
                    task_ownership: TaskOwnershipInfo {
                        protocol: 1,
                        rooted_cgroup2: true,
                        max_parallel_commands: 4,
                    },
                }),
                receipt: serde_json::json!({"synthetic_held":true}),
            },
        )
        .await
        .unwrap();
    let allocation = w
        .store
        .create_template_allocation(template.id, version.pin.version, &profile(), "allocate")
        .await
        .unwrap();
    let id = allocation.restoration.request.target.id;
    let execution = allocation.startup.unwrap().execution;
    w.store.begin_rootfs_restoration(id).await.unwrap();
    let copy = backend
        .restore_rootfs(&allocation.restoration.request)
        .await
        .unwrap();
    w.store
        .record_rootfs_materialization(id, &copy)
        .await
        .unwrap();
    let mut current = w.store.sandbox(id).await.unwrap();
    current.sandbox.state = SandboxState::Starting;
    w.store.observe(current).await.unwrap();
    (version, id, execution, copy.handle)
}

#[tokio::test]
async fn lost_start_reply_reopens_same_execution_and_ordinary_command_finishes_beside_resident_startup()
 {
    checked(|w, backend, path, pools| async move {
        let (version, id, startup, _) = target(&w, &backend).await;
        backend.lose_start.store(true, Ordering::SeqCst);
        Box::pin(w.reconcile(id)).await.unwrap();
        assert_eq!(backend.starts.load(Ordering::SeqCst), 1);
        assert_eq!(
            w.store.sandbox(id).await.unwrap().sandbox.state,
            SandboxState::Unknown
        );
        w.store.close().await;
        let reopened = Store::open(&path).await.unwrap();
        pools.lock().unwrap().push(reopened.clone());
        let recovered = worker(reopened, backend.clone(), w.artifacts.clone());
        Box::pin(recovered.reconcile(id)).await.unwrap();
        assert_eq!(backend.starts.load(Ordering::SeqCst), 1);
        assert_eq!(
            recovered.store.sandbox(id).await.unwrap().sandbox.state,
            SandboxState::Running
        );
        let retry = recovered
            .store
            .create_template_allocation(
                version.pin.template,
                version.pin.version,
                &profile(),
                "allocate",
            )
            .await
            .unwrap();
        assert_eq!(retry.startup.unwrap().execution, startup);
        let ordinary = recovered
            .store
            .create_execution(id, &CommandSpec::new(["ordinary"]), "ordinary")
            .await
            .unwrap();
        Box::pin(recovered.reconcile(id)).await.unwrap();
        backend.complete(ordinary.id, ExecutionState::Succeeded);
        Box::pin(recovered.reconcile(id)).await.unwrap();
        assert_eq!(
            recovered
                .store
                .execution(ordinary.id)
                .await
                .unwrap()
                .execution
                .state,
            ExecutionState::Succeeded
        );
        assert_eq!(
            recovered
                .store
                .execution(startup)
                .await
                .unwrap()
                .execution
                .state,
            ExecutionState::Running
        );
    })
    .await;
}

#[tokio::test]
async fn execution_batch_rotates_past_a_full_page_of_live_jobs_without_replay() {
    checked(|w, backend, _, _| async move {
        let (_, id, _, _) = target(&w, &backend).await;
        Box::pin(w.reconcile(id)).await.unwrap();
        let spec = CommandSpec::new(["long"]);
        for index in 0..36 {
            w.store
                .create_execution(id, &spec, &format!("long-{index}"))
                .await
                .unwrap();
        }
        // The resident startup stays running throughout. A repeated LIMIT 16
        // at offset zero could otherwise starve all the remaining commands.
        for expected_starts in [16, 32, 37, 37] {
            Box::pin(w.reconcile(id)).await.unwrap();
            assert_eq!(backend.starts.load(Ordering::SeqCst), expected_starts);
        }
        assert_eq!(w.store.execution_work(id).await.unwrap().len(), 37);
    })
    .await;
}

#[tokio::test]
async fn started_event_and_exact_guest_start_time_are_published_in_the_same_sync() {
    for lose_readback in [false, true] {
        checked(|w, backend, _, _| async move {
            let (_, id, _, handle) = target(&w, &backend).await;
            Box::pin(w.reconcile(id)).await.unwrap();
            let command = w
                .store
                .create_execution(id, &CommandSpec::new(["long"]), "long")
                .await
                .unwrap();
            let stored = w.store.execution(command.id).await.unwrap();
            backend.pending.store(true, Ordering::SeqCst);
            backend.launch_before_reply.store(true, Ordering::SeqCst);
            backend.lose_inspect.store(lose_readback, Ordering::SeqCst);
            let result = w.sync_execution(&handle, backend.as_ref(), stored).await;
            if lose_readback {
                assert_eq!(result.unwrap_err().code, ErrorCode::BackendUnavailable);
                let retry = w.store.execution(command.id).await.unwrap();
                assert_eq!(retry.cursor, 0);
                assert_eq!(retry.execution.state, ExecutionState::Pending);
                assert!(w.store.events(command.id, 0).await.unwrap().is_empty());
                assert!(
                    w.sync_execution(&handle, backend.as_ref(), retry)
                        .await
                        .unwrap()
                );
            } else {
                assert!(result.unwrap());
            }

            let stored = w.store.execution(command.id).await.unwrap();
            let events = w.store.events(command.id, 0).await.unwrap();
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].kind, EventKind::Started);
            assert_eq!(stored.cursor, events[0].sequence);
            assert_eq!(stored.execution.state, ExecutionState::Running);
            let original = backend.jobs.lock().unwrap()[&command.id]
                .0
                .started_at
                .unwrap();
            assert_eq!(stored.execution.started_at, Some(original));
            assert_eq!(backend.starts.load(Ordering::SeqCst), 2); // startup + ordinary command
        })
        .await;
    }
}

#[tokio::test]
async fn pending_launch_is_not_activation_and_finite_success_keeps_its_actual_completion() {
    checked(|w, backend, _, _| async move {
        let (_, id, startup, _) = target(&w, &backend).await;
        backend.pending.store(true, Ordering::SeqCst);
        Box::pin(w.reconcile(id)).await.unwrap();
        assert_eq!(
            w.store.sandbox(id).await.unwrap().sandbox.state,
            SandboxState::Starting
        );
        let op = w
            .store
            .rootfs_restoration(id)
            .await
            .unwrap()
            .unwrap()
            .request
            .restoration;
        assert_eq!(
            w.store.operation(op).await.unwrap().state,
            OperationState::Running
        );
        backend.launch_pending(startup);
        Box::pin(w.reconcile(id)).await.unwrap();
        assert_eq!(
            w.store.sandbox(id).await.unwrap().sandbox.state,
            SandboxState::Running
        );
        backend.complete(startup, ExecutionState::Succeeded);
        Box::pin(w.reconcile(id)).await.unwrap();
        assert_eq!(
            w.store.execution(startup).await.unwrap().execution.state,
            ExecutionState::Succeeded
        );
        assert_eq!(
            w.store.sandbox(id).await.unwrap().sandbox.state,
            SandboxState::Running
        );
    })
    .await;
}

#[tokio::test]
async fn spent_pre_rpc_dispatch_and_version_only_old_agent_never_receive_start() {
    for legacy in [false, true] {
        checked(|w, backend, _, _| async move {
            let (_, id, _, handle) = target(&w, &backend).await;
            if legacy {
                backend.legacy.store(true, Ordering::SeqCst);
            } else {
                assert!(w.store.begin_template_startup(id, &handle).await.unwrap());
            }
            Box::pin(w.reconcile(id)).await.unwrap();
            assert_eq!(backend.starts.load(Ordering::SeqCst), 0);
            let state = w.store.sandbox(id).await.unwrap().sandbox;
            assert_eq!(state.state, SandboxState::Failed);
            assert_eq!(state.cleanup, CleanupState::Complete);
        })
        .await;
    }
}

#[tokio::test]
async fn failed_startup_retains_unconfirmed_collection_and_next_reconcile_retries_original_target()
{
    checked(|w, backend, _, _| async move {
        let (_, id, startup, _) = target(&w, &backend).await;
        backend.failed.store(true, Ordering::SeqCst);
        backend.lose_close.store(true, Ordering::SeqCst);
        Box::pin(w.reconcile(id)).await.unwrap();
        let state = w.store.sandbox(id).await.unwrap().sandbox;
        assert_eq!(state.state, SandboxState::Failed);
        assert_ne!(state.cleanup, CleanupState::Complete);
        assert_eq!(
            w.store.execution(startup).await.unwrap().execution.state,
            ExecutionState::Failed
        );
        assert!(
            !w.store
                .rootfs_restoration(id)
                .await
                .unwrap()
                .unwrap()
                .collected
        );
        Box::pin(w.reconcile(id)).await.unwrap();
        let state = w.store.sandbox(id).await.unwrap().sandbox;
        assert_eq!(state.state, SandboxState::Failed);
        assert_eq!(state.cleanup, CleanupState::Complete);
        assert_eq!(backend.starts.load(Ordering::SeqCst), 1);
    })
    .await;
}
