mod artifacts;
mod contexts;
mod credential_probe;
mod credentials;
mod desktop;
mod desktop_network;
mod desktop_policy;
mod driver;
mod executions;
mod file_stream;
mod lifecycle;
pub(crate) mod metrics;
mod network_bootstrap;
mod network_probe;
mod notifications;
#[cfg(all(target_os = "linux", target_arch = "x86_64", feature = "kubernetes"))]
mod placement;
mod pools;
pub use credentials::{CredentialOptions, CredentialProbe, CredentialSetup};
pub use driver::RuntimeSetup;
use driver::WorkerDriver;
pub use network_bootstrap::{NetworkOptions, NetworkSetup};
mod network_policy;
mod networks;
mod restorations;
mod rootfs_restorations;
mod scheduler;
mod sessions;
mod snapshots;
mod template_allocations;
mod template_startup;
mod templates;
mod volumes;

use std::{
    collections::HashMap,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Request, State},
    middleware,
    response::Response,
    routing::post,
};
use chrono::Utc;
use goldenhoop_core::{expired, require_capability, transition};
use goldenhoop_docker::{DockerConfig, DockerDriver, DockerProfile};
use goldenhoop_protocol::*;
use goldenhoop_runtime::*;
use goldenhoop_store::{Store, StoredSandbox, WorkerRegistration};
use tokio::{
    sync::{Mutex, Semaphore, watch},
    task::JoinSet,
};
use tower::limit::ConcurrencyLimitLayer;
use uuid::Uuid;

use crate::{InternalFileCall, InternalSandboxCall, http::*};

pub struct Worker {
    store: Store,
    drivers: HashMap<String, Arc<dyn WorkerDriver>>,
    registration: WorkerRegistration,
    locks: Mutex<HashMap<Uuid, Weak<Mutex<()>>>>,
    wake: tokio::sync::Notify,
    execution_offsets: Mutex<HashMap<Uuid, usize>>,
    cancellations: Mutex<HashMap<Uuid, Instant>>,
    context_closures: Mutex<HashMap<Uuid, Instant>>,
    artifacts: goldenhoop_artifacts::BlobStore,
    artifact_concurrency: Arc<Semaphore>,
    metrics: metrics::WorkerMetrics,
    snapshot_concurrency: Arc<Semaphore>,
    template_concurrency: Arc<Semaphore>,
    network_controller_image: Option<String>,
    network_options: Option<NetworkOptions>,
    credentials: Option<Arc<CredentialSetup>>,
    network_tasks: Mutex<HashMap<Uuid, network_policy::NetworkTask>>,
    #[cfg(all(target_os = "linux", target_arch = "x86_64", feature = "kubernetes"))]
    desktop_placement: Option<goldenhoop_kubernetes::DesktopPlacement>,
    desktop_streams: desktop::DesktopStreams,
}

impl Worker {
    pub async fn new(
        store: Store,
        runtime: RuntimeSetup,
        endpoint: String,
        artifacts: goldenhoop_artifacts::BlobStore,
        network: NetworkSetup,
    ) -> Result<Arc<Self>, ApiError> {
        store.check_worker_ownership().await?;
        let RuntimeSetup {
            agent_image,
            kernel_probe_image,
            allow_runc_development,
            firecracker_config,
            kubernetes_config,
        } = runtime;
        use goldenhoop_store::WorkerRole;
        let compatible = match store.worker_role() {
            WorkerRole::Exclusive => true,
            WorkerRole::Kubernetes => {
                kubernetes_config.is_some() && firecracker_config.is_none() && agent_image.is_none()
            }
            WorkerRole::DesktopNode => {
                firecracker_config.is_some()
                    && kubernetes_config.is_none()
                    && agent_image.is_none()
                    && std::env::var_os("GOLDENHOOP_DESKTOP_PLACEMENT").is_some()
            }
        };
        if !compatible {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "worker role and configured runtime must agree",
            ));
        }
        if agent_image.is_none() && firecracker_config.is_none() && kubernetes_config.is_none() {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "worker requires an explicitly configured runtime",
            ));
        }
        #[cfg(not(all(target_os = "linux", feature = "kubernetes")))]
        if kubernetes_config.is_some() {
            return Err(ApiError::new(
                ErrorCode::UnsupportedCapability,
                "Kubernetes worker requires a Linux build with the kubernetes feature",
            ));
        }
        #[cfg(not(target_os = "linux"))]
        if firecracker_config.is_some() {
            return Err(ApiError::new(
                ErrorCode::UnsupportedCapability,
                "Firecracker requires Linux root with actual KVM",
            ));
        }
        let NetworkSetup {
            controller_image: network_controller_image,
            options: network_options,
            credentials,
        } = network;
        if agent_image.is_none()
            && (network_options.is_some()
                || network_controller_image.is_some()
                || credentials.is_some())
        {
            return Err(ApiError::new(
                ErrorCode::UnsupportedCapability,
                "protected networking requires a configured container runtime",
            ));
        }
        let credentials = credentials.map(Arc::new);
        if let Some(credentials) = &credentials {
            if network_options.is_none() || network_controller_image.is_none() {
                return Err(ApiError::new(
                    ErrorCode::InvalidRequest,
                    "credential broker requires protected network configuration",
                ));
            }
            store.verify_vault_key(&credentials.key).await?;
        }
        if artifacts.installation_id() != store.installation_id() {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "artifact storage installation identity mismatch",
            ));
        }
        store.bind_artifact_backend(artifacts.binding()).await?;
        if let Some(image) = &network_controller_image {
            goldenhoop_docker::DockerControllerProvider::connect(image).await?;
        }
        if let Some(options) = &network_options {
            if network_controller_image.is_none() {
                return Err(ApiError::new(
                    ErrorCode::InvalidRequest,
                    "protected networking requires a pinned controller image",
                ));
            }
            options.validate()?;
            store.bind_network_operator(&options.operator).await?;
        }
        let mut drivers: HashMap<String, Arc<dyn WorkerDriver>> = HashMap::new();
        let mut profiles = Vec::new();
        if let Some(agent_image) = &agent_image {
            for profile in [DockerProfile::Gvisor, DockerProfile::RuncDevelopment] {
                let driver = Arc::new(
                    DockerDriver::connect(DockerConfig {
                        installation_id: store.installation_id(),
                        agent_image: agent_image.clone(),
                        profile,
                        allow_runc_development,
                    })
                    .await?,
                );
                let mut observed = driver.probe().await;
                if observed.availability == Availability::Available
                    && let Some(image) = &kernel_probe_image
                {
                    observed = match driver.probe_code_contexts(image).await {
                        Ok(profile) => profile,
                        Err(error) => {
                            report("kernel_probe_failed", &error);
                            driver.profile_snapshot().await
                        }
                    };
                }
                if observed.availability == Availability::Available {
                    match driver.probe_isolated_sandboxes().await {
                        Ok(()) => {
                            observed.capabilities.insert(Capability::IsolatedSessions);
                        }
                        Err(error) => report("isolated_runtime_probe_failed", &error),
                    }
                }
                profiles.push(observed);
                drivers.insert(profile.id().into(), driver);
            }
        }
        let metrics = metrics::WorkerMetrics::default();
        #[cfg(all(target_os = "linux", target_arch = "x86_64", feature = "kubernetes"))]
        let desktop_placement = if let Some(path) = std::env::var_os("GOLDENHOOP_DESKTOP_PLACEMENT")
        {
            if firecracker_config.is_none() || agent_image.is_some() || kubernetes_config.is_some()
            {
                return Err(ApiError::new(
                    ErrorCode::InvalidRequest,
                    "desktop scheduling requires a dedicated Firecracker worker",
                ));
            }
            Some(
                goldenhoop_kubernetes::DesktopPlacement::connect(
                    std::path::Path::new(&path),
                    store.installation_id(),
                )
                .await?,
            )
        } else {
            None
        };
        #[cfg(not(all(target_os = "linux", target_arch = "x86_64", feature = "kubernetes")))]
        if std::env::var_os("GOLDENHOOP_DESKTOP_PLACEMENT").is_some() {
            return Err(ApiError::new(
                ErrorCode::UnsupportedCapability,
                "desktop scheduling requires a Kubernetes-enabled Linux build",
            ));
        }
        #[cfg(target_os = "linux")]
        if let Some(path) = firecracker_config {
            use goldenhoop_firecracker::lifecycle::{DriverConfig, FirecrackerDriver};
            let unavailable = || {
                ApiError::new(
                    ErrorCode::BackendUnavailable,
                    "native configuration, artifact or installation ownership is unconfirmed",
                )
            };
            let cfg = DriverConfig::read(&path).map_err(|_| unavailable())?;
            if let Some(policy) = &cfg.checkpoints {
                metrics.set_checkpoint_storage(cfg.data_root.clone(), policy.max_bytes);
            }
            if cfg.installation_id != store.installation_id() {
                return Err(ApiError::new(
                    ErrorCode::InvalidRequest,
                    "native runtime installation identity must match the worker store",
                ));
            }
            #[cfg(all(target_arch = "x86_64", feature = "kubernetes"))]
            if desktop_placement.is_some() && cfg.desktop_rootfs_sha256.is_some() {
                metrics.set_desktop(cfg.clone());
            }
            let driver = Arc::new(FirecrackerDriver::connect(cfg).map_err(|_| unavailable())?);
            let observed = driver.probe().await;
            drivers.insert(observed.id.clone(), driver);
            profiles.push(observed);
        }
        #[cfg(all(target_os = "linux", feature = "kubernetes"))]
        if let Some(path) = kubernetes_config {
            let installation = store.installation_id();
            let driver: Arc<dyn WorkerDriver> =
                if goldenhoop_kubernetes::kubernetes_config_uses_firecracker(&path)? {
                    #[cfg(target_arch = "x86_64")]
                    {
                        Arc::new(
                            Box::pin(goldenhoop_kubernetes::KubernetesFirecrackerDriver::connect(
                                &path,
                                installation,
                            ))
                            .await?,
                        )
                    }
                    #[cfg(not(target_arch = "x86_64"))]
                    return Err(ApiError::new(
                        ErrorCode::UnsupportedCapability,
                        "Kubernetes Firecracker requires Linux x86-64",
                    ));
                } else {
                    Arc::new(
                        goldenhoop_kubernetes::KubernetesDriver::connect(&path, installation)
                            .await?,
                    )
                };
            let observed = driver.probe().await;
            drivers.insert(observed.id.clone(), driver);
            profiles.push(observed);
        }
        #[cfg(all(target_os = "linux", feature = "kubernetes"))]
        if drivers.contains_key("kubernetes-gvisor")
            && let Some(images) = crate::qemu::Registry::load(store.installation_id()).await?
        {
            images.set_copy_authority(store.clone())?;
            for managed in [false, true] {
                let driver: Arc<dyn WorkerDriver> =
                    Arc::new(crate::qemu::Driver::new(images.clone(), managed));
                let observed = driver.probe().await;
                drivers.insert(observed.id.clone(), driver);
                profiles.push(observed);
            }
        }
        let artifact_support = match artifacts.probe().await {
            Ok(()) => true,
            Err(error) => {
                report("artifact_storage_probe_failed", &error);
                false
            }
        };
        if artifact_support {
            for profile in &mut profiles {
                if profile.availability == Availability::Available
                    && profile.capabilities.contains(&Capability::Files)
                {
                    profile.capabilities.insert(Capability::Artifacts);
                }
            }
        }
        if network_options.is_some() {
            for profile in &mut profiles {
                if profile.availability == Availability::Available
                    && drivers
                        .get(&profile.id)
                        .is_some_and(|driver| driver.protected_network().is_ok())
                {
                    // Internal candidate only. The public registration remains
                    // unavailable until real application and cleanup succeed.
                    profile.capabilities.insert(Capability::NetworkPolicy);
                    if credentials
                        .as_ref()
                        .is_some_and(|setup| setup.probe.is_some())
                    {
                        profile.capabilities.insert(Capability::SecretInjection);
                    }
                }
            }
        }
        let registration = WorkerRegistration {
            id: Uuid::new_v4(),
            endpoint,
            token: format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple()),
            heartbeat: Utc::now(),
            profiles,
        };
        let mut pending = registration.clone();
        if network_options.is_some() {
            for profile in &mut pending.profiles {
                if !profile.capabilities.contains(&Capability::NetworkPolicy) {
                    continue;
                }
                profile.availability = Availability::Unavailable;
                profile.capabilities.remove(&Capability::NetworkPolicy);
                profile.capabilities.remove(&Capability::SecretInjection);
                profile.reason = Some("protected network availability probe is in progress".into());
            }
        }
        store.register_worker(&pending).await?;
        let mut worker = Arc::new(Self {
            store,
            drivers,
            registration,
            locks: Mutex::new(HashMap::new()),
            wake: tokio::sync::Notify::new(),
            execution_offsets: Mutex::new(HashMap::new()),
            cancellations: Mutex::new(HashMap::new()),
            context_closures: Mutex::new(HashMap::new()),
            artifacts,
            artifact_concurrency: Arc::new(Semaphore::new(2)),
            metrics,
            snapshot_concurrency: Arc::new(Semaphore::new(1)),
            template_concurrency: Arc::new(Semaphore::new(2)),
            network_controller_image,
            network_options,
            credentials,
            network_tasks: Mutex::new(HashMap::new()),
            #[cfg(all(target_os = "linux", target_arch = "x86_64", feature = "kubernetes"))]
            desktop_placement,
            desktop_streams: Default::default(),
        });
        if worker.network_options.is_some() {
            let agent_image = agent_image.ok_or_else(|| {
                ApiError::new(
                    ErrorCode::InvalidRequest,
                    "protected network probe requires the configured container image",
                )
            })?;
            let (stop, receive) = watch::channel(false);
            let store = worker.store.clone();
            let heartbeat = tokio::spawn(network_probe::pending_heartbeat(store, pending, receive));
            let probing = worker.clone();
            let probe = tokio::spawn(async move {
                Box::pin(probing.probe_network_profiles(&agent_image)).await
            });
            let result = probe.await.map_err(|_| {
                ApiError::new(
                    ErrorCode::BackendUnavailable,
                    "network probe task did not settle",
                )
            })?;
            let _ = stop.send(true);
            heartbeat.await.map_err(|_| {
                ApiError::new(
                    ErrorCode::BackendUnavailable,
                    "network probe heartbeat did not settle",
                )
            })??;
            let profiles = result?;
            let owned = Arc::get_mut(&mut worker).ok_or_else(|| {
                ApiError::new(
                    ErrorCode::Internal,
                    "network probe retained worker ownership",
                )
            })?;
            owned.registration.profiles = profiles;
            owned.registration.heartbeat = Utc::now();
            owned.store.register_worker(&owned.registration).await?;
        }
        Ok(worker)
    }

    /// Open a standby's real configuration and journal before it waits for ownership.
    /// Only an elected worker may run workload probes or dispatch operations.
    pub async fn verify_standby(
        path: &std::path::Path,
        installation: Uuid,
    ) -> Result<(), ApiError> {
        #[cfg(all(target_os = "linux", feature = "kubernetes"))]
        {
            if goldenhoop_kubernetes::kubernetes_config_uses_firecracker(path)? {
                #[cfg(target_arch = "x86_64")]
                {
                    Box::pin(goldenhoop_kubernetes::KubernetesFirecrackerDriver::connect(
                        path,
                        installation,
                    ))
                    .await?;
                    return Ok(());
                }
                #[cfg(not(target_arch = "x86_64"))]
                return Err(ApiError::new(
                    ErrorCode::UnsupportedCapability,
                    "Kubernetes Firecracker requires Linux x86-64",
                ));
            }
            goldenhoop_kubernetes::KubernetesDriver::connect(path, installation).await?;
            Ok(())
        }
        #[cfg(not(all(target_os = "linux", feature = "kubernetes")))]
        {
            let _ = (path, installation);
            Err(ApiError::new(
                ErrorCode::UnsupportedCapability,
                "standby requires the Kubernetes runtime build",
            ))
        }
    }

    /// Identify this process incarnation to its co-located API. The worker token
    /// and private endpoint must stay in the registration store.
    pub fn registration_id(&self) -> Uuid {
        self.registration.id
    }

    pub fn router(self: &Arc<Self>) -> Result<Router, ApiError> {
        let auth = BearerAuth::new(&self.registration.token)?;
        Ok(Router::new()
            .route(desktop::PATH, axum::routing::get(desktop::connect))
            .route(
                "/internal/desktop-enroll/{sandbox}/{worker}",
                post(desktop::enroll).layer(DefaultBodyLimit::max(16)),
            )
            .route("/internal/files", post(files))
            .route(
                "/internal/file-chunks/{sandbox}/{id}/{offset}",
                axum::routing::put(file_stream::write)
                    .get(file_stream::read)
                    .layer(DefaultBodyLimit::max(FILE_CHUNK_BYTES)),
            )
            .route("/internal/execution-updates", post(notifications::stream))
            .route("/internal/preview", post(preview))
            .route("/internal/workspace-capacity", post(workspace_capacity))
            .route(
                "/internal/snapshots",
                post(snapshots::create).layer(DefaultBodyLimit::max(8192)),
            )
            .route(
                "/internal/volumes",
                post(volumes::create).layer(DefaultBodyLimit::max(8192)),
            )
            .route(
                "/internal/restorations",
                post(restorations::create).layer(DefaultBodyLimit::max(64 * 1024)),
            )
            .route(
                "/internal/template-allocations",
                post(template_allocations::create).layer(DefaultBodyLimit::max(8192)),
            )
            .route("/internal/diagnostics", post(diagnostics))
            .route("/internal/metrics", post(metrics::read))
            .route(
                "/internal/desktop-capacity",
                post(metrics::desktop_capacity),
            )
            .route("/internal/wake", post(scheduler::wake))
            .route("/internal/artifact-content", post(artifacts::content))
            .fallback(not_found)
            .layer(middleware::from_fn_with_state(
                crate::telemetry::Exporter::new("goldenhoop-worker")?,
                crate::telemetry::record,
            ))
            .layer(DefaultBodyLimit::max(24 * 1024 * 1024))
            .layer(ConcurrencyLimitLayer::new(16))
            .layer(middleware::from_fn_with_state(
                self.clone(),
                check_ownership,
            ))
            .layer(middleware::from_fn_with_state(auth, authenticate))
            .with_state(self.clone()))
    }

    async fn lock(&self, id: Uuid) -> Arc<Mutex<()>> {
        let mut locks = self.locks.lock().await;
        locks.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = locks.get(&id).and_then(Weak::upgrade) {
            return lock;
        }
        let lock = Arc::new(Mutex::new(()));
        locks.insert(id, Arc::downgrade(&lock));
        lock
    }

    pub async fn heartbeat(self: Arc<Self>, mut shutdown: watch::Receiver<bool>) {
        loop {
            let mut registration = self.registration.clone();
            registration.heartbeat = if *shutdown.borrow() {
                Utc::now() - chrono::Duration::seconds(60)
            } else {
                Utc::now()
            };
            if let Err(error) = self.store.register_worker(&registration).await {
                report("heartbeat_failed", &error);
            }
            if *shutdown.borrow() {
                return;
            }
            tokio::select! {result = shutdown.changed()=>{if result.is_err(){return;}},_ = tokio::time::sleep(Duration::from_secs(2))=>{}}
        }
    }

    pub async fn expire(self: Arc<Self>, mut shutdown: watch::Receiver<bool>) {
        loop {
            for driver in self.drivers.values() {
                if let Err(error) = self.store.check_worker_ownership().await {
                    if error.code == ErrorCode::BackendUnavailable {
                        report("worker_ownership_unverified", &error);
                        break;
                    }
                    report("worker_ownership_lost", &error);
                    return;
                }
                match driver.reap_expired().await {
                    Ok(ids) => {
                        for id in ids {
                            println!(
                                "{}",
                                serde_json::json!({"event":"expired_sandbox_removed","sandbox_id":id})
                            );
                        }
                    }
                    Err(error) => report("expiry_scan_failed", &error),
                }
            }
            if *shutdown.borrow() {
                return;
            }
            tokio::select! {result = shutdown.changed()=>{if result.is_err(){return;}},_ = tokio::time::sleep(Duration::from_secs(1))=>{}}
        }
    }

    pub(super) async fn save(
        &self,
        mut stored: StoredSandbox,
        state: SandboxState,
        cleanup: CleanupState,
        reason: Option<String>,
    ) -> Result<StoredSandbox, ApiError> {
        if stored.sandbox.state != state && transition(stored.sandbox.state, state).is_err() {
            if stored.sandbox.state == SandboxState::Pending {
                stored.sandbox.state = SandboxState::Starting;
                self.store.observe(stored.clone()).await?;
            }
            if stored.sandbox.state != SandboxState::Unknown
                && transition(stored.sandbox.state, state).is_err()
            {
                transition(stored.sandbox.state, SandboxState::Unknown)?;
                stored.sandbox.state = SandboxState::Unknown;
                stored.sandbox.cleanup = CleanupState::Unknown;
                self.store.observe(stored.clone()).await?;
            }
        }
        stored.sandbox.state = state;
        stored.sandbox.cleanup = cleanup;
        stored.sandbox.observed_at = Some(Utc::now());
        stored.sandbox.reason = reason;
        let id = stored.sandbox.id;
        self.store.observe(stored).await?;
        self.store.sandbox(id).await
    }
}

async fn check_ownership(
    State(worker): State<Arc<Worker>>,
    request: Request,
    next: middleware::Next,
) -> Result<Response, HttpError> {
    worker.store.check_worker_ownership().await?;
    Ok(next.run(request).await)
}

fn report(event: &str, error: &ApiError) {
    eprintln!("{}", serde_json::json!({"event":event,"error":error}));
}

async fn diagnostics(
    State(worker): State<Arc<Worker>>,
    ApiJson(call): ApiJson<InternalSandboxCall>,
) -> Result<Json<SandboxDiagnostics>, HttpError> {
    let _guard = worker.lock(call.sandbox_id).await.lock_owned().await;
    let stored = worker.store.sandbox(call.sandbox_id).await?;
    worker
        .store
        .authorize_feature(call.sandbox_id, Capability::Diagnostics)
        .await?;
    let profile = worker
        .registration
        .profiles
        .iter()
        .find(|profile| profile.id == stored.sandbox.profile)
        .ok_or_else(|| {
            ApiError::new(
                ErrorCode::UnsupportedCapability,
                "sandbox profile is unavailable",
            )
        })?;
    require_capability(profile, Capability::Diagnostics)?;
    let driver = worker
        .drivers
        .get(&stored.sandbox.profile)
        .map(Arc::as_ref)
        .ok_or_else(|| {
            ApiError::new(
                ErrorCode::BackendUnavailable,
                "worker has no driver for this profile",
            )
        })?;
    let runtime = if let Some(handle) = worker.recovered_handle(&stored, driver).await? {
        worker.require_network_dispatch(call.sandbox_id).await?;
        match driver.diagnostics(&handle).await {
            Ok(sample) => Some(sample),
            Err(error) if error.code == ErrorCode::NotFound => None,
            Err(error) => return Err(error.into()),
        }
    } else {
        None
    };
    Ok(Json(SandboxDiagnostics {
        sandbox: stored.sandbox,
        runtime,
    }))
}

async fn preview(
    State(worker): State<Arc<Worker>>,
    ApiJson(call): ApiJson<InternalFileCall>,
) -> Result<Json<AgentResponse>, HttpError> {
    if !matches!(call.request, AgentRequest::Preview { .. }) {
        return Err(ApiError::new(ErrorCode::Forbidden, "invalid preview operation").into());
    }
    workload_io(worker, call, Capability::Commands).await
}

async fn files(
    State(worker): State<Arc<Worker>>,
    ApiJson(call): ApiJson<InternalFileCall>,
) -> Result<Json<AgentResponse>, HttpError> {
    if !matches!(
        call.request,
        AgentRequest::WriteFile { .. }
            | AgentRequest::Transfer { .. }
            | AgentRequest::ReadFile { .. }
            | AgentRequest::ListFiles { .. }
            | AgentRequest::RemoveFile { .. }
    ) {
        return Err(ApiError::new(
            ErrorCode::Forbidden,
            "private file route rejects other agent methods",
        )
        .into());
    }
    workload_io(worker, call, Capability::Files).await
}

async fn workload_io(
    worker: Arc<Worker>,
    call: InternalFileCall,
    capability: Capability,
) -> Result<Json<AgentResponse>, HttpError> {
    let _guard = worker.lock(call.sandbox_id).await.lock_owned().await;
    let stored = worker.store.sandbox(call.sandbox_id).await?;
    worker
        .store
        .authorize_work(call.sandbox_id, capability)
        .await?;
    if capability == Capability::Commands
        && !matches!(
            stored.sandbox.profile.as_str(),
            "local-runc-dev"
                | "local-gvisor"
                | "kubernetes-gvisor"
                | "kubernetes-kata"
                | qemu::MANAGED
        )
    {
        return Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "preview requires a supported container profile",
        )
        .into());
    }
    let profile = worker
        .registration
        .profiles
        .iter()
        .find(|profile| profile.id == stored.sandbox.profile)
        .ok_or_else(|| {
            ApiError::new(
                ErrorCode::UnsupportedCapability,
                "sandbox profile is unavailable",
            )
        })?;
    require_capability(profile, capability)?;
    let driver = worker
        .drivers
        .get(&stored.sandbox.profile)
        .map(Arc::as_ref)
        .ok_or_else(|| {
            ApiError::new(
                ErrorCode::BackendUnavailable,
                "worker has no driver for this profile",
            )
        })?;
    let handle = stored.handle.ok_or_else(|| {
        ApiError::new(
            ErrorCode::BackendUnavailable,
            "runtime handle is not available",
        )
    })?;
    Ok(Json(worker.rpc(driver, &handle, &call.request).await?))
}

async fn workspace_capacity(
    State(worker): State<Arc<Worker>>,
    ApiJson(call): ApiJson<crate::InternalWorkspaceCall>,
) -> Result<Json<WorkspaceCapacity>, HttpError> {
    let id = call.sandbox_id;
    let _guard = worker.lock(id).await.lock_owned().await;
    worker.store.authorize_work(id, Capability::Files).await?;
    let row = worker.store.sandbox(id).await?;
    let handle = row
        .handle
        .as_ref()
        .filter(|h| h.sandbox_id == id && h.profile == row.sandbox.profile)
        .ok_or_else(|| ApiError::new(ErrorCode::InvalidState, "no active workspace"))?;
    let driver = worker.drivers.get(&row.sandbox.profile).ok_or_else(|| {
        ApiError::new(
            ErrorCode::BackendUnavailable,
            "worker has no matching runtime",
        )
    })?;
    Ok(Json(driver.resize_workspace(handle, call.request).await?))
}
