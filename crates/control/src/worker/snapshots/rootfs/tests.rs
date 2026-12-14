//! Actual SQLite/worker restart tests. Every runtime observation is synthetic;
//! these tests establish no VM, thaw, isolated inspector or hardware support.
use super::*;
use async_trait::async_trait;
use futures_util::FutureExt;
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    future::Future,
    panic::AssertUnwindSafe,
    path::PathBuf,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

const PENDING: usize = 0;
const READY: usize = 1;
const FAILED: usize = 2;
const REFUSED: usize = 3;
const UNKNOWN: usize = 4;
const COLLECTED: usize = 5;
mod restorations;
fn profile() -> RuntimeProfile {
    RuntimeProfile {
        id: "rootfs-worker-fixture".into(),
        placement: Placement::Local,
        isolation: Isolation::Firecracker,
        availability: Availability::Available,
        capabilities: BTreeSet::from([
            Capability::Commands,
            Capability::Files,
            Capability::Pause,
            Capability::NetworkIsolation,
            Capability::RootfsSnapshot,
        ]),
        code_languages: Default::default(),
        max_resources: ResourceLimits {
            cpu_millis: 4000,
            memory_bytes: 4 * 1024 * 1024 * 1024,
            pids: 1024,
        },
        max_ttl_seconds: 3600,
        reason: None,
    }
}
fn intent() -> CreateSnapshot {
    CreateSnapshot {
        kind: SnapshotKind::Rootfs,
    }
}
fn error() -> ApiError {
    ApiError::new(
        ErrorCode::BackendUnavailable,
        "synthetic rootfs transport uncertainty",
    )
}
#[derive(Default)]
struct Backend {
    restores: AtomicUsize,
    allocations: AtomicUsize,
    restore_collections: AtomicUsize,
    restore_reply_lost: AtomicBool,
    restore_collection_fails: AtomicBool,
    hold_restore: AtomicBool,
    restore_entered: tokio::sync::Notify,
    restore_release: tokio::sync::Notify,
    restored: std::sync::Mutex<HashMap<Uuid, RootfsRestoreObservation>>,
    closed_targets: std::sync::Mutex<HashSet<Uuid>>,
    captures: AtomicUsize,
    inspections: AtomicUsize,
    collections: AtomicUsize,
    mode: AtomicUsize,
    collect_mode: AtomicUsize,
    released: AtomicBool,
    unsupported: AtomicBool,
    lose_reply: AtomicBool,
    foreign: AtomicBool,
}
impl Backend {
    fn observation(&self, request: &RootfsCaptureRequest, mode: usize) -> RootfsCaptureObservation {
        let state = match mode {
            PENDING => RootfsCaptureState::Pending,
            UNKNOWN => RootfsCaptureState::Unknown(error()),
            FAILED => RootfsCaptureState::Failed(ApiError::new(
                ErrorCode::InvalidState,
                "synthetic failed disk/inspection",
            )),
            COLLECTED => RootfsCaptureState::Collected,
            REFUSED => RootfsCaptureState::Refused {
                reason: ApiError::new(
                    ErrorCode::InvalidState,
                    "synthetic permanent unused-ID closure",
                ),
                receipt: serde_json::json!({"capture":request.id,"original_source":request.handle,"closed":true}),
            },
            READY => RootfsCaptureState::Ready {
                manifest: Box::new(SnapshotManifest {
                    format_version: 1,
                    id: request.id,
                    source_sandbox_id: request.source.id,
                    kind: SnapshotKind::Rootfs,
                    driver: request.handle.profile.clone(),
                    architecture: "x86_64".into(),
                    image_digest: request.source.image.clone(),
                    objects: BTreeMap::from([(
                        "disk".into(),
                        format!("sha256:{}", "d".repeat(64)),
                    )]),
                    runtime_version: "synthetic-rootfs-v1".into(),
                    created_at: request.created_at,
                }),
                reference: serde_json::json!({"capture":request.id,"private":"synthetic-internal-reference"}),
            },
            _ => unreachable!(),
        };
        let mut source = request.handle.clone();
        if self.foreign.load(Ordering::SeqCst) {
            source.backend_ref.push_str("-foreign");
        }
        RootfsCaptureObservation {
            id: request.id,
            source,
            source_released: self.released.load(Ordering::SeqCst),
            state,
        }
    }
}
#[async_trait]
impl RootfsCaptureOps for Backend {
    fn validate_rootfs_capture(&self, request: &RootfsCaptureRequest) -> Result<(), ApiError> {
        request.validate_identity()
    }
    async fn capture_rootfs(
        &self,
        r: &RootfsCaptureRequest,
    ) -> Result<RootfsCaptureObservation, ApiError> {
        self.captures.fetch_add(1, Ordering::SeqCst);
        if self.lose_reply.swap(false, Ordering::SeqCst) {
            return Err(error());
        }
        Ok(self.observation(r, self.mode.load(Ordering::SeqCst)))
    }
    async fn inspect_rootfs_capture(
        &self,
        r: &RootfsCaptureRequest,
    ) -> Result<RootfsCaptureObservation, ApiError> {
        self.inspections.fetch_add(1, Ordering::SeqCst);
        Ok(self.observation(r, self.mode.load(Ordering::SeqCst)))
    }
    async fn collect_rootfs_capture(
        &self,
        r: &RootfsCaptureRequest,
    ) -> Result<RootfsCaptureObservation, ApiError> {
        self.collections.fetch_add(1, Ordering::SeqCst);
        Ok(self.observation(r, self.collect_mode.load(Ordering::SeqCst)))
    }
}

#[async_trait]
impl RootfsRestoreOps for Backend {
    fn validate_rootfs_restore(&self, request: &RootfsRestoreRequest) -> Result<(), ApiError> {
        request.validate_identity()
    }
    async fn restore_rootfs(
        &self,
        request: &RootfsRestoreRequest,
    ) -> Result<RootfsRestoreObservation, ApiError> {
        self.restores.fetch_add(1, Ordering::SeqCst);
        if self
            .closed_targets
            .lock()
            .unwrap()
            .contains(&request.target.id)
        {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "synthetic permanently closed target",
            ));
        }
        if self.hold_restore.load(Ordering::SeqCst) {
            self.restore_entered.notify_one();
            self.restore_release.notified().await;
        }
        let observed = {
            let mut targets = self.restored.lock().unwrap();
            targets.entry(request.target.id).or_insert_with(||{
                self.allocations.fetch_add(1,Ordering::SeqCst);
                let handle=RuntimeHandle {sandbox_id:request.target.id,profile:profile().id,backend_ref:Uuid::new_v4().to_string()};
                RootfsRestoreObservation {handle:handle.clone(),materialization:RootfsMaterialization {snapshot_id:request.snapshot_id,
                    restoration:request.restoration,source:request.source.clone(),target:handle,request_sha256:request.fingerprint().unwrap(),
                    receipt:serde_json::json!({"scope":"synthetic copy binding; no physical proof","target":request.target.id})}}
            }).clone()
        };
        if self.restore_reply_lost.swap(false, Ordering::SeqCst) {
            return Err(error());
        }
        Ok(observed)
    }
    async fn collect_rootfs_restore(&self, request: &RootfsRestoreRequest) -> Result<(), ApiError> {
        self.restore_collections.fetch_add(1, Ordering::SeqCst);
        if self.restore_collection_fails.load(Ordering::SeqCst) {
            return Err(error());
        }
        self.closed_targets
            .lock()
            .unwrap()
            .insert(request.target.id);
        Ok(())
    }
}

#[async_trait]
impl RuntimeDriver for Backend {
    fn operations(&self) -> RuntimeOperations<'_> {
        RuntimeOperations {
            rootfs_capture: (!self.unsupported.load(Ordering::SeqCst)).then_some(self),
            rootfs_restore: (!self.unsupported.load(Ordering::SeqCst)).then_some(self),
            ..RuntimeOperations::default()
        }
    }

    async fn probe(&self) -> RuntimeProfile {
        profile()
    }
    async fn create(&self, _: &Sandbox, _: &CreateSandbox) -> Result<RuntimeHandle, ApiError> {
        panic!("rootfs capture fell through to ordinary VM creation")
    }
    async fn inspect(&self, handle: &RuntimeHandle) -> Result<RuntimeObservation, ApiError> {
        Ok(RuntimeObservation {
            state: if self
                .closed_targets
                .lock()
                .unwrap()
                .contains(&handle.sandbox_id)
            {
                ObservedState::Missing
            } else {
                ObservedState::Running
            },
            exit_code: None,
            oom_killed: None,
            observed_at: Utc::now(),
        })
    }
    async fn remove(&self, handle: &RuntimeHandle) -> Result<(), ApiError> {
        assert!(
            self.restored
                .lock()
                .unwrap()
                .contains_key(&handle.sandbox_id),
            "rootfs content cleanup implicitly removed the live source"
        );
        self.closed_targets
            .lock()
            .unwrap()
            .insert(handle.sandbox_id);
        Ok(())
    }
    async fn discover(&self) -> Result<Vec<RuntimeHandle>, ApiError> {
        let closed = self.closed_targets.lock().unwrap();
        Ok(self
            .restored
            .lock()
            .unwrap()
            .values()
            .filter(|v| !closed.contains(&v.handle.sandbox_id))
            .map(|v| v.handle.clone())
            .collect())
    }
}
#[async_trait]
impl AgentTransport for Backend {
    async fn rpc(
        &self,
        handle: &RuntimeHandle,
        request: &AgentRequest,
    ) -> Result<AgentResponse, ApiError> {
        assert!(
            self.restored
                .lock()
                .unwrap()
                .contains_key(&handle.sandbox_id),
            "rootfs capture replayed a workload operation"
        );
        assert!(
            matches!(request, AgentRequest::Ping),
            "fresh rootfs restoration replayed a retained execution"
        );
        Ok(AgentResponse::Pong {
            version: "synthetic-rootfs-v1".into(),
        })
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
struct Context {
    root: PathBuf,
    pools: std::sync::Mutex<Vec<Store>>,
}
impl Context {
    async fn worker(&self, backend: Arc<Backend>) -> Arc<Worker> {
        let store = Store::open(&self.root.join("control.db")).await.unwrap();
        self.pools.lock().unwrap().push(store.clone());
        let artifacts = goldenhoop_artifacts::BlobStore::local(
            &self.root.join("blobs"),
            store.installation_id(),
        )
        .unwrap();
        Arc::new(Worker {
            store,
            drivers: HashMap::from([(profile().id, backend as Arc<dyn WorkerDriver>)]),
            registration: WorkerRegistration {
                id: Uuid::new_v4(),
                endpoint: "http://127.0.0.1:1".into(),
                token: "synthetic-rootfs-worker-token-0123456789abcdef".into(),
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
}
async fn checked<F, Fut>(test: F)
where
    F: FnOnce(Arc<Worker>, Arc<Backend>, Arc<Context>) -> Fut,
    Fut: Future<Output = ()>,
{
    let directory = tempfile::Builder::new()
        .prefix("gh-rootfs-worker-")
        .tempdir()
        .unwrap();
    let root = directory.path().to_owned();
    let ctx = Arc::new(Context {
        root: root.clone(),
        pools: Default::default(),
    });
    let backend = Arc::new(Backend::default());
    let worker = ctx.worker(backend.clone()).await;
    let outcome = AssertUnwindSafe(test(worker.clone(), backend, ctx.clone()))
        .catch_unwind()
        .await;
    let pools = std::mem::take(&mut *ctx.pools.lock().unwrap());
    for pool in pools {
        pool.close().await;
    }
    drop(worker);
    drop(ctx);
    directory.close().unwrap();
    assert!(!root.exists());
    if let Err(error) = outcome {
        std::panic::resume_unwind(error);
    }
}
async fn source(worker: &Worker) -> Sandbox {
    let created = worker
        .store
        .create_sandbox(
            &profile(),
            &CreateSandbox::new(profile().id, "synthetic-rootfs-image"),
            "source",
        )
        .await
        .unwrap();
    let mut stored = worker.store.sandbox(created.sandbox.id).await.unwrap();
    stored.sandbox.state = SandboxState::Starting;
    worker.store.observe(stored.clone()).await.unwrap();
    stored.sandbox.state = SandboxState::Running;
    stored.handle = Some(RuntimeHandle {
        sandbox_id: stored.sandbox.id,
        profile: profile().id,
        backend_ref: Uuid::new_v4().to_string(),
    });
    worker.store.observe(stored.clone()).await.unwrap();
    stored.sandbox
}
async fn advance(worker: &Worker, id: Uuid) {
    if let Err(error) = worker.reconcile_snapshot(id).await {
        worker.snapshot_error(id, &error).await.unwrap();
    }
}

#[tokio::test]
async fn released_rootfs_source_keeps_running_during_inspector_uncertainty_then_after_ready_and_disk_gc()
 {
    checked(|worker, backend, _| async move {
        let src = source(&worker).await;
        let id = worker
            .admit_snapshot(src.id, &intent(), "capture")
            .await
            .unwrap()
            .snapshot
            .id;
        worker.reconcile_snapshot(id).await.unwrap();
        assert!(worker.store.snapshot_source_fenced(src.id).await.unwrap());
        backend.released.store(true, Ordering::SeqCst);
        backend.mode.store(UNKNOWN, Ordering::SeqCst);
        worker.reconcile_snapshot(id).await.unwrap();
        assert_eq!(
            worker.store.snapshot(id).await.unwrap().snapshot.state,
            SnapshotState::Unknown
        );
        worker
            .store
            .require_snapshot_dispatch(src.id)
            .await
            .unwrap();
        backend.mode.store(READY, Ordering::SeqCst);
        // After thaw a continuously running command can own the source on
        // every maintenance tick. One scheduling pass must retain its turn.
        let command = worker.lock(src.id).await.lock_owned().await;
        let mut tasks = JoinSet::new();
        worker
            .schedule_snapshot_work(&mut tasks, &mut 0)
            .await
            .unwrap();
        tokio::task::yield_now().await;
        drop(command);
        while let Some(result) = tasks.join_next().await {
            result.unwrap();
        }
        assert_eq!(
            worker.store.snapshot(id).await.unwrap().snapshot.state,
            SnapshotState::Ready
        );
        assert_eq!(backend.captures.load(Ordering::SeqCst), 1);
        assert_eq!(
            worker.store.sandbox(src.id).await.unwrap().sandbox.state,
            SandboxState::Running
        );
        worker.store.delete_snapshot(id, "delete").await.unwrap();
        backend.collect_mode.store(COLLECTED, Ordering::SeqCst);
        worker.reconcile_snapshot(id).await.unwrap();
        let snapshot = worker.store.snapshot(id).await.unwrap();
        assert_eq!(snapshot.snapshot.state, SnapshotState::Collected);
        assert_eq!(snapshot.snapshot.cleanup, CleanupState::Complete);
        assert!(!snapshot.source_collected && !snapshot.source_fenced);
        assert_eq!(
            worker
                .store
                .sandbox(src.id)
                .await
                .unwrap()
                .sandbox
                .desired_state,
            DesiredState::Running
        );
    })
    .await;
}

#[tokio::test]
async fn lost_capture_reply_reopens_database_and_inspects_same_id_without_capture_replay() {
    checked(|worker, backend, ctx| async move {
        let src = source(&worker).await;
        backend.lose_reply.store(true, Ordering::SeqCst);
        let id = worker
            .admit_snapshot(src.id, &intent(), "capture")
            .await
            .unwrap()
            .snapshot
            .id;
        advance(&worker, id).await;
        assert!(worker.store.snapshot(id).await.unwrap().dispatched);
        assert!(worker.store.snapshot_source_fenced(src.id).await.unwrap());
        worker.store.close().await;
        let restarted = ctx.worker(backend.clone()).await;
        backend.released.store(true, Ordering::SeqCst);
        backend.mode.store(REFUSED, Ordering::SeqCst);
        restarted.reconcile_snapshot(id).await.unwrap();
        let snapshot = restarted.store.snapshot(id).await.unwrap();
        assert_eq!(snapshot.snapshot.state, SnapshotState::Failed);
        assert_eq!(snapshot.snapshot.cleanup, CleanupState::Complete);
        assert!(snapshot.capture_refusal.is_some() && !snapshot.source_fenced);
        assert_eq!(backend.captures.load(Ordering::SeqCst), 1);
        assert_eq!(backend.inspections.load(Ordering::SeqCst), 1);
        assert_eq!(
            restarted
                .admit_snapshot(src.id, &intent(), "capture")
                .await
                .unwrap()
                .snapshot
                .id,
            id
        );
        assert_eq!(
            restarted.store.sandbox(src.id).await.unwrap().sandbox.state,
            SandboxState::Running
        );
    })
    .await;
}

#[tokio::test]
async fn failed_rootfs_capture_preserves_source_fence_until_recovery_and_requires_separate_positive_gc()
 {
    checked(|worker, backend, _| async move {
        let src = source(&worker).await;
        backend.mode.store(FAILED, Ordering::SeqCst);
        backend.collect_mode.store(UNKNOWN, Ordering::SeqCst);
        let id = worker
            .admit_snapshot(src.id, &intent(), "capture")
            .await
            .unwrap()
            .snapshot
            .id;
        worker.reconcile_snapshot(id).await.unwrap();
        let failed = worker.store.snapshot_created(id).await.unwrap();
        assert_eq!(failed.snapshot.state, SnapshotState::Failed);
        assert_eq!(failed.operation.state, OperationState::Failed);
        assert_eq!(failed.snapshot.cleanup, CleanupState::Unknown);
        assert!(worker.store.snapshot_source_fenced(src.id).await.unwrap());
        backend.released.store(true, Ordering::SeqCst);
        worker.reconcile_snapshot(id).await.unwrap();
        assert!(!worker.store.snapshot_source_fenced(src.id).await.unwrap());
        assert_eq!(
            worker.store.snapshot(id).await.unwrap().snapshot.cleanup,
            CleanupState::Unknown
        );
        backend.collect_mode.store(COLLECTED, Ordering::SeqCst);
        worker.reconcile_snapshot(id).await.unwrap();
        let collected = worker.store.snapshot_created(id).await.unwrap();
        assert_eq!(collected.snapshot.cleanup, CleanupState::Complete);
        assert_eq!(collected.operation.state, OperationState::Failed);
        assert_eq!(
            worker.store.sandbox(src.id).await.unwrap().sandbox.state,
            SandboxState::Running
        );
    })
    .await;
}

#[tokio::test]
async fn pending_rootfs_deletion_retains_fence_and_cannot_accept_a_late_ready_as_gc() {
    checked(|worker, backend, _| async move {
        let src = source(&worker).await;
        let created = worker
            .admit_snapshot(src.id, &intent(), "capture")
            .await
            .unwrap();
        let id = created.snapshot.id;
        worker.reconcile_snapshot(id).await.unwrap();
        let deletion = worker.store.delete_snapshot(id, "delete").await.unwrap();
        backend.collect_mode.store(UNKNOWN, Ordering::SeqCst);
        worker.reconcile_snapshot(id).await.unwrap();
        assert!(worker.store.snapshot_source_fenced(src.id).await.unwrap());
        assert_eq!(
            worker.store.snapshot(id).await.unwrap().snapshot.cleanup,
            CleanupState::Unknown
        );
        backend.released.store(true, Ordering::SeqCst);
        backend.collect_mode.store(READY, Ordering::SeqCst);
        worker.reconcile_snapshot(id).await.unwrap();
        assert_eq!(
            worker.store.snapshot(id).await.unwrap().snapshot.state,
            SnapshotState::Collecting
        );
        assert!(
            !worker
                .store
                .operation(deletion.id)
                .await
                .unwrap()
                .state
                .is_terminal()
        );
        backend.collect_mode.store(COLLECTED, Ordering::SeqCst);
        worker.reconcile_snapshot(id).await.unwrap();
        assert_eq!(
            worker.store.operation(deletion.id).await.unwrap().state,
            OperationState::Succeeded
        );
        assert_eq!(
            worker
                .store
                .operation(created.operation.id)
                .await
                .unwrap()
                .state,
            OperationState::Cancelled
        );
        assert_eq!(
            worker.store.sandbox(src.id).await.unwrap().sandbox.state,
            SandboxState::Running
        );
    })
    .await;
}

#[tokio::test]
async fn unsupported_or_foreign_rootfs_observation_never_releases_fence_or_grants_ready() {
    checked(|worker, backend, _| async move {
        let src = source(&worker).await;
        backend.unsupported.store(true, Ordering::SeqCst);
        assert_eq!(
            worker
                .admit_snapshot(src.id, &intent(), "unsupported")
                .await
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedCapability
        );
        assert!(!worker.store.snapshot_source_fenced(src.id).await.unwrap());
        backend.unsupported.store(false, Ordering::SeqCst);
        backend.foreign.store(true, Ordering::SeqCst);
        backend.mode.store(READY, Ordering::SeqCst);
        backend.released.store(true, Ordering::SeqCst);
        let id = worker
            .admit_snapshot(src.id, &intent(), "capture")
            .await
            .unwrap()
            .snapshot
            .id;
        advance(&worker, id).await;
        assert!(worker.store.snapshot_source_fenced(src.id).await.unwrap());
        assert_ne!(
            worker.store.snapshot(id).await.unwrap().snapshot.state,
            SnapshotState::Ready
        );
        backend.foreign.store(false, Ordering::SeqCst);
        backend.released.store(false, Ordering::SeqCst);
        advance(&worker, id).await;
        assert!(worker.store.snapshot_source_fenced(src.id).await.unwrap());
        backend.released.store(true, Ordering::SeqCst);
        worker.reconcile_snapshot(id).await.unwrap();
        assert_eq!(
            worker.store.snapshot(id).await.unwrap().snapshot.state,
            SnapshotState::Ready
        );
        assert_eq!(backend.captures.load(Ordering::SeqCst), 1);
    })
    .await;
}
