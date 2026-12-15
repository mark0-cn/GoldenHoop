//! The public worker's runtime boundary. PostgreSQL owns allocation effects;
//! the node route owns guest observations and never replays an RPC.

use std::{
    collections::HashMap,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

use async_trait::async_trait;
use chrono::{TimeDelta, Utc};
use goldenhoop_protocol::{
    AgentReply, AgentRequest, AgentResponse, ApiError, Availability, Capability, CreateSandbox,
    ErrorCode, Isolation, Placement, ResourceLimits, RuntimeProfile, Sandbox,
};
use goldenhoop_runtime::{
    AgentTransport, ManagedVolumeOps, ObservedState, RuntimeDriver, RuntimeHandle,
    RuntimeObservation, RuntimeOperations,
    volumes::{
        ManagedVolumeAction, ManagedVolumeAttachment, ManagedVolumeAttachmentObservation,
        ManagedVolumeLimits, ManagedVolumeObservation, ManagedVolumeRequest,
        managed_volumes_unsupported,
    },
};
use tokio::{
    sync::{Mutex, OnceCell},
    time::{sleep, timeout},
};
use uuid::Uuid;

use crate::Isolation as AllocationIsolation;
use crate::{
    AllocationObservation, AllocationPhase, AllocationReceipt, ControlError, DurablePhase,
    DurableReservation, DurableReservations, JournalError, NativePodBinding, NodeRouter,
    ReservationKey, ReservationRequest, RouteError,
};

pub(crate) mod config;
#[cfg(all(target_arch = "x86_64", feature = "node-firecracker"))]
mod firecracker;
#[cfg(target_arch = "x86_64")]
mod nvidia;
mod volumes;

pub use config::kubernetes_config_uses_firecracker;
#[cfg(all(target_arch = "x86_64", feature = "node-firecracker"))]
pub use firecracker::{KUBERNETES_FIRECRACKER, KubernetesFirecrackerDriver};
#[cfg(target_arch = "x86_64")]
pub use nvidia::{NvidiaCheckReport, NvidiaPublicSandbox};

pub const KUBERNETES_GVISOR: &str = "kubernetes-gvisor";
pub const KUBERNETES_KATA: &str = "kubernetes-kata";
const PUBLIC_GENERATION: u64 = 1;
// A separate, reserved generation lets startup find unfinished private probes
// even if the worker died before it could register the public profile.
const PROBE_GENERATION: u64 = 9_007_199_254_740_991;
const MIB: u64 = 1 << 20;
const POLL: Duration = Duration::from_millis(350);
const HEALTH_FRESHNESS: Duration = Duration::from_secs(2);
const WORK_BATCH: usize = 16;

impl AllocationIsolation {
    fn profile_id(self) -> &'static str {
        match self {
            Self::Gvisor => KUBERNETES_GVISOR,
            Self::Kata => KUBERNETES_KATA,
        }
    }

    fn protocol_isolation(self) -> Isolation {
        match self {
            Self::Gvisor => Isolation::Gvisor,
            Self::Kata => Isolation::Kata,
        }
    }
}

#[derive(PartialEq, Eq)]
enum ActiveAgent {
    Gvisor(Uuid, NativePodBinding),
    #[cfg(target_arch = "x86_64")]
    Kata(Uuid, Box<crate::KataVmBinding>, String),
}

impl ActiveAgent {
    async fn rpc(
        &self,
        router: &NodeRouter,
        receipt: &AllocationReceipt,
        request: &AgentRequest,
    ) -> Result<AgentReply, RouteError> {
        match self {
            Self::Gvisor(uid, _) => router.agent_rpc_bound(receipt, *uid, request).await,
            #[cfg(target_arch = "x86_64")]
            Self::Kata(uid, binding, container) => {
                router
                    .kata_agent_rpc_bound(receipt, *uid, binding, container, request)
                    .await
            }
        }
    }
}

pub struct KubernetesDriver {
    journal: DurableReservations,
    router: NodeRouter,
    isolation: AllocationIsolation,
    image: String,
    pid_limit: u32,
    volumes: Option<volumes::VolumeAccess>,
    nvidia_acceptance_node: Option<String>,
    advertised: OnceCell<RuntimeProfile>,
    ready: Mutex<HashMap<Uuid, (ActiveAgent, Instant)>>,
    expiry_cursor: AtomicUsize,
}

// A probe is never resolved using a public allocation key. Every operation
// rechecks the original canary reservation, pod UID and native binding.
struct Canary<'a>(&'a KubernetesDriver, ReservationKey);
#[async_trait]
impl AgentTransport for Canary<'_> {
    async fn rpc(
        &self,
        handle: &RuntimeHandle,
        request: &AgentRequest,
    ) -> Result<AgentResponse, ApiError> {
        let d = self.0;
        let row = d
            .journal
            .get(self.1)
            .await
            .map_err(journal_error)?
            .ok_or_else(unavailable)?;
        if self.1.generation != PROBE_GENERATION || d.handle(&row)? != *handle {
            return Err(unavailable());
        }
        d.rpc_bound(row, request).await?.into_result()
    }
}

impl KubernetesDriver {
    fn new(
        journal: DurableReservations,
        router: NodeRouter,
        isolation: AllocationIsolation,
        image: String,
        pid_limit: u32,
        volumes: Option<volumes::VolumeAccess>,
        nvidia_acceptance_node: Option<String>,
    ) -> Result<Self, ApiError> {
        let scope = journal.scope();
        if !router.belongs_to(scope) || !(64..=32_768).contains(&pid_limit) {
            return Err(invalid("invalid guarded Kubernetes profile configuration"));
        }
        Ok(Self {
            journal,
            router,
            isolation,
            image,
            pid_limit,
            volumes,
            nvidia_acceptance_node,
            advertised: OnceCell::new(),
            ready: Mutex::new(HashMap::new()),
            expiry_cursor: AtomicUsize::new(0),
        })
    }

    pub fn snapshot(&self) -> RuntimeProfile {
        self.advertised
            .get()
            .cloned()
            .unwrap_or_else(|| self.profile(false, false, false))
    }

    pub async fn recover(&self, id: Uuid) -> Result<Option<RuntimeHandle>, ApiError> {
        self.journal
            .get(public_key(id))
            .await
            .map_err(journal_error)?
            .map(|row| self.handle(&row))
            .transpose()
    }

    pub async fn collect_unopened(&self, id: Uuid) -> Result<(), ApiError> {
        self.advance_collection(public_key(id), None).await
    }

    pub async fn reap_expired(&self) -> Result<Vec<Uuid>, ApiError> {
        let mut keys = self
            .journal
            .pending_supervised(PUBLIC_GENERATION, true, self.isolation)
            .await
            .map_err(journal_error)?;
        keys.extend(
            self.journal
                .pending_supervised(PROBE_GENERATION, true, self.isolation)
                .await
                .map_err(journal_error)?,
        );
        #[cfg(target_arch = "x86_64")]
        if self.isolation == AllocationIsolation::Gvisor {
            keys.extend(
                self.journal
                    .pending_supervised(
                        crate::durable::nvidia::NVIDIA_PROBE_GENERATION,
                        true,
                        self.isolation,
                    )
                    .await
                    .map_err(journal_error)?,
            );
        }
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let start = self.expiry_cursor.fetch_add(WORK_BATCH, Ordering::Relaxed) % keys.len();
        keys.rotate_left(start);
        let mut removed = Vec::new();
        for key in keys.into_iter().take(WORK_BATCH) {
            if self.advance_collection(key, None).await.is_ok()
                && key.generation == PUBLIC_GENERATION
            {
                removed.push(key.sandbox_id);
            }
        }
        Ok(removed)
    }

    fn profile(&self, available: bool, volumes_ready: bool, gpu_ready: bool) -> RuntimeProfile {
        let mut profile = RuntimeProfile {
            id: self.isolation.profile_id().into(),
            placement: Placement::Kubernetes,
            isolation: self.isolation.protocol_isolation(),
            availability: if available {
                Availability::Available
            } else {
                Availability::Unavailable
            },
            capabilities: if available {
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
            max_resources: ResourceLimits {
                cpu_millis: 64_000,
                memory_bytes: 262_144 * MIB,
                pids: self.pid_limit,
            },
            max_ttl_seconds: 86_400,
            reason: (!available)
                .then(|| "original Kubernetes agent readiness and cleanup are unconfirmed".into()),
        };
        if available && self.isolation == AllocationIsolation::Gvisor {
            profile.capabilities.insert(Capability::WarmPool);
            // M6 merge status: physical NVIDIA GPU acceptance is pending.
            // This installation's live probe does not replace signed release evidence.
            if gpu_ready && self.nvidia_acceptance_node.is_some() {
                profile.capabilities.insert(Capability::Gpu);
            }
        }
        if available && volumes_ready {
            profile.capabilities.insert(Capability::ManagedVolumes);
        }
        profile
    }

    pub fn validate_launch_request(&self, request: &CreateSandbox) -> Result<(), ApiError> {
        goldenhoop_core::validate_create(&self.snapshot(), request)?;
        if let Some(count) = request.gpu_count {
            let scope = self.journal.scope();
            if self.isolation != AllocationIsolation::Gvisor || scope.gvisor_nvidia.is_none() {
                return Err(ApiError::new(
                    ErrorCode::UnsupportedCapability,
                    "this Kubernetes profile has no approved NVIDIA device pool",
                ));
            }
            if !scope
                .gvisor_nvidia
                .as_ref()
                .is_some_and(|gpu| gpu.allows(count))
            {
                return Err(ApiError::new(
                    ErrorCode::QuotaExceeded,
                    "GPU count exceeds this installation's maximum",
                ));
            }
        }
        let approved = request.image == self.image
            || (self.isolation == AllocationIsolation::Gvisor
                && request.gpu_count.is_none()
                && self.journal.scope().supervised_image(&request.image));
        if !approved
            || request.resources.pids != self.pid_limit
            || request.resources.cpu_millis < 50
            || request.resources.memory_bytes < 32 * MIB
            || !request.resources.memory_bytes.is_multiple_of(MIB)
        {
            return Err(invalid(
                "Kubernetes requires the pinned image, configured task limit and integral MiB resources",
            ));
        }
        Ok(())
    }

    fn handle(&self, row: &DurableReservation) -> Result<RuntimeHandle, ApiError> {
        if !row.supervised(self.isolation) {
            return Err(unavailable());
        }
        let scope = self.journal.scope();
        Ok(RuntimeHandle {
            sandbox_id: row.key.sandbox_id,
            profile: self.isolation.profile_id().into(),
            backend_ref: format!(
                "pod-allocation/{}/{}/{}/{}",
                scope.installation_id,
                scope.namespace_uid,
                row.key.generation,
                row.submission().map_err(journal_error)?,
            ),
        })
    }

    /// Request a monotonic size increase on the current released Pod. A pending
    /// response must be polled with an empty request until the mount catches up.
    pub async fn workspace_capacity(
        &self,
        handle: &RuntimeHandle,
        desired: Option<u32>,
    ) -> Result<goldenhoop_protocol::WorkspaceCapacity, ApiError> {
        let row = self.require_handle(handle).await?;
        if self.isolation != AllocationIsolation::Gvisor
            || row.phase != DurablePhase::Bound
            || row.stop_requested
            || row.expires_at() <= Utc::now()
        {
            return Err(unavailable());
        }
        let live = self.journal.observe(row.key).await.map_err(journal_error)?;
        let (uid, binding) = active(&live).ok_or_else(unavailable)?;
        let observed = self
            .router
            .workspace_mib(&live.receipt, uid, binding)
            .await
            .map_err(|_| {
                ApiError::new(
                    ErrorCode::UnsupportedCapability,
                    "original node workspace mount is unverified",
                )
            })?;
        let observed = u32::try_from(observed).map_err(|_| unavailable())?;
        let plan = self
            .journal
            .workspace_request(&row, binding, observed, desired)
            .await;
        let (requested_mib, maximum_mib) = plan.map_err(|err| match err {
            JournalError::Control(ControlError::Intent) => ApiError::new(
                ErrorCode::UnsupportedCapability,
                "in-place growth requires Kubernetes 1.37 and an approved workspace within its memory budget",
            ),
            JournalError::Control(ControlError::ConcurrentChange) => ApiError::new(
                ErrorCode::Conflict,
                "another resize is pending; refresh the observed mount first",
            ),
            other => journal_error(other),
        })?;
        Ok(goldenhoop_protocol::WorkspaceCapacity {
            sandbox_id: handle.sandbox_id,
            workspace_mib: observed,
            requested_mib,
            maximum_mib,
        })
    }

    async fn require_handle(&self, handle: &RuntimeHandle) -> Result<DurableReservation, ApiError> {
        let row = self
            .journal
            .get(public_key(handle.sandbox_id))
            .await
            .map_err(journal_error)?
            .ok_or_else(unavailable)?;
        if self.handle(&row)? != *handle {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "Kubernetes handle differs from the original journal identity",
            ));
        }
        Ok(row)
    }

    async fn prepare(&self, request: ReservationRequest) -> Result<DurableReservation, ApiError> {
        let row = match self.isolation {
            AllocationIsolation::Gvisor => self.journal.prepare(request).await,
            AllocationIsolation::Kata => self.journal.prepare_kata(request).await,
        }
        .map_err(journal_error)?;
        if !row.supervised(self.isolation) || row.stop_requested {
            return Err(unavailable());
        }
        self.advance_start(row).await
    }

    async fn advance_start(&self, row: DurableReservation) -> Result<DurableReservation, ApiError> {
        let row = if matches!(
            row.phase,
            DurablePhase::Prepared | DurablePhase::Dispatching
        ) {
            self.journal
                .reconcile(row.key)
                .await
                .map_err(journal_error)?
        } else {
            row
        };
        if row.stop_requested {
            return Err(unavailable());
        }
        Ok(row)
    }

    async fn advance_collection(
        &self,
        key: ReservationKey,
        expected: Option<Uuid>,
    ) -> Result<(), ApiError> {
        let prior = self.journal.get(key).await.map_err(journal_error)?;
        if prior
            .as_ref()
            .is_some_and(|row| !row.supervised(self.isolation))
        {
            return Err(unavailable());
        }
        let prior_submission = prior
            .as_ref()
            .map(DurableReservation::submission)
            .transpose()
            .map_err(journal_error)?;
        if expected.is_some() && prior_submission != expected {
            return Err(unavailable());
        }
        let Some(row) = self
            .journal
            .fence_collection_for(key, Some(self.isolation))
            .await
            .map_err(journal_error)?
        else {
            if prior_submission.is_some() {
                // Loss of an original durable row is not collection.
                return Err(unavailable());
            }
            return Ok(());
        };
        let submission = row.submission().map_err(journal_error)?;
        if !row.supervised(self.isolation)
            || prior_submission.is_some_and(|prior| prior != submission)
        {
            return Err(unavailable());
        }
        let row = self.journal.reconcile(key).await.map_err(journal_error)?;
        if row.submission().map_err(journal_error)? != submission {
            return Err(unavailable());
        }
        if matches!(
            row.phase,
            DurablePhase::Acknowledged | DurablePhase::Withdrawn
        ) {
            self.ready.lock().await.remove(&key.sandbox_id);
            Ok(())
        } else {
            Err(ApiError::new(
                ErrorCode::BackendUnavailable,
                "original Kubernetes workload collection is pending",
            ))
        }
    }

    // A busy node returned before dispatch, so only a read-only ping can be
    // retried here. Check the same lease and native identity again each time.
    async fn responsive(
        &self,
        row: &DurableReservation,
        active: &ActiveAgent,
        receipt: &AllocationReceipt,
    ) -> Result<bool, ApiError> {
        for attempt in 0..3 {
            if attempt > 0 {
                sleep(Duration::from_millis(75 * attempt)).await;
                let current = self
                    .journal
                    .get(row.key)
                    .await
                    .map_err(journal_error)?
                    .ok_or_else(unavailable)?;
                if current.stop_requested
                    || current.expires_at() <= Utc::now()
                    || current.phase != DurablePhase::Bound
                    || current.receipt.as_ref() != Some(receipt)
                {
                    return Ok(false);
                }
                let now = self.journal.observe(row.key).await.map_err(journal_error)?;
                if self.active_agent(&current, &now).as_ref() != Some(active) {
                    return Ok(false);
                }
            }
            match active.rpc(&self.router, receipt, &AgentRequest::Ping).await {
                Ok(AgentReply::Success(AgentResponse::Pong { version })) => {
                    return Ok(version == goldenhoop_protocol::AGENT_WIRE_ID);
                }
                Err(RouteError::Busy) => continue,
                _ => return Ok(false),
            }
        }
        Ok(false)
    }

    async fn observe_row(&self, row: &DurableReservation) -> Result<RuntimeObservation, ApiError> {
        let mut exit_code = None;
        let state = if matches!(
            row.phase,
            DurablePhase::Acknowledged | DurablePhase::Withdrawn
        ) {
            ObservedState::Exited
        } else if row.stop_requested || row.expires_at() <= Utc::now() {
            ObservedState::Unknown
        } else if row.phase != DurablePhase::Bound {
            ObservedState::Starting
        } else {
            let live = self.journal.observe(row.key).await.map_err(journal_error)?;
            if live.pod_object_collected {
                exit_code = live
                    .status
                    .as_ref()
                    .and_then(|s| s.termination.as_ref())
                    .and_then(|r| r.exit.as_ref())
                    .map(|e| i64::from(e.exit_code));
                ObservedState::Exited
            } else if let Some(agent) = self.active_agent(row, &live) {
                let cached = self
                    .ready
                    .lock()
                    .await
                    .get(&row.key.sandbox_id)
                    .is_some_and(|(identity, at)| {
                        identity == &agent && at.elapsed() < HEALTH_FRESHNESS
                    });
                let responding = cached || self.responsive(row, &agent, &live.receipt).await?;
                if responding {
                    if !cached {
                        self.ready
                            .lock()
                            .await
                            .insert(row.key.sandbox_id, (agent, Instant::now()));
                    }
                    ObservedState::Running
                } else {
                    self.read_terminal(&live).await
                }
            } else {
                self.read_terminal(&live).await
            }
        };
        Ok(RuntimeObservation {
            state,
            exit_code,
            oom_killed: None,
            observed_at: Utc::now(),
        })
    }

    async fn read_terminal(&self, live: &AllocationObservation) -> ObservedState {
        let uid = live
            .status
            .as_ref()
            .and_then(|s| s.pod_uid.as_deref())
            .and_then(canonical_uid);
        if let Some(uid) = uid
            && self
                .router
                .supervised_terminal(&live.receipt, uid)
                .await
                .is_ok_and(|terminal| terminal)
        {
            return ObservedState::Exited;
        }
        ObservedState::Starting
    }

    async fn ping(&self, receipt: &AllocationReceipt, uid: Uuid) -> bool {
        matches!(self.router.agent_rpc_bound(receipt, uid, &AgentRequest::Ping).await,
            Ok(AgentReply::Success(AgentResponse::Pong { version })) if version == goldenhoop_protocol::AGENT_WIRE_ID)
    }

    fn active_agent(
        &self,
        row: &DurableReservation,
        live: &AllocationObservation,
    ) -> Option<ActiveAgent> {
        match self.isolation {
            AllocationIsolation::Gvisor => {
                let (uid, native) = active(live)?;
                if row.gpu_count().is_some()
                    && self.nvidia_acceptance_node.as_deref() != Some(native.node_name.as_str())
                {
                    return None;
                }
                Some(ActiveAgent::Gvisor(uid, native.clone()))
            }
            AllocationIsolation::Kata => {
                #[cfg(target_arch = "x86_64")]
                {
                    let (uid, status) = released(live)?;
                    let binding = status.kata_binding.as_ref()?;
                    let container = status.kata_workload_id.as_ref()?;
                    if binding.vm.pod_uid != uid
                        || binding.vm.installation_id != live.receipt.installation_id
                        || binding.vm.namespace_uid != live.receipt.namespace_uid
                        || binding.vm.pod != live.receipt.allocation
                        || status.node_name.as_ref() != Some(&binding.vm.node)
                        || !crate::reservation::native_id(container)
                        || *container == binding.vm.init_container_id
                        || status.kata_collection.is_some()
                        || status.native_binding.is_some()
                        || status.termination.is_some()
                    {
                        return None;
                    }
                    Some(ActiveAgent::Kata(
                        uid,
                        Box::new(binding.clone()),
                        container.clone(),
                    ))
                }
                #[cfg(not(target_arch = "x86_64"))]
                None
            }
        }
    }

    fn host_task_limit(&self) -> Option<u32> {
        (self.isolation == AllocationIsolation::Gvisor).then_some(self.pid_limit)
    }

    async fn collect_probe(&self, key: ReservationKey) -> Result<(), ApiError> {
        let budget = match self.isolation {
            AllocationIsolation::Gvisor => Duration::from_secs(55),
            AllocationIsolation::Kata => Duration::from_secs(100),
        };
        timeout(budget, async {
            loop {
                match self.advance_collection(key, None).await {
                    Ok(()) => return Ok(()),
                    Err(error) if error.retryable => sleep(POLL).await,
                    Err(error) => return Err(error),
                }
            }
        })
        .await
        .map_err(|_| unavailable())?
    }

    async fn run_probe(&self) -> Result<(bool, bool), ApiError> {
        let pending = self
            .journal
            .pending_supervised(PROBE_GENERATION, false, self.isolation)
            .await
            .map_err(journal_error)?;
        // Settle any original canary before a new deployment admits work.
        for key in pending {
            Box::pin(self.collect_probe(key)).await?;
        }
        let key = ReservationKey {
            sandbox_id: Uuid::new_v4(),
            generation: PROBE_GENERATION,
        };
        let budget = match self.isolation {
            AllocationIsolation::Gvisor => Duration::from_secs(50),
            AllocationIsolation::Kata => Duration::from_secs(95),
        };
        let start = timeout(budget, async {
            let mut row = Box::pin(self.prepare(ReservationRequest {
                sandbox_id: key.sandbox_id,
                generation: key.generation,
                expires_at: Utc::now() + TimeDelta::minutes(3),
                image: self.image.clone(),
                cpu_millis: 250,
                memory_mib: 384,
                confirm_native_exit: true,
                supervised_agent: true,
                host_task_limit: self.host_task_limit(),
                volume_mounts: Vec::new(),
                gpu_count: None,
            }))
            .await?;
            loop {
                if row.phase != DurablePhase::Bound {
                    row = Box::pin(self.advance_start(row)).await?;
                }
                match Box::pin(self.observe_row(&row)).await?.state {
                    ObservedState::Running => {
                        let handle = self.handle(&row)?;
                        return Box::pin(goldenhoop_runtime::probe_sessions(
                            &Canary(self, key),
                            &handle,
                        ))
                        .await;
                    }
                    ObservedState::Exited => return Err(unavailable()),
                    _ => sleep(POLL).await,
                }
            }
        })
        .await
        .map_err(|_| unavailable());
        let closed = Box::pin(self.collect_probe(key)).await;
        let support = start??;
        closed?;
        Ok(support)
    }

    async fn launch(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        volume_mounts: Vec<crate::KubernetesVolumeMount>,
    ) -> Result<RuntimeHandle, ApiError> {
        self.validate_launch_request(request)?;
        if sandbox.profile != self.isolation.profile_id()
            || sandbox.image != request.image
            || sandbox.resources != request.resources
            || sandbox.gpu_count != request.gpu_count
        {
            return Err(invalid(
                "Kubernetes sandbox differs from its original request",
            ));
        }
        let memory_mib = u32::try_from(request.resources.memory_bytes / MIB)
            .map_err(|_| invalid("Kubernetes memory limit does not fit"))?;
        let row = Box::pin(self.prepare(ReservationRequest {
            sandbox_id: sandbox.id,
            generation: PUBLIC_GENERATION,
            expires_at: sandbox.expires_at,
            image: request.image.clone(),
            cpu_millis: request.resources.cpu_millis,
            memory_mib,
            confirm_native_exit: true,
            supervised_agent: true,
            host_task_limit: self.host_task_limit(),
            volume_mounts,
            gpu_count: request.gpu_count,
        }))
        .await?;
        self.handle(&row)
    }
}

#[async_trait]
impl ManagedVolumeOps for KubernetesDriver {
    async fn managed_volume_limits(&self) -> Result<ManagedVolumeLimits, ApiError> {
        if !self
            .snapshot()
            .capabilities
            .contains(&Capability::ManagedVolumes)
        {
            return Err(managed_volumes_unsupported());
        }
        Ok(self.volume_access()?.limits)
    }
    async fn managed_volume(
        &self,
        request: &ManagedVolumeRequest,
        action: ManagedVolumeAction,
    ) -> Result<ManagedVolumeObservation, ApiError> {
        self.volume_access()?.advance(request, action).await
    }
    async fn observe_volume_mounts(
        &self,
        handle: &RuntimeHandle,
        attachments: &[ManagedVolumeAttachment],
    ) -> Result<Vec<ManagedVolumeAttachmentObservation>, ApiError> {
        Box::pin(self.observe_managed_mounts(handle, attachments)).await
    }
    async fn collect_volume_mount(
        &self,
        attachment: &ManagedVolumeAttachment,
    ) -> Result<ManagedVolumeAttachmentObservation, ApiError> {
        Box::pin(self.confirm_managed_mount_closed(attachment)).await
    }
}

#[async_trait]
impl RuntimeDriver for KubernetesDriver {
    fn operations(&self) -> RuntimeOperations<'_> {
        RuntimeOperations {
            managed_volumes: self.volumes.is_some().then_some(self),
            ..RuntimeOperations::default()
        }
    }

    async fn probe(&self) -> RuntimeProfile {
        self.advertised
            .get_or_init(|| async {
                let sessions = Box::pin(self.run_probe()).await;
                let available = sessions.is_ok();
                let volumes_ready = available
                    && self.volumes.is_some()
                    && Box::pin(self.run_volume_probe()).await.is_ok();
                #[cfg(target_arch = "x86_64")]
                let gpu_ready = if let Some(node) =
                    self.nvidia_acceptance_node.as_deref().filter(|_| available)
                {
                    Box::pin(self.check_nvidia_hardware(node)).await.is_ok()
                } else {
                    false
                };
                #[cfg(not(target_arch = "x86_64"))]
                let gpu_ready = false;
                let mut profile = self.profile(available, volumes_ready, gpu_ready);
                if let Ok((true, pty)) = sessions {
                    profile.capabilities.insert(Capability::ShellSessions);
                    if pty {
                        profile.capabilities.insert(Capability::Pty);
                    }
                }
                profile
            })
            .await
            .clone()
    }

    async fn create(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
    ) -> Result<RuntimeHandle, ApiError> {
        if !request.volumes.is_empty() {
            return Err(invalid("original managed volume bindings are required"));
        }
        Box::pin(self.launch(sandbox, request, Vec::new())).await
    }

    async fn inspect(&self, handle: &RuntimeHandle) -> Result<RuntimeObservation, ApiError> {
        let row = self.require_handle(handle).await?;
        Box::pin(self.observe_row(&row)).await
    }

    async fn remove(&self, handle: &RuntimeHandle) -> Result<(), ApiError> {
        let row = self.require_handle(handle).await?;
        self.advance_collection(row.key, Some(row.submission().map_err(journal_error)?))
            .await
    }

    async fn discover(&self) -> Result<Vec<RuntimeHandle>, ApiError> {
        let keys = self
            .journal
            .pending_supervised(PUBLIC_GENERATION, false, self.isolation)
            .await
            .map_err(journal_error)?;
        let mut handles = Vec::with_capacity(keys.len());
        for key in keys {
            let original = self
                .journal
                .get(key)
                .await
                .map_err(journal_error)?
                .ok_or_else(unavailable)?;
            handles.push(self.handle(&original)?);
        }
        Ok(handles)
    }
}

#[async_trait]
impl AgentTransport for KubernetesDriver {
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
        let row = self.require_handle(handle).await?;
        self.rpc_bound(row, request).await
    }
}

impl KubernetesDriver {
    async fn rpc_bound(
        &self,
        row: DurableReservation,
        request: &AgentRequest,
    ) -> Result<AgentReply, ApiError> {
        if row.phase != DurablePhase::Bound || row.stop_requested || row.expires_at() <= Utc::now()
        {
            return Err(unavailable());
        }
        let live = self.journal.observe(row.key).await.map_err(journal_error)?;
        let agent = self.active_agent(&row, &live).ok_or_else(unavailable)?;
        agent
            .rpc(&self.router, &live.receipt, request)
            .await
            .map_err(|error| {
                if matches!(error, RouteError::OutputLimit) {
                    ApiError::new(
                        ErrorCode::QuotaExceeded,
                        "Kubernetes agent envelope exceeds its limit",
                    )
                } else {
                    unavailable()
                }
            })
    }
}

fn public_key(sandbox_id: Uuid) -> ReservationKey {
    ReservationKey {
        sandbox_id,
        generation: PUBLIC_GENERATION,
    }
}

fn canonical_uid(value: &str) -> Option<Uuid> {
    Uuid::parse_str(value)
        .ok()
        .filter(|uid| !uid.is_nil() && uid.to_string() == value)
}

fn released(live: &AllocationObservation) -> Option<(Uuid, &crate::AllocationStatus)> {
    let status = live.status.as_ref()?;
    let uid = canonical_uid(status.pod_uid.as_deref()?)?;
    if live.deletion_requested
        || live.pod_object_collected
        || status.phase != AllocationPhase::Released
    {
        return None;
    }
    Some((uid, status))
}

fn active(live: &AllocationObservation) -> Option<(Uuid, &NativePodBinding)> {
    let (uid, status) = released(live)?;
    let native = status
        .native_binding
        .as_ref()
        .filter(|b| b.pod_uid == uid.to_string())?;
    Some((uid, native))
}

fn invalid(message: &'static str) -> ApiError {
    ApiError::new(ErrorCode::InvalidRequest, message)
}

fn unavailable() -> ApiError {
    ApiError::new(
        ErrorCode::BackendUnavailable,
        "original guarded Kubernetes workload is unconfirmed",
    )
}

fn journal_error(error: JournalError) -> ApiError {
    match error {
        JournalError::Conflict | JournalError::ActiveGeneration => ApiError::new(
            ErrorCode::Conflict,
            "Kubernetes allocation identity does not match",
        ),
        // The lease insert aborted the entire allocation before dispatch.
        JournalError::VolumeUnavailable => {
            invalid("original Kubernetes volume already has a holder or is unavailable")
        }
        JournalError::Intent | JournalError::Control(ControlError::Intent) => {
            invalid("invalid Kubernetes allocation intent")
        }
        JournalError::Closed => ApiError::new(
            ErrorCode::InvalidState,
            "Kubernetes allocation was closed before dispatch",
        ),
        _ => unavailable(),
    }
}
