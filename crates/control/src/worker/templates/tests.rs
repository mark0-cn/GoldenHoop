//! Real SQLite/worker reopen and scheduling with synthetic native pin replies.
//! No content, VM, guest, inspector or actual manager IPC acceptance is claimed.
mod allocation;
use super::*;
use async_trait::async_trait;
use futures_util::FutureExt;
use goldenhoop_store::TemplateDefinition;
use std::{
    future::Future,
    panic::AssertUnwindSafe,
    path::PathBuf,
    sync::{
        Mutex as StdMutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

fn profile() -> RuntimeProfile {
    serde_json::from_value(serde_json::json!({"id":"template-worker-fixture","placement":"local","isolation":"firecracker","availability":"available","capabilities":["commands","files","pause","network_isolation","rootfs_snapshot","artifacts"],"max_resources":{"cpu_millis":4000,"memory_bytes":4294967296_u64,"pids":1024},"max_ttl_seconds":3600})).unwrap()
}
fn uncertain() -> ApiError {
    ApiError::new(ErrorCode::BackendUnavailable, "synthetic lost pin reply")
}
#[derive(Default)]
struct Backend {
    pins: StdMutex<HashMap<Uuid, (String, RootfsPinPhase)>>,
    reservations: AtomicUsize,
    verifications: AtomicUsize,
    closes: AtomicUsize,
    lose_pin: AtomicBool,
    lose_close: AtomicBool,
    pins_offline: AtomicBool,
    foreign: AtomicBool,
    inspected_verified: AtomicBool,
    unverified_hold: AtomicBool,
    startup_capable: AtomicBool,
    startup_evidence: AtomicBool,
    hold: AtomicBool,
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
}
impl Backend {
    fn observation(
        &self,
        request: &RootfsPinRequest,
        phase: RootfsPinPhase,
        verified: bool,
    ) -> RootfsPinObservation {
        RootfsPinObservation {
            request_sha256: if self.foreign.load(Ordering::SeqCst) {
                "f".repeat(64)
            } else {
                request.fingerprint().unwrap()
            },
            manifest: request.manifest.clone(),
            phase,
            content_verified: verified,
            startup: (phase == RootfsPinPhase::Held
                && self.startup_evidence.load(Ordering::SeqCst))
            .then(|| goldenhoop_runtime::RootfsStartupEvidence {
                request_sha256: request.fingerprint().unwrap(),
                boot_sha256: "b".repeat(64),
                task_ownership: TaskOwnershipInfo {
                    protocol: 1,
                    rooted_cgroup2: true,
                    max_parallel_commands: 4,
                },
            }),
            receipt: serde_json::json!({"synthetic_original_pin":request.version}),
        }
    }
    fn bound_phase(&self, request: &RootfsPinRequest) -> Result<RootfsPinPhase, ApiError> {
        let pins = self.pins.lock().unwrap();
        let (sha, phase) = pins
            .get(&request.version)
            .ok_or_else(|| ApiError::new(ErrorCode::NotFound, "synthetic pin missing"))?;
        if sha != &request.fingerprint()? {
            return Err(ApiError::new(ErrorCode::Conflict, "synthetic pin rebound"));
        }
        Ok(*phase)
    }
}
#[async_trait]
impl RootfsPinOps for Backend {
    fn validate_rootfs_pin(&self, request: &RootfsPinRequest) -> Result<(), ApiError> {
        request.validate_identity()?;
        let defaults = request.defaults.as_ref().ok_or_else(|| {
            ApiError::new(
                ErrorCode::UnsupportedCapability,
                "synthetic legacy content-only pin",
            )
        })?;
        if defaults.resources.pids < 16 {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "synthetic native minimum pids",
            ));
        }
        Ok(())
    }
    async fn pin_rootfs(
        &self,
        request: &RootfsPinRequest,
    ) -> Result<RootfsPinObservation, ApiError> {
        self.validate_rootfs_pin(request)?;
        {
            let mut pins = self.pins.lock().unwrap();
            if let std::collections::hash_map::Entry::Vacant(entry) = pins.entry(request.version) {
                entry.insert((request.fingerprint()?, RootfsPinPhase::Held));
                self.reservations.fetch_add(1, Ordering::SeqCst);
            }
        }
        let phase = self.bound_phase(request)?;
        if phase == RootfsPinPhase::Held {
            let release = self.release.notified();
            tokio::pin!(release);
            release.as_mut().enable();
            self.verifications.fetch_add(1, Ordering::SeqCst);
            if self.hold.load(Ordering::SeqCst) {
                self.entered.notify_one();
                release.await;
            }
        }
        if self.lose_pin.swap(false, Ordering::SeqCst) {
            return Err(uncertain());
        }
        Ok(self.observation(
            request,
            phase,
            phase == RootfsPinPhase::Held && !self.unverified_hold.load(Ordering::SeqCst),
        ))
    }
    async fn inspect_rootfs_pin(
        &self,
        request: &RootfsPinRequest,
    ) -> Result<RootfsPinObservation, ApiError> {
        let phase = self.bound_phase(request)?;
        Ok(self.observation(
            request,
            phase,
            self.inspected_verified.load(Ordering::SeqCst),
        ))
    }
    async fn close_rootfs_pin(
        &self,
        request: &RootfsPinRequest,
    ) -> Result<RootfsPinObservation, ApiError> {
        request.validate_identity()?;
        let sha = request.fingerprint()?;
        {
            let mut pins = self.pins.lock().unwrap();
            if pins
                .get(&request.version)
                .is_some_and(|(existing, _)| existing != &sha)
            {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "synthetic close rebound",
                ));
            }
            pins.insert(request.version, (sha, RootfsPinPhase::Closed));
        }
        self.closes.fetch_add(1, Ordering::SeqCst);
        if self.lose_close.swap(false, Ordering::SeqCst) {
            return Err(uncertain());
        }
        Ok(self.observation(request, RootfsPinPhase::Closed, false))
    }
}

#[async_trait]
impl RootfsRestoreOps for Backend {
    fn validate_rootfs_restore(&self, request: &RootfsRestoreRequest) -> Result<(), ApiError> {
        request.validate_identity()
    }
    async fn restore_rootfs(
        &self,
        _: &RootfsRestoreRequest,
    ) -> Result<RootfsRestoreObservation, ApiError> {
        panic!("template admission must not dispatch a target restoration")
    }
    async fn collect_rootfs_restore(&self, _: &RootfsRestoreRequest) -> Result<(), ApiError> {
        panic!("template admission must not dispatch a target restoration")
    }
}

#[async_trait]
impl RuntimeDriver for Backend {
    fn operations(&self) -> RuntimeOperations<'_> {
        RuntimeOperations {
            rootfs_pins: (!self.pins_offline.load(Ordering::SeqCst)).then_some(self),
            rootfs_restore: Some(self),
            ..RuntimeOperations::default()
        }
    }

    async fn probe(&self) -> RuntimeProfile {
        profile()
    }
    async fn create(&self, _: &Sandbox, _: &CreateSandbox) -> Result<RuntimeHandle, ApiError> {
        panic!("pin publication allocated a VM")
    }
    async fn inspect(&self, _: &RuntimeHandle) -> Result<RuntimeObservation, ApiError> {
        panic!("pin publication reopened a source VM")
    }
    async fn remove(&self, _: &RuntimeHandle) -> Result<(), ApiError> {
        panic!("pin publication removed a VM")
    }
    async fn discover(&self) -> Result<Vec<RuntimeHandle>, ApiError> {
        panic!("pin publication rediscovered another generation")
    }
}
#[async_trait]
impl AgentTransport for Backend {
    async fn rpc(&self, _: &RuntimeHandle, _: &AgentRequest) -> Result<AgentResponse, ApiError> {
        panic!("pin publication granted agent execution authority")
    }
}
#[async_trait]
impl WorkerDriver for Backend {
    async fn profile_snapshot(&self) -> RuntimeProfile {
        let mut value = profile();
        // Host storage support is registered separately from the VM backend.
        value.capabilities.remove(&Capability::Artifacts);
        if self.startup_capable.load(Ordering::SeqCst) {
            value.capabilities.insert(Capability::TemplateStartup);
        }
        value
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
            token: "template-worker-synthetic-token-0123456789".into(),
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
    let directory = tempfile::Builder::new()
        .prefix("gh-template-worker-")
        .tempdir()
        .unwrap();
    let root = directory.path().to_owned();
    let path = root.join("state.db");
    let store = Store::open(&path).await.unwrap();
    let pools = Arc::new(StdMutex::new(vec![store.clone()]));
    let backend = Arc::new(Backend::default());
    let blobs =
        goldenhoop_artifacts::BlobStore::local(&root.join("blobs"), store.installation_id())
            .unwrap();
    let w = worker(store, backend.clone(), blobs);
    let outcome = AssertUnwindSafe(test(w.clone(), backend, path, pools.clone()))
        .catch_unwind()
        .await;
    let opened = std::mem::take(&mut *pools.lock().unwrap());
    for pool in opened {
        pool.close().await;
    }
    drop(w);
    directory.close().unwrap();
    assert!(!root.exists());
    if let Err(error) = outcome {
        std::panic::resume_unwind(error);
    }
}
async fn version(store: &Store) -> StoredTemplateVersion {
    let request = CreateSandbox::new(profile().id, "sha256:synthetic-template-image");
    version_with(store, request).await
}
async fn version_with(store: &Store, request: CreateSandbox) -> StoredTemplateVersion {
    version_with_startup(store, request, None).await
}
async fn version_with_startup(
    store: &Store,
    request: CreateSandbox,
    startup: Option<CommandSpec>,
) -> StoredTemplateVersion {
    let mut ceiling = profile();
    if startup.is_some() {
        ceiling.capabilities.insert(Capability::TemplateStartup);
    }
    let created = store
        .create_sandbox(&ceiling, &request, &Uuid::new_v4().to_string())
        .await
        .unwrap();
    let mut source = store.sandbox(created.sandbox.id).await.unwrap();
    source.sandbox.state = SandboxState::Starting;
    store.observe(source.clone()).await.unwrap();
    source.sandbox.state = SandboxState::Running;
    let handle = RuntimeHandle {
        sandbox_id: source.sandbox.id,
        profile: profile().id,
        backend_ref: format!("original-synthetic-generation-{}", Uuid::new_v4()),
    };
    source.handle = Some(handle.clone());
    store.observe(source.clone()).await.unwrap();
    let capture = store
        .create_snapshot(
            &ceiling,
            source.sandbox.id,
            &CreateSnapshot {
                kind: SnapshotKind::Rootfs,
            },
            &Uuid::new_v4().to_string(),
        )
        .await
        .unwrap()
        .snapshot;
    store
        .begin_snapshot_capture(capture.id, &handle)
        .await
        .unwrap();
    store
        .rootfs_source_released(capture.id, &handle)
        .await
        .unwrap();
    let manifest = SnapshotManifest {
        format_version: 1,
        id: capture.id,
        source_sandbox_id: source.sandbox.id,
        kind: SnapshotKind::Rootfs,
        driver: profile().id,
        architecture: "x86_64".into(),
        image_digest: request.image.clone(),
        objects: std::collections::BTreeMap::from([(
            "disk".into(),
            format!("sha256:{}", "d".repeat(64)),
        )]),
        runtime_version: "synthetic-content-only".into(),
        created_at: capture.created_at,
    };
    store
        .snapshot_capture_ready(
            capture.id,
            &handle,
            &manifest,
            &serde_json::json!({"synthetic_capture":capture.id}),
        )
        .await
        .unwrap();
    let catalog = store
        .create_template("worker-catalog", &Uuid::new_v4().to_string())
        .await
        .unwrap();
    store
        .create_template_version(
            catalog.id,
            capture.id,
            &TemplateDefinition {
                defaults: request,
                startup,
            },
            None,
            &ceiling,
            "version",
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn pending_allocation_and_cancelled_operation_block_native_close_until_original_target_collection_after_reopen()
 {
    checked(|w, backend, path, pools| async move {
        let value = version(&w.store).await;
        w.reconcile_template(value.pin.version).await.unwrap();
        let accepted = w
            .store
            .create_template_allocation(value.pin.template, value.pin.version, &profile(), "target")
            .await
            .unwrap();
        let target = accepted.restoration.request.target.id;
        let retirement = w
            .store
            .retire_template_version(value.pin.version, "retire")
            .await
            .unwrap();
        w.store
            .set_desired(target, DesiredState::Terminated, "cancel")
            .await
            .unwrap();
        assert_eq!(
            w.store
                .operation(accepted.restoration.request.restoration)
                .await
                .unwrap()
                .state,
            OperationState::Cancelled
        );
        w.reconcile_template(value.pin.version).await.unwrap();
        assert_eq!(backend.closes.load(Ordering::SeqCst), 0);
        assert!(
            w.store
                .template_version(value.pin.version)
                .await
                .unwrap()
                .source_reserved
        );
        w.store.close().await;
        let store = Store::open(&path).await.unwrap();
        pools.lock().unwrap().push(store.clone());
        let reopened = worker(store, backend.clone(), w.artifacts.clone());
        reopened
            .reconcile_template(value.pin.version)
            .await
            .unwrap();
        assert_eq!(backend.closes.load(Ordering::SeqCst), 0);
        assert_eq!(
            reopened.store.operation(retirement.id).await.unwrap().state,
            OperationState::Running
        );
        reopened
            .store
            .rootfs_restoration_collected(target)
            .await
            .unwrap(); // synthetic positive native closure
        reopened
            .reconcile_template(value.pin.version)
            .await
            .unwrap();
        assert_eq!(backend.closes.load(Ordering::SeqCst), 1);
        assert_eq!(
            reopened.store.operation(retirement.id).await.unwrap().state,
            OperationState::Succeeded
        );
        assert_eq!(backend.reservations.load(Ordering::SeqCst), 1);
        assert!(
            reopened
                .store
                .template_allocation(target)
                .await
                .unwrap()
                .restoration
                .collected
        );
    })
    .await;
}

#[tokio::test]
async fn lost_pin_reply_reopens_original_version_and_requires_fresh_reverification_without_new_hold()
 {
    checked(|w, backend, path, pools| async move {
        let value = version(&w.store).await;
        backend.lose_pin.store(true, Ordering::SeqCst);
        assert!(w.reconcile_template(value.pin.version).await.is_err());
        assert_eq!(
            w.store
                .template_version(value.pin.version)
                .await
                .unwrap()
                .phase,
            TemplateVersionPhase::Unknown
        );
        assert!(
            w.store
                .delete_snapshot(value.pin.snapshot_id, "blocked")
                .await
                .is_err()
        );
        w.store.close().await;
        let store = Store::open(&path).await.unwrap();
        pools.lock().unwrap().push(store.clone());
        let reopened = worker(store, backend.clone(), w.artifacts.clone());
        reopened
            .reconcile_template(value.pin.version)
            .await
            .unwrap();
        let ready = reopened
            .store
            .template_version(value.pin.version)
            .await
            .unwrap();
        assert_eq!(ready.phase, TemplateVersionPhase::Ready);
        assert_eq!(
            ready.pin.fingerprint().unwrap(),
            value.pin.fingerprint().unwrap()
        );
        assert_eq!(backend.reservations.load(Ordering::SeqCst), 1);
        assert_eq!(backend.verifications.load(Ordering::SeqCst), 2);
    })
    .await;
}

#[tokio::test]
async fn retiring_template_retains_source_when_its_pin_provider_is_no_longer_configured() {
    checked(|w, backend, _, _| async move {
        let value = version(&w.store).await;
        let id = value.pin.version;
        w.reconcile_template(id).await.unwrap();
        w.store.retire_template_version(id, "retire").await.unwrap();
        backend.pins_offline.store(true, Ordering::SeqCst);
        assert_eq!(
            w.reconcile_template(id).await.unwrap_err().code,
            ErrorCode::UnsupportedCapability
        );
        let pending = w.store.template_version(id).await.unwrap();
        assert!(pending.source_reserved);
        assert_eq!(pending.phase, TemplateVersionPhase::Retiring);
        assert_eq!(backend.closes.load(Ordering::SeqCst), 0);

        backend.pins_offline.store(false, Ordering::SeqCst);
        w.reconcile_template(id).await.unwrap();
        let closed = w.store.template_version(id).await.unwrap();
        assert!(!closed.source_reserved);
        assert_eq!(closed.phase, TemplateVersionPhase::Closed);
        assert_eq!(backend.closes.load(Ordering::SeqCst), 1);
    })
    .await;
}

#[tokio::test]
async fn cancellation_before_dispatch_closes_original_key_and_lost_close_reply_keeps_source_reserved()
 {
    checked(|w, backend, _, _| async move {
        let value = version(&w.store).await;
        let op = w
            .store
            .retire_template_version(value.pin.version, "retire")
            .await
            .unwrap();
        backend.lose_close.store(true, Ordering::SeqCst);
        assert!(w.reconcile_template(value.pin.version).await.is_err());
        assert!(
            w.store
                .template_version(value.pin.version)
                .await
                .unwrap()
                .source_reserved
        );
        assert_eq!(
            w.store.operation(op.id).await.unwrap().state,
            OperationState::Running
        );
        w.reconcile_template(value.pin.version).await.unwrap();
        assert_eq!(
            w.store
                .template_version(value.pin.version)
                .await
                .unwrap()
                .phase,
            TemplateVersionPhase::Closed
        );
        assert_eq!(backend.reservations.load(Ordering::SeqCst), 0);
        w.store
            .delete_snapshot(value.pin.snapshot_id, "closed")
            .await
            .unwrap();
    })
    .await;
}

#[tokio::test]
async fn cancel_during_fresh_verification_cannot_publish_a_late_held_reply() {
    checked(|w, backend, _, _| async move {
        let value = version(&w.store).await;
        backend.hold.store(true, Ordering::SeqCst);
        let working = w.clone();
        let id = value.pin.version;
        let task = tokio::spawn(async move { working.reconcile_template(id).await });
        tokio::time::timeout(Duration::from_secs(5), backend.entered.notified())
            .await
            .unwrap();
        w.store
            .retire_template_version(id, "cancel-during-hash")
            .await
            .unwrap();
        backend.release.notify_one();
        task.await.unwrap().unwrap();
        assert_eq!(
            w.store.template_version(id).await.unwrap().phase,
            TemplateVersionPhase::Closed
        );
        assert_eq!(
            w.store
                .template(value.pin.template)
                .await
                .unwrap()
                .current_version,
            None
        );
        assert_eq!(backend.closes.load(Ordering::SeqCst), 1);
    })
    .await;
}

#[tokio::test]
async fn inspected_or_unverified_or_foreign_replies_never_publish_ready_and_explicit_retirement_collects()
 {
    checked(|w, backend, _, _| async move {
        let value = version(&w.store).await;
        backend.unverified_hold.store(true, Ordering::SeqCst);
        assert!(w.reconcile_template(value.pin.version).await.is_err());
        backend.unverified_hold.store(false, Ordering::SeqCst);
        backend.inspected_verified.store(true, Ordering::SeqCst);
        assert!(w.reconcile_template(value.pin.version).await.is_err());
        backend.inspected_verified.store(false, Ordering::SeqCst);
        backend.foreign.store(true, Ordering::SeqCst);
        assert!(w.reconcile_template(value.pin.version).await.is_err());
        assert_eq!(
            w.store
                .template_version(value.pin.version)
                .await
                .unwrap()
                .phase,
            TemplateVersionPhase::Unknown
        );
        backend.foreign.store(false, Ordering::SeqCst);
        w.store
            .retire_template_version(value.pin.version, "retire")
            .await
            .unwrap();
        w.reconcile_template(value.pin.version).await.unwrap();
        assert_eq!(
            w.store
                .template_version(value.pin.version)
                .await
                .unwrap()
                .phase,
            TemplateVersionPhase::Closed
        );
    })
    .await;
}

#[tokio::test]
async fn invalid_native_machine_defaults_fail_before_reservation_and_confirm_original_key_closed() {
    checked(|w, backend, _, _| async move {
        let mut request = CreateSandbox::new(profile().id, "sha256:synthetic-template-image");
        request.resources.pids = 1;
        let value = version_with(&w.store, request).await;
        w.reconcile_template(value.pin.version).await.unwrap();
        let closed = w.store.template_version(value.pin.version).await.unwrap();
        assert_eq!(closed.phase, TemplateVersionPhase::Closed);
        assert!(!closed.source_reserved);
        assert_eq!(
            w.store
                .operation(value.pin.publication)
                .await
                .unwrap()
                .state,
            OperationState::Failed
        );
        assert_eq!(backend.reservations.load(Ordering::SeqCst), 0);
        assert_eq!(backend.closes.load(Ordering::SeqCst), 1);
        assert_eq!(
            backend.bound_phase(&value.pin).unwrap(),
            RootfsPinPhase::Closed
        );
        w.store
            .delete_snapshot(value.pin.snapshot_id, "invalid-collected")
            .await
            .unwrap();
    })
    .await;
}

#[tokio::test]
async fn permanently_closed_original_pin_is_never_reopened_or_published() {
    checked(|w, backend, _, _| async move {
        let value = version(&w.store).await;
        backend.close_rootfs_pin(&value.pin).await.unwrap();
        assert!(
            w.store
                .template_version(value.pin.version)
                .await
                .unwrap()
                .source_reserved
        );
        w.reconcile_template(value.pin.version).await.unwrap();
        assert_eq!(
            w.store
                .template_version(value.pin.version)
                .await
                .unwrap()
                .phase,
            TemplateVersionPhase::Closed
        );
        assert_eq!(
            w.store
                .operation(value.pin.publication)
                .await
                .unwrap()
                .state,
            OperationState::Failed
        );
        assert_eq!(
            w.store
                .template(value.pin.template)
                .await
                .unwrap()
                .current_version,
            None
        );
        assert_eq!(backend.reservations.load(Ordering::SeqCst), 0);
        assert_eq!(backend.verifications.load(Ordering::SeqCst), 0);
    })
    .await;
}

#[tokio::test]
async fn changed_current_before_dispatch_closes_loser_without_creating_a_native_hold() {
    checked(|w, backend, _, _| async move {
        let loser = version(&w.store).await;
        let winner = w
            .store
            .create_template_version(
                loser.pin.template,
                loser.pin.snapshot_id,
                &loser.definition.definition,
                None,
                &profile(),
                "winner",
            )
            .await
            .unwrap();
        w.reconcile_template(winner.pin.version).await.unwrap();
        w.reconcile_template(loser.pin.version).await.unwrap();
        assert_eq!(
            w.store
                .template_version(loser.pin.version)
                .await
                .unwrap()
                .phase,
            TemplateVersionPhase::Closed
        );
        assert_eq!(
            w.store
                .operation(loser.pin.publication)
                .await
                .unwrap()
                .state,
            OperationState::Failed
        );
        assert_eq!(
            w.store
                .template(loser.pin.template)
                .await
                .unwrap()
                .current_version,
            Some(winner.pin.version)
        );
        assert_eq!(backend.reservations.load(Ordering::SeqCst), 1);
        assert_eq!(backend.verifications.load(Ordering::SeqCst), 1);
        assert_eq!(
            backend.bound_phase(&loser.pin).unwrap(),
            RootfsPinPhase::Closed
        );
    })
    .await;
}

async fn wait_verifications(backend: &Backend, expected: usize) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while backend.verifications.load(Ordering::SeqCst) < expected {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn scheduler_bounds_pin_work_and_rotates_uncertain_versions_without_starving_other_work() {
    checked(|w, backend, _, _| async move {
        let mut versions = Vec::new();
        for _ in 0..5 {
            versions.push(version(&w.store).await);
        }
        backend.hold.store(true, Ordering::SeqCst);
        backend.unverified_hold.store(true, Ordering::SeqCst);
        let mut tasks = JoinSet::new();
        let mut offset = 0;
        w.schedule_template_work(&mut tasks, &mut offset)
            .await
            .unwrap();
        wait_verifications(&backend, 2).await;
        assert_eq!(w.template_concurrency.available_permits(), 0);
        assert_eq!(w.snapshot_concurrency.available_permits(), 1);
        assert_eq!(tasks.len(), 2);
        w.schedule_template_work(&mut tasks, &mut offset)
            .await
            .unwrap();
        assert_eq!(tasks.len(), 2);
        backend.hold.store(false, Ordering::SeqCst);
        backend.release.notify_waiters();
        while let Some(result) = tasks.join_next().await {
            result.unwrap();
        }
        for _ in 0..5 {
            w.schedule_template_work(&mut tasks, &mut offset)
                .await
                .unwrap();
            while let Some(result) = tasks.join_next().await {
                result.unwrap();
            }
        }
        assert_eq!(backend.reservations.load(Ordering::SeqCst), versions.len());
        for value in versions {
            assert_eq!(
                w.store
                    .template_version(value.pin.version)
                    .await
                    .unwrap()
                    .phase,
                TemplateVersionPhase::Unknown
            );
            w.store
                .retire_template_version(value.pin.version, "collect")
                .await
                .unwrap();
            w.reconcile_template(value.pin.version).await.unwrap();
        }
        assert_eq!(w.snapshot_concurrency.available_permits(), 1);
        assert_eq!(w.template_concurrency.available_permits(), 2);
    })
    .await;
}
