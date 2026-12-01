//! Public worker adapter for the original scheduled Firecracker boot.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use zeroize::Zeroizing;

use super::{config::*, *};
use crate::{
    FirecrackerNodeRouter, NodeRoute, NodeVmController, NodeVmJournal, NodeVmLaunchRequest,
    NodeVmPhase, NodeVmReservation, NodeVmReservationPhase, NodeVmScope, NodeVmWorkerError,
};

pub const KUBERNETES_FIRECRACKER: &str = "kubernetes-firecracker";
const START_BUDGET: Duration = Duration::from_secs(240);
const COLLECT_BUDGET: Duration = Duration::from_secs(110);
const PROBE_TTL: u64 = 360;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FirecrackerGatewayConfig {
    #[serde(rename = "isolation")]
    _isolation: FirecrackerIsolation,
    scope: PathBuf,
    writer_kubeconfig: PathBuf,
    reader_kubeconfig: PathBuf,
    journal_url_file: PathBuf,
    routes: PathBuf,
    node_ca: PathBuf,
    certificate: PathBuf,
    key: PathBuf,
    image: String,
    max_resources: ResourceLimits,
    max_ttl_seconds: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum FirecrackerIsolation {
    Firecracker,
}

pub struct KubernetesFirecrackerDriver {
    controller: NodeVmController,
    router: FirecrackerNodeRouter,
    installation: Uuid,
    namespace: Uuid,
    image: String,
    max_resources: ResourceLimits,
    max_ttl_seconds: u64,
    advertised: OnceCell<RuntimeProfile>,
    expiry_cursor: AtomicUsize,
}

impl KubernetesFirecrackerDriver {
    pub async fn connect(path: &Path, installation: Uuid) -> Result<Self, ApiError> {
        let config: FirecrackerGatewayConfig = json(path)?;
        let scope: NodeVmScope = json(&config.scope)?;
        if scope.installation != installation
            || config.writer_kubeconfig == config.reader_kubeconfig
            || !config.image.strip_prefix("sha256:").is_some_and(|digest| {
                digest.len() == 64
                    && digest
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            })
            || !valid_resources(&config.max_resources)
            || !(1..=86_400).contains(&config.max_ttl_seconds)
        {
            return Err(config_error());
        }
        let routes: Vec<NodeRoute> = json(&config.routes)?;
        if routes.len() != scope.eligible_nodes.len()
            || !routes
                .iter()
                .all(|route| scope.eligible_nodes.contains_key(&route.node))
        {
            return Err(config_error());
        }
        let (writer, reader) = tokio::try_join!(
            kubeconfig(&config.writer_kubeconfig),
            kubeconfig(&config.reader_kubeconfig),
        )?;
        if writer.cluster_url != reader.cluster_url {
            return Err(invalid(
                "Kubernetes Firecracker writer and reader must use the same API server",
            ));
        }
        let key = Zeroizing::new(bounded(&config.key, PRIVATE_KEY_BYTES)?);
        let journal = NodeVmJournal::new(
            connect_journal(&config.journal_url_file).await?,
            installation,
        )
        .await
        .map_err(|_| journal_unavailable())?;
        let router = FirecrackerNodeRouter::new(
            journal.clone(),
            routes,
            &bounded(&config.node_ca, CONFIG_BYTES)?,
            &bounded(&config.certificate, CONFIG_BYTES)?,
            &key,
        )
        .map_err(|_| config_error())?;
        let namespace = scope.namespace_uid;
        let controller =
            NodeVmController::new(journal, reader, writer, scope).map_err(|_| config_error())?;
        // A change of scope must not orphan any original reservations.
        controller
            .active(PUBLIC_GENERATION, false)
            .await
            .map_err(vm_error)?;
        Ok(Self {
            controller,
            router,
            installation,
            namespace,
            image: config.image,
            max_resources: config.max_resources,
            max_ttl_seconds: config.max_ttl_seconds,
            advertised: OnceCell::new(),
            expiry_cursor: AtomicUsize::new(0),
        })
    }

    pub fn snapshot(&self) -> RuntimeProfile {
        self.advertised
            .get()
            .cloned()
            .unwrap_or_else(|| self.profile(false))
    }

    fn profile(&self, ready: bool) -> RuntimeProfile {
        RuntimeProfile {
            id: KUBERNETES_FIRECRACKER.into(),
            isolation: Isolation::Firecracker,
            placement: Placement::Kubernetes,
            availability: if ready {
                Availability::Available
            } else {
                Availability::Unavailable
            },
            capabilities: if ready {
                [
                    Capability::Commands,
                    Capability::Files,
                    Capability::NetworkIsolation,
                ]
                .into()
            } else {
                Default::default()
            },
            code_languages: Default::default(),
            max_resources: self.max_resources.clone(),
            max_ttl_seconds: self.max_ttl_seconds,
            reason: (!ready).then(|| {
                "original Firecracker guest readiness and collection are unconfirmed".into()
            }),
        }
    }

    fn handle(&self, row: &NodeVmReservation) -> RuntimeHandle {
        RuntimeHandle {
            sandbox_id: row.intent.sandbox,
            profile: KUBERNETES_FIRECRACKER.into(),
            backend_ref: format!(
                "node-vm/{}/{}/{}/{}",
                self.installation, self.namespace, row.intent.generation, row.intent.submission
            ),
        }
    }

    async fn require_handle(&self, handle: &RuntimeHandle) -> Result<NodeVmReservation, ApiError> {
        let row = self
            .controller
            .reservation(handle.sandbox_id)
            .await
            .map_err(vm_error)?;
        if row.intent.generation != PUBLIC_GENERATION || self.handle(&row) != *handle {
            return Err(conflicting_identity());
        }
        Ok(row)
    }

    pub async fn recover(&self, sandbox: Uuid) -> Result<Option<RuntimeHandle>, ApiError> {
        match self.controller.reservation(sandbox).await {
            Ok(row) if row.intent.generation == PUBLIC_GENERATION => Ok(Some(self.handle(&row))),
            Ok(_) => Err(conflicting_identity()),
            Err(NodeVmWorkerError::Missing) => Ok(None),
            Err(error) => Err(vm_error(error)),
        }
    }

    pub async fn collect_unopened(&self, sandbox: Uuid) -> Result<(), ApiError> {
        let Some(row) = self
            .controller
            .fence_unopened(sandbox)
            .await
            .map_err(vm_error)?
        else {
            return Ok(());
        };
        if row.intent.generation != PUBLIC_GENERATION {
            return Err(conflicting_identity());
        }
        self.advance_collection(&row).await
    }

    pub async fn reap_expired(&self) -> Result<Vec<Uuid>, ApiError> {
        let mut rows = self
            .controller
            .active(PUBLIC_GENERATION, true)
            .await
            .map_err(vm_error)?;
        rows.extend(
            self.controller
                .active(PROBE_GENERATION, true)
                .await
                .map_err(vm_error)?,
        );
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        let start = self.expiry_cursor.fetch_add(WORK_BATCH, Ordering::Relaxed) % rows.len();
        rows.rotate_left(start);
        let mut collected = Vec::new();
        for row in rows.into_iter().take(WORK_BATCH) {
            if self.advance_collection(&row).await.is_ok()
                && row.intent.generation == PUBLIC_GENERATION
            {
                collected.push(row.intent.sandbox);
            }
        }
        Ok(collected)
    }

    async fn advance_collection(&self, original: &NodeVmReservation) -> Result<(), ApiError> {
        let sandbox = original.intent.sandbox;
        let stopped = self
            .controller
            .request_stop(sandbox)
            .await
            .map_err(vm_error)?;
        same_reservation(original, &stopped)?;
        let mut current = self.controller.reconcile(sandbox).await.map_err(vm_error)?;
        same_reservation(original, &current.reservation)?;
        if current
            .boot
            .as_ref()
            .is_some_and(|boot| boot.phase == NodeVmPhase::Collecting)
        {
            // No Kubernetes finalizer is released on a transport acknowledgement.
            self.router.collect(sandbox).await.map_err(route_error)?;
            current = self.controller.reconcile(sandbox).await.map_err(vm_error)?;
        }
        same_reservation(original, &current.reservation)?;
        if closed(&current.reservation) {
            Ok(())
        } else {
            Err(unconfirmed())
        }
    }

    async fn observe(&self, original: &NodeVmReservation) -> Result<RuntimeObservation, ApiError> {
        let sandbox = original.intent.sandbox;
        let current = self.controller.reconcile(sandbox).await.map_err(vm_error)?;
        same_reservation(original, &current.reservation)?;
        let state = if closed(&current.reservation) {
            ObservedState::Exited
        } else if current.reservation.stop_requested
            || current.reservation.intent.expires_at <= Utc::now()
        {
            ObservedState::Unknown
        } else if let Some(boot) = current.boot {
            match boot.phase {
                NodeVmPhase::Placed | NodeVmPhase::Starting => {
                    self.router.start(sandbox).await.map_err(route_error)?;
                    return self.router.inspect(sandbox).await.map_err(route_error);
                }
                NodeVmPhase::Ready => {
                    return self.router.inspect(sandbox).await.map_err(route_error);
                }
                NodeVmPhase::Collecting | NodeVmPhase::Closed => ObservedState::Unknown,
            }
        } else {
            ObservedState::Starting
        };
        Ok(RuntimeObservation {
            state,
            exit_code: None,
            oom_killed: None,
            observed_at: Utc::now(),
        })
    }

    async fn finish_probe(&self, row: &NodeVmReservation) -> Result<(), ApiError> {
        timeout(COLLECT_BUDGET, async {
            loop {
                match self.advance_collection(row).await {
                    Ok(()) => return Ok(()),
                    Err(error) if error.retryable => sleep(POLL).await,
                    Err(error) => return Err(error),
                }
            }
        })
        .await
        .map_err(|_| unconfirmed())?
    }

    async fn run_probe(&self) -> Result<(), ApiError> {
        for row in self
            .controller
            .active(PROBE_GENERATION, false)
            .await
            .map_err(vm_error)?
        {
            Box::pin(self.finish_probe(&row)).await?;
        }
        let created_at = Utc::now();
        let request = NodeVmLaunchRequest {
            sandbox: Uuid::new_v4(),
            generation: PROBE_GENERATION,
            created_at,
            expires_at: created_at + TimeDelta::seconds(self.max_ttl_seconds.min(PROBE_TTL) as i64),
            image: self.image.clone(),
            resources: ResourceLimits {
                cpu_millis: self.max_resources.cpu_millis.min(1000),
                memory_bytes: self.max_resources.memory_bytes.min(384 * MIB),
                pids: self.max_resources.pids.min(256),
            },
        };
        let row = self.controller.prepare(&request).await.map_err(vm_error)?;
        let ready = timeout(START_BUDGET, async {
            loop {
                match self.observe(&row).await?.state {
                    ObservedState::Running => break,
                    ObservedState::Starting => sleep(POLL).await,
                    _ => return Err(unconfirmed()),
                }
            }
            match self
                .router
                .rpc(row.intent.sandbox, &AgentRequest::Ping)
                .await
            {
                Ok(AgentReply::Success(AgentResponse::Pong { version }))
                    if version == goldenhoop_protocol::AGENT_WIRE_ID =>
                {
                    Ok(())
                }
                _ => Err(unconfirmed()),
            }
        })
        .await
        .map_err(|_| unconfirmed());
        let collected = Box::pin(self.finish_probe(&row)).await;
        ready??;
        collected
    }
}

#[async_trait]
impl RuntimeDriver for KubernetesFirecrackerDriver {
    async fn probe(&self) -> RuntimeProfile {
        self.advertised
            .get_or_init(|| async {
                let probe = Box::pin(self.run_probe()).await;
                if let Err(error) = &probe {
                    eprintln!(
                        "{}",
                        serde_json::json!({
                            "event": "kubernetes_firecracker_probe_failed",
                            "code": error.code,
                            "message": error.message,
                        })
                    );
                }
                self.profile(probe.is_ok())
            })
            .await
            .clone()
    }

    async fn create(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
    ) -> Result<RuntimeHandle, ApiError> {
        goldenhoop_core::validate_create(&self.snapshot(), request)?;
        if sandbox.profile != KUBERNETES_FIRECRACKER
            || sandbox.image != request.image
            || request.image != self.image
            || sandbox.resources != request.resources
            || sandbox.gpu_count != request.gpu_count
            || !valid_resources(&request.resources)
            || (sandbox.expires_at - sandbox.created_at).to_std().ok()
                != Some(Duration::from_secs(request.ttl_seconds))
        {
            return Err(invalid(
                "Kubernetes Firecracker requires its pinned image, original expiry and integral MiB resources",
            ));
        }
        let row = self
            .controller
            .prepare(&NodeVmLaunchRequest {
                sandbox: sandbox.id,
                generation: PUBLIC_GENERATION,
                created_at: sandbox.created_at,
                expires_at: sandbox.expires_at,
                image: sandbox.image.clone(),
                resources: sandbox.resources.clone(),
            })
            .await
            .map_err(vm_error)?;
        Ok(self.handle(&row))
    }

    async fn inspect(&self, handle: &RuntimeHandle) -> Result<RuntimeObservation, ApiError> {
        let original = self.require_handle(handle).await?;
        self.observe(&original).await
    }

    async fn remove(&self, handle: &RuntimeHandle) -> Result<(), ApiError> {
        let original = self.require_handle(handle).await?;
        self.advance_collection(&original).await
    }

    async fn discover(&self) -> Result<Vec<RuntimeHandle>, ApiError> {
        Ok(self
            .controller
            .active(PUBLIC_GENERATION, false)
            .await
            .map_err(vm_error)?
            .iter()
            .map(|row| self.handle(row))
            .collect())
    }
}

#[async_trait]
impl AgentTransport for KubernetesFirecrackerDriver {
    async fn rpc(
        &self,
        handle: &RuntimeHandle,
        request: &AgentRequest,
    ) -> Result<AgentResponse, ApiError> {
        self.rpc_reply(handle, request).await?.into_result()
    }

    async fn rpc_reply(
        &self,
        handle: &RuntimeHandle,
        request: &AgentRequest,
    ) -> Result<AgentReply, ApiError> {
        let original = self.require_handle(handle).await?;
        if original.phase != NodeVmReservationPhase::Recorded
            || original.stop_requested
            || original.intent.expires_at <= Utc::now()
        {
            return Err(unconfirmed());
        }
        self.router
            .rpc(handle.sandbox_id, request)
            .await
            .map_err(route_error)
    }
}

fn valid_resources(resources: &ResourceLimits) -> bool {
    (1..=8000).contains(&resources.cpu_millis)
        && (128 * MIB..=16_384 * MIB).contains(&resources.memory_bytes)
        && resources.memory_bytes.is_multiple_of(MIB)
        && (16..=65535).contains(&resources.pids)
}

fn closed(row: &NodeVmReservation) -> bool {
    matches!(
        row.phase,
        NodeVmReservationPhase::Withdrawn | NodeVmReservationPhase::Released
    )
}

fn same_reservation(
    original: &NodeVmReservation,
    observed: &NodeVmReservation,
) -> Result<(), ApiError> {
    if original.intent != observed.intent
        || original.request != observed.request
        || original
            .pod_uid
            .is_some_and(|uid| observed.pod_uid != Some(uid))
    {
        return Err(conflicting_identity());
    }
    Ok(())
}

fn unconfirmed() -> ApiError {
    ApiError::new(
        ErrorCode::BackendUnavailable,
        "original Kubernetes Firecracker workload is unconfirmed",
    )
}

fn conflicting_identity() -> ApiError {
    ApiError::new(
        ErrorCode::Conflict,
        "Kubernetes Firecracker reservation identity does not match",
    )
}

fn vm_error(error: NodeVmWorkerError) -> ApiError {
    match error {
        NodeVmWorkerError::Conflict => conflicting_identity(),
        NodeVmWorkerError::Intent => {
            invalid("invalid Kubernetes Firecracker reservation parameters")
        }
        _ => unconfirmed(),
    }
}

fn route_error(error: RouteError) -> ApiError {
    if matches!(error, RouteError::OutputLimit) {
        ApiError::new(
            ErrorCode::QuotaExceeded,
            "Kubernetes Firecracker agent envelope exceeds its limit",
        )
    } else {
        unconfirmed()
    }
}
