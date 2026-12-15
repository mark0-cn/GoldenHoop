use std::{
    convert::Infallible,
    future::Future,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
};

use chrono::{TimeDelta, Utc};
use goldenhoop_protocol::AgentRequest;
use tokio::{net::TcpListener, sync::Semaphore};
use tokio_stream::wrappers::TcpListenerStream;
use tonic::{
    Response, Status,
    body::Body,
    codegen::{BoxFuture, Service, http},
    server::{Grpc, NamedService, UnaryService},
    transport::{Certificate, Identity, Server, ServerTlsConfig},
};

use super::agent::{AGENT_ENVELOPE, AGENT_METHOD, AGENT_STREAM_BUDGET, AgentAnswer, AgentCall};
#[cfg(target_arch = "x86_64")]
use super::kata::{
    KATA_FRAME, KATA_METHOD, KataAnswer, KataCall, KataNodeConfiguration, KataReceipt,
};
use super::*;
use crate::{
    cri::{AGENT_FRAME_LIMIT, Cri, consume_agent_stream},
    node_exec::execute_original,
    reservation::native_id,
};

mod agent_slots;
const CONCURRENCY: usize = 8;

/// The trusted worker owns one node identity, one installation and one CRI
/// socket. Neither the request nor the workload can supply these settings.
#[derive(Clone)]
pub struct NodeWorker(Arc<WorkerConfig>);

struct WorkerConfig {
    reader: Reconciler,
    node: String,
    socket: PathBuf,
    controller_pins: BTreeSet<[u8; 32]>,
    active: Semaphore,
    active_agents: agent_slots::Slots,
    #[cfg(target_arch = "x86_64")]
    kata: Option<KataNodeConfiguration>,
    #[cfg(target_arch = "x86_64")]
    certificate_sha256: std::sync::OnceLock<[u8; 32]>,
}

impl NodeWorker {
    pub fn new(
        reader: Reconciler,
        node: String,
        socket: PathBuf,
        controller_certificate_sha256: &[String],
    ) -> Result<Self, RouteError> {
        if !dns_name(&node)
            || !socket.is_absolute()
            || controller_certificate_sha256.is_empty()
            || controller_certificate_sha256.len() > 8
        {
            return Err(RouteError::Configuration);
        }
        let controller_pins = controller_certificate_sha256
            .iter()
            .map(|pin| fingerprint(pin))
            .collect::<Result<BTreeSet<_>, _>>()?;
        Ok(Self(Arc::new(WorkerConfig {
            reader,
            node,
            socket,
            controller_pins,
            active: Semaphore::new(CONCURRENCY),
            active_agents: agent_slots::Slots::new(),
            #[cfg(target_arch = "x86_64")]
            kata: None,
            #[cfg(target_arch = "x86_64")]
            certificate_sha256: std::sync::OnceLock::new(),
        })))
    }

    /// Enable the private Kata operations with node-owned installation paths.
    #[cfg(target_arch = "x86_64")]
    pub fn with_kata(mut self, policy: KataNodeConfiguration) -> Result<Self, RouteError> {
        let config = Arc::get_mut(&mut self.0).ok_or(RouteError::Configuration)?;
        if config.reader.scope.kata_detached.is_none()
            || !policy.qemu_binary.is_absolute()
            || !policy.shim_binary.is_absolute()
            || !policy.guest_image.is_absolute()
            || policy
                .qemu_binary
                .file_name()
                .and_then(|value| value.to_str())
                != Some("qemu-system-x86_64")
            || policy
                .shim_binary
                .file_name()
                .and_then(|value| value.to_str())
                != Some("containerd-shim-kata-v2")
            || config.kata.is_some()
        {
            return Err(RouteError::Configuration);
        }
        config.kata = Some(policy);
        Ok(self)
    }

    pub async fn serve(
        self,
        listener: TcpListener,
        controller_ca_pem: &[u8],
        node_certificate_pem: &[u8],
        node_key_pem: &[u8],
        stop: impl Future<Output = ()>,
    ) -> Result<(), tonic::transport::Error> {
        #[cfg(target_arch = "x86_64")]
        if let Ok(certificate) = CertificateDer::from_pem_slice(node_certificate_pem) {
            let _ = self.0.certificate_sha256.set(thumbprint(&certificate));
        }
        // Tonic's TLS listener uses the process provider. Select ring when the
        // binary has not already selected one, including workspace builds
        // where another crate also enables the AWS-LC feature.
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        }
        Server::builder()
            .tls_config(
                ServerTlsConfig::new()
                    .identity(Identity::from_pem(node_certificate_pem, node_key_pem))
                    .client_ca_root(Certificate::from_pem(controller_ca_pem))
                    .timeout(CONNECT_BUDGET),
            )?
            .max_concurrent_streams(Some(CONCURRENCY as u32))
            .add_service(Rpc(self))
            .serve_with_incoming_shutdown(TcpListenerStream::new(listener), stop)
            .await
    }

    fn controller_allowed<T>(&self, request: &Request<T>) -> bool {
        request
            .peer_certs()
            .and_then(|chain| chain.first().map(thumbprint))
            .is_some_and(|pin| self.0.controller_pins.contains(&pin))
    }

    fn matches_scope(
        &self,
        node: &str,
        installation: &str,
        namespace: &str,
        namespace_uid: &str,
    ) -> bool {
        let scope = &self.0.reader.scope;
        node == self.0.node
            && installation == scope.installation_id.to_string()
            && namespace == scope.namespace
            && namespace_uid == scope.namespace_uid
    }

    #[cfg(target_arch = "x86_64")]
    async fn kata(&self, request: Request<KataCall>) -> Result<Response<KataAnswer>, Status> {
        use crate::kata::{
            KataQemuWorkload, authorize_kata_start_routed, confirm_kata_collection_on_node,
            confirm_kata_started, prepare_kata_start_on_node,
        };
        use crate::reservation::KataNodeKey;

        if !self.controller_allowed(&request) {
            return Err(Status::permission_denied(
                "unregistered controller identity",
            ));
        }
        let input = request.into_inner();
        if !self.matches_scope(
            &input.node,
            &input.installation_id,
            &input.namespace,
            &input.namespace_uid,
        ) {
            return Err(Status::permission_denied(
                "unexpected request scope or node",
            ));
        }
        let step = KataStep::try_from(input.step)
            .map_err(|_| Status::invalid_argument("unknown Kata step"))?;
        let pod_uid = workload_uid(&input.pod_uid)
            .ok_or_else(|| Status::invalid_argument("invalid Kata Pod UID"))?;
        if workload_uid(&input.request_id).is_none()
            || workload_uid(&input.allocation_uid).is_none()
            || input.version.is_empty()
            || input.version.len() > 128
            || input.allocation.len() != 36
            || !(1..=9_007_199_254_740_991).contains(&input.generation)
        {
            return Err(Status::invalid_argument("invalid Kata allocation identity"));
        }
        let config = &self.0;
        let policy = config
            .kata
            .as_ref()
            .ok_or_else(|| Status::failed_precondition("Kata route not configured"))?;
        let profile = config
            .reader
            .scope
            .kata_detached
            .as_ref()
            .ok_or_else(|| Status::failed_precondition("Kata profile not configured"))?;
        let _slot = config
            .active
            .try_acquire()
            .map_err(|_| Status::resource_exhausted("node request limit in use"))?;
        let key = KataNodeKey {
            allocation: input.allocation,
            allocation_uid: input.allocation_uid,
            version: input.version,
            generation: input.generation,
            pod_uid,
            node: input.node,
        };
        let denied =
            || Status::failed_precondition("original Kata allocation or runtime unverified");
        let allocation = config
            .reader
            .kata_node_target(&key, step)
            .await
            .map_err(|_| denied())?;
        let binding = allocation
            .status
            .as_ref()
            .and_then(|status| status.kata_binding.as_ref());
        let target = KataQemuWorkload {
            node: config.node.clone(),
            pod: key.allocation.clone(),
            pod_uid,
            runtime_class: allocation.spec.runtime_class,
            qemu_binary: policy.qemu_binary.clone(),
            shim_binary: policy.shim_binary.clone(),
        };
        let receipt = match step {
            KataStep::Prepare => {
                let prepared = prepare_kata_start_on_node(
                    &config.reader,
                    &config.socket,
                    target,
                    &profile.guard_image,
                    &policy.guest_image,
                )
                .await
                .map_err(|_| denied())?;
                KataReceipt::Prepared(Box::new(prepared.witness.ok_or_else(denied)?))
            }
            KataStep::Authorize => {
                let proof = &binding.ok_or_else(denied)?.vm;
                authorize_kata_start_routed(
                    &config.reader,
                    &config.socket,
                    target,
                    &profile.guard_image,
                    &policy.guest_image,
                    proof,
                    &key,
                )
                .await
                .map_err(|_| Status::unknown("Kata startup authorization unconfirmed"))?;
                KataReceipt::Authorized
            }
            KataStep::Started => {
                let proof = &binding.ok_or_else(denied)?.vm;
                let started = confirm_kata_started(&config.reader, &config.socket, target, proof)
                    .await
                    .map_err(|_| denied())?;
                config
                    .reader
                    .kata_node_target(&key, step)
                    .await
                    .map_err(|_| denied())?;
                KataReceipt::Started(started)
            }
            KataStep::Collect => {
                let proof = &binding.ok_or_else(denied)?.vm;
                confirm_kata_collection_on_node(&config.reader, &config.socket, target, proof)
                    .await
                    .map_err(|_| denied())?;
                config
                    .reader
                    .kata_node_target(&key, step)
                    .await
                    .map_err(|_| denied())?;
                KataReceipt::Collected
            }
        };
        let receipt = serde_json::to_vec(&receipt)
            .map_err(|_| Status::unknown("invalid Kata node receipt"))?;
        Ok(Response::new(KataAnswer {
            request_id: input.request_id,
            allocation_uid: key.allocation_uid,
            pod_uid: input.pod_uid,
            version: key.version,
            generation: key.generation,
            node: key.node,
            receipt,
        }))
    }

    async fn observe(
        &self,
        request: Request<ObserveRequest>,
    ) -> Result<Response<ObserveResponse>, Status> {
        if !self.controller_allowed(&request) {
            return Err(Status::permission_denied(
                "unregistered controller identity",
            ));
        }
        let input = request.into_inner();
        if !self.matches_scope(
            &input.node,
            &input.installation_id,
            &input.namespace,
            &input.namespace_uid,
        ) {
            return Err(Status::permission_denied(
                "unexpected request scope or node",
            ));
        }
        let pod_uid = workload_uid(&input.pod_uid)
            .ok_or_else(|| Status::invalid_argument("invalid workload identity"))?;
        if !Uuid::parse_str(&input.request_id).is_ok_and(|id| !id.is_nil()) {
            return Err(Status::invalid_argument("invalid request identity"));
        }
        if input.want_volume_closure && input.exit.is_some() {
            return Err(Status::invalid_argument(
                "two observation modes were specified",
            ));
        }
        let config = &self.0;
        let _slot = config
            .active
            .try_acquire()
            .map_err(|_| Status::resource_exhausted("node request limit in use"))?;
        let target = timeout(
            PLACEMENT_BUDGET,
            config
                .reader
                .inventory_target(&input.allocation, pod_uid, input.want_volume_closure),
        )
        .await
        .map_err(|_| Status::deadline_exceeded("original placement unconfirmed"))?
        .map_err(|_| Status::failed_precondition("original placement unverified"))?;
        if target.allocation_uid != input.allocation_uid || target.node != config.node {
            return Err(Status::failed_precondition("original placement changed"));
        }
        if input.want_volume_closure {
            let original = async {
                let scope = config
                    .reader
                    .scope
                    .managed_volumes
                    .as_ref()
                    .ok_or(NodeExecError::Unconfirmed)?;
                let before = runtime_identity(&config.socket).await?;
                if target
                    .binding
                    .as_ref()
                    .is_some_and(|b| b.runtime_id != before)
                {
                    return Err(NodeExecError::RuntimeIdentity);
                }
                let mut cri = Cri::connect(&config.socket).await?;
                if !cri.terminal_inventory(&target).await? {
                    return Err(NodeExecError::Unconfirmed);
                }
                crate::volume::node::verify(
                    pod_uid,
                    &target.volume_mounts,
                    &scope.provisioner,
                    true,
                )?;
                if runtime_identity(&config.socket).await? != before {
                    return Err(NodeExecError::RuntimeIdentity);
                }
                Ok(())
            };
            original
                .await
                .map_err(|_| Status::unavailable("original CSI unmount unconfirmed"))?;
            return Ok(Response::new(ObserveResponse {
                request_id: input.request_id,
                allocation_uid: target.allocation_uid,
                pod_uid: target.pod_uid.to_string(),
                node: target.node,
                sample: None,
                confirmed_exit: None,
                bound_runtime: None,
                volume_mounts_closed: true,
            }));
        }
        if let Some(query) = input.exit {
            if query.bind_running {
                let (version, live) = target
                    .running
                    .as_ref()
                    .filter(|(version, live)| {
                        *version == query.pod_version && live.container_id == query.container_id
                    })
                    .ok_or_else(|| Status::failed_precondition("original live state changed"))?;
                if target.binding.is_some() && target.volume_mounts.is_empty() {
                    return Err(Status::failed_precondition(
                        "the original live state is already bound",
                    ));
                }
                let bound_runtime = async {
                    let before = runtime_identity(&config.socket).await?;
                    if target.binding.as_ref().is_some_and(|original| {
                        original.runtime_id != before
                            || !original.matches(&live.pod_uid, &target.node, &live.container_id)
                    }) {
                        return Err(NodeExecError::RuntimeIdentity);
                    }
                    let mut cri = Cri::connect(&config.socket).await?;
                    if target.volume_mounts.is_empty() {
                        cri.check_target(live).await?;
                    } else {
                        cri.check_volume_mounts(live, &target.volume_mounts).await?;
                        let scope = config
                            .reader
                            .scope
                            .managed_volumes
                            .as_ref()
                            .ok_or(NodeExecError::Unconfirmed)?;
                        crate::volume::node::verify(
                            pod_uid,
                            &target.volume_mounts,
                            &scope.provisioner,
                            false,
                        )?;
                    }
                    if runtime_identity(&config.socket).await? != before {
                        return Err(NodeExecError::RuntimeIdentity);
                    }
                    Ok(BoundRuntime {
                        pod_version: version.clone(),
                        container_id: live.container_id.clone(),
                        runtime_id: before,
                        volume_mounts_verified: !target.volume_mounts.is_empty(),
                    })
                }
                .await
                .map_err(|_| Status::unavailable("original live state unconfirmed"))?;
                return Ok(Response::new(ObserveResponse {
                    request_id: input.request_id,
                    allocation_uid: target.allocation_uid,
                    pod_uid: target.pod_uid.to_string(),
                    node: target.node,
                    sample: None,
                    confirmed_exit: None,
                    bound_runtime: Some(bound_runtime),
                    volume_mounts_closed: false,
                }));
            }
            let (version, exit) = target
                .terminating
                .as_ref()
                .filter(|(version, exit)| {
                    *version == query.pod_version && exit.container_id == query.container_id
                })
                .ok_or_else(|| Status::failed_precondition("original terminal state changed"))?;
            let verified_runtime = async {
                let mut cri = Cri::connect(&config.socket).await?;
                if let Some(bound) = target.binding.as_ref() {
                    let uid = target.pod_uid.to_string();
                    let before = runtime_identity(&config.socket).await?;
                    if !bound.matches(&uid, &target.node, &exit.container_id)
                        || before != bound.runtime_id
                        || !cri.terminal_inventory(&target).await?
                        || runtime_identity(&config.socket).await? != before
                    {
                        return Err(NodeExecError::Unconfirmed);
                    }
                    Ok(Some(before))
                } else {
                    cri.confirm_exit(&target, exit).await?;
                    Ok(None)
                }
            }
            .await
            .map_err(|_| Status::unavailable("native exit unconfirmed"))?;
            return Ok(Response::new(ObserveResponse {
                request_id: input.request_id,
                allocation_uid: target.allocation_uid,
                pod_uid: target.pod_uid.to_string(),
                node: target.node,
                sample: None,
                confirmed_exit: Some(ConfirmedExit {
                    pod_version: version.clone(),
                    container_id: exit.container_id.clone(),
                    exit_code: exit.exit_code,
                    finished_at_seconds: exit.finished_at.timestamp(),
                    runtime_id: verified_runtime,
                }),
                bound_runtime: None,
                volume_mounts_closed: false,
            }));
        }
        let result = async {
            let mut cri = Cri::connect(&config.socket).await?;
            cri.inventory(&target).await
        }
        .await
        .map_err(|_| Status::unavailable("native inventory unconfirmed"))?;
        Ok(Response::new(ObserveResponse {
            request_id: input.request_id,
            allocation_uid: target.allocation_uid,
            pod_uid: result.pod_uid.to_string(),
            node: result.node,
            sample: Some(InventorySample {
                sandboxes: result.sandboxes,
                ready_sandboxes: result.ready_sandboxes,
                containers: result.containers,
                running_containers: result.running_containers,
                workspace_mib: target
                    .running
                    .as_ref()
                    .and_then(|_| mounted_workspace(target.pod_uid)),
            }),
            confirmed_exit: None,
            bound_runtime: None,
            volume_mounts_closed: false,
        }))
    }

    async fn execute(
        &self,
        request: Request<ExecuteRequest>,
    ) -> Result<Response<ExecuteResponse>, Status> {
        if !self.controller_allowed(&request) {
            return Err(Status::permission_denied(
                "unregistered controller identity",
            ));
        }
        let input = request.into_inner();
        if !self.matches_scope(
            &input.node,
            &input.installation_id,
            &input.namespace,
            &input.namespace_uid,
        ) {
            return Err(Status::permission_denied(
                "unexpected request scope or node",
            ));
        }
        let config = &self.0;
        let pod_uid = workload_uid(&input.pod_uid)
            .ok_or_else(|| Status::invalid_argument("invalid workload identity"))?;
        if !Uuid::parse_str(&input.request_id).is_ok_and(|id| !id.is_nil())
            || !native_id(&input.container_id)
        {
            return Err(Status::invalid_argument("invalid request identity"));
        }
        let _slot = config
            .active
            .try_acquire()
            .map_err(|_| Status::resource_exhausted("node execution limit in use"))?;
        let output = execute_original(
            &config.reader,
            &config.node,
            &config.socket,
            NodeCommand {
                allocation: input.allocation,
                pod_uid,
                argv: input.argv,
                timeout_seconds: input.timeout_seconds,
            },
            Some(&input.container_id),
        )
        .await
        .map_err(|error| match error {
            NodeExecError::Intent => Status::invalid_argument("invalid command intent"),
            NodeExecError::OriginalUnavailable
            | NodeExecError::RuntimeIdentity
            | NodeExecError::RuntimeUnavailable
            | NodeExecError::Reconcile(_) => {
                Status::failed_precondition("original workload unverified")
            }
            NodeExecError::OutputLimit => Status::out_of_range("result exceeds output limit"),
            NodeExecError::Unconfirmed => Status::unknown("execution result unconfirmed"),
        })?;
        Ok(Response::new(ExecuteResponse {
            request_id: input.request_id,
            pod_uid: input.pod_uid,
            container_id: input.container_id,
            exit_code: output.exit_code,
            stdout: output.stdout,
            stderr: output.stderr,
        }))
    }

    async fn agent(&self, request: Request<AgentCall>) -> Result<Response<AgentAnswer>, Status> {
        if !self.controller_allowed(&request) {
            return Err(Status::permission_denied(
                "unregistered controller identity",
            ));
        }
        let input = request.into_inner();
        if !self.matches_scope(
            &input.node,
            &input.installation_id,
            &input.namespace,
            &input.namespace_uid,
        ) {
            return Err(Status::permission_denied(
                "unexpected request scope or node",
            ));
        }
        if workload_uid(&input.pod_uid).is_none()
            || workload_uid(&input.allocation_uid).is_none()
            || !Uuid::parse_str(&input.request_id).is_ok_and(|id| !id.is_nil())
            || !native_id(&input.container_id)
            || input.payload.is_empty()
            || input.payload.len() >= AGENT_FRAME_LIMIT
            || input.payload.contains(&b'\n')
            || input.require_kata == input.kata_version.is_empty()
            || input.kata_version.len() > 128
        {
            return Err(Status::invalid_argument("invalid agent request"));
        }
        let typed: AgentRequest = serde_json::from_slice(&input.payload)
            .map_err(|_| Status::invalid_argument("invalid agent request"))?;
        if input.require_kata && !kata_agent_request(&typed) {
            return Err(Status::permission_denied(
                "unsupported Kata supervisor request",
            ));
        }
        let config = &self.0;
        let lane = agent_slots::Lane::for_request(&typed, input.payload.len());
        drop(typed);
        // Validate the original live placement after waiting for admission.
        // A queued request may outlive the workload it was intended for.
        let _slot = config.active_agents.admit(lane).await?;
        let endpoint = timeout(PLACEMENT_BUDGET, async {
            if input.require_kata {
                #[cfg(target_arch = "x86_64")]
                return self.kata_agent_endpoint(&input).await;
                #[cfg(not(target_arch = "x86_64"))]
                return Err(NodeExecError::OriginalUnavailable);
            }
            let target = config
                .reader
                .agent_target(&input.allocation, &input.pod_uid)
                .await?;
            let binding = target
                .binding
                .as_ref()
                .ok_or(NodeExecError::OriginalUnavailable)?;
            if target.node != config.node
                || target.allocation_uid != input.allocation_uid
                || target.container_id != input.container_id
                || runtime_identity(&config.socket).await? != binding.runtime_id
            {
                return Err(NodeExecError::RuntimeIdentity);
            }
            let mut cri = Cri::connect(&config.socket).await?;
            cri.check_agent_target(&target).await?;
            let endpoint = cri.agent_endpoint(&target.container_id).await?;
            // Obtaining the token did not dispatch. Recheck before using it.
            let current = config
                .reader
                .agent_target(&input.allocation, &input.pod_uid)
                .await?;
            if current != target || runtime_identity(&config.socket).await? != binding.runtime_id {
                return Err(NodeExecError::OriginalUnavailable);
            }
            if current.host_budget.is_some() {
                cri.check_agent_target(&current).await?;
            }
            if Utc::now() + TimeDelta::seconds(16) >= target.expires_at {
                return Err(NodeExecError::OriginalUnavailable);
            }
            Ok(endpoint)
        })
        .await
        .map_err(|_| Status::failed_precondition("agent target observation expired"))?
        .map_err(|_| Status::failed_precondition("original attached agent is unverified"))?;
        let reply = timeout(
            AGENT_STREAM_BUDGET,
            consume_agent_stream(&endpoint, &input.payload),
        )
        .await
        .map_err(|_| Status::unknown("agent reply unconfirmed"))?
        .map_err(|error| match error {
            NodeExecError::OutputLimit => {
                Status::out_of_range("agent reply exceeds supported size")
            }
            _ => Status::unknown("agent reply unconfirmed"),
        })?;
        let payload =
            serde_json::to_vec(&reply).map_err(|_| Status::unknown("agent reply unconfirmed"))?;
        if payload.len() >= AGENT_FRAME_LIMIT {
            return Err(Status::out_of_range("agent reply exceeds supported size"));
        }
        Ok(Response::new(AgentAnswer {
            request_id: input.request_id,
            pod_uid: input.pod_uid,
            container_id: input.container_id,
            payload,
            allocation_uid: input.allocation_uid,
        }))
    }

    #[cfg(target_arch = "x86_64")]
    async fn kata_agent_endpoint(&self, input: &AgentCall) -> Result<String, NodeExecError> {
        use crate::kata::{KataQemuWorkload, confirm_kata_started};

        let unavailable = || NodeExecError::OriginalUnavailable;
        let config = &self.0;
        let paths = config.kata.as_ref().ok_or_else(unavailable)?;
        let uid = workload_uid(&input.pod_uid).ok_or_else(unavailable)?;
        let target = config
            .reader
            .kata_agent_target(&input.allocation, uid)
            .await?;
        if target.key.node != config.node
            || target.key.allocation_uid != input.allocation_uid
            || target.key.version != input.kata_version
            || target.container_id != input.container_id
            || config
                .certificate_sha256
                .get()
                .is_none_or(|pin| target.binding.certificate_sha256 != hex::encode(pin))
        {
            return Err(unavailable());
        }
        let workload = || KataQemuWorkload {
            node: config.node.clone(),
            pod: input.allocation.clone(),
            pod_uid: uid,
            runtime_class: target.runtime_class.clone(),
            qemu_binary: paths.qemu_binary.clone(),
            shim_binary: paths.shim_binary.clone(),
        };
        let prove_vm = async || {
            let observed = confirm_kata_started(
                &config.reader,
                &config.socket,
                workload(),
                &target.binding.vm,
            )
            .await
            .map_err(|_| unavailable())?;
            if observed != target.container_id {
                return Err(unavailable());
            }
            Ok(())
        };
        prove_vm().await?;
        let mut cri = Cri::connect(&config.socket).await?;
        let endpoint = cri.agent_endpoint(&target.container_id).await?;
        // The stream has not been consumed. Verify the same original VM and
        // exact allocation again before using the one-use CRI endpoint.
        prove_vm().await?;
        if config
            .reader
            .kata_agent_target(&input.allocation, uid)
            .await?
            != target
            || Utc::now() + TimeDelta::seconds(16) >= target.expires_at
        {
            return Err(unavailable());
        }
        Ok(endpoint)
    }
}

fn kata_agent_request(request: &AgentRequest) -> bool {
    matches!(
        request,
        AgentRequest::Ping
            | AgentRequest::Start { .. }
            | AgentRequest::Inspect { .. }
            | AgentRequest::Events { .. }
            | AgentRequest::Cancel { .. }
            | AgentRequest::WriteFile { .. }
            | AgentRequest::Transfer { .. }
            | AgentRequest::ReadFile { .. }
            | AgentRequest::ListFiles { .. }
            | AgentRequest::RemoveFile { .. }
    )
}

/// A worker process can restart without changing this identity. A different
/// kernel boot or containerd endpoint cannot use an empty inventory to close
/// the prior instance. The client also pins the original worker certificate.
pub(crate) async fn runtime_identity(socket: &Path) -> Result<String, NodeExecError> {
    let boot = tokio::fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .await
        .ok()
        .and_then(|value| Uuid::parse_str(value.trim()).ok())
        .filter(|uid| !uid.is_nil())
        .ok_or(NodeExecError::RuntimeIdentity)?;
    let observed = tokio::fs::symlink_metadata(socket)
        .await
        .map_err(|_| NodeExecError::RuntimeUnavailable)?;
    if !observed.file_type().is_socket() || observed.ino() == 0 {
        return Err(NodeExecError::RuntimeIdentity);
    }
    let mut hash = Sha256::new();
    hash.update(b"goldenhoop/containerd-instance/v1");
    hash.update(boot.as_bytes());
    hash.update(observed.dev().to_be_bytes());
    hash.update(observed.ino().to_be_bytes());
    hash.update(observed.ctime().to_be_bytes());
    hash.update(observed.ctime_nsec().to_be_bytes());
    Ok(hex::encode(hash.finalize()))
}

fn workload_uid(value: &str) -> Option<Uuid> {
    Uuid::parse_str(value)
        .ok()
        .filter(|uid| !uid.is_nil() && uid.to_string() == value)
}

#[derive(Clone)]
struct Rpc(NodeWorker);

impl NamedService for Rpc {
    const NAME: &'static str = SERVICE;
}

impl Service<http::Request<Body>> for Rpc {
    type Response = http::Response<Body>;
    type Error = Infallible;
    type Future = BoxFuture<Self::Response, Self::Error>;

    fn poll_ready(
        &mut self,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn call(&mut self, request: http::Request<Body>) -> Self::Future {
        let worker = self.0.clone();
        Box::pin(async move {
            Ok(match request.uri().path() {
                METHOD => {
                    Grpc::new(ProstCodec::default())
                        .max_decoding_message_size(REQUEST_LIMIT)
                        .max_encoding_message_size(RESPONSE_LIMIT)
                        .unary(Execute(worker), request)
                        .await
                }
                OBSERVE_METHOD => {
                    Grpc::new(ProstCodec::default())
                        .max_decoding_message_size(4096)
                        .max_encoding_message_size(4096)
                        .unary(Observe(worker), request)
                        .await
                }
                #[cfg(target_arch = "x86_64")]
                KATA_METHOD => {
                    Grpc::new(ProstCodec::default())
                        .max_decoding_message_size(KATA_FRAME)
                        .max_encoding_message_size(KATA_FRAME)
                        .unary(Kata(worker), request)
                        .await
                }
                AGENT_METHOD => {
                    Grpc::new(ProstCodec::default())
                        .max_decoding_message_size(AGENT_ENVELOPE)
                        .max_encoding_message_size(AGENT_ENVELOPE)
                        .unary(Agent(worker), request)
                        .await
                }
                _ => Status::unimplemented("unknown node operation").into_http(),
            })
        })
    }
}

struct Execute(NodeWorker);

impl UnaryService<ExecuteRequest> for Execute {
    type Response = ExecuteResponse;
    type Future = BoxFuture<Response<Self::Response>, Status>;

    fn call(&mut self, request: Request<ExecuteRequest>) -> Self::Future {
        let worker = self.0.clone();
        Box::pin(async move { worker.execute(request).await })
    }
}

struct Observe(NodeWorker);

impl UnaryService<ObserveRequest> for Observe {
    type Response = ObserveResponse;
    type Future = BoxFuture<Response<Self::Response>, Status>;

    fn call(&mut self, request: Request<ObserveRequest>) -> Self::Future {
        let worker = self.0.clone();
        Box::pin(async move { worker.observe(request).await })
    }
}

struct Agent(NodeWorker);

#[cfg(target_arch = "x86_64")]
struct Kata(NodeWorker);

#[cfg(target_arch = "x86_64")]
impl UnaryService<KataCall> for Kata {
    type Response = KataAnswer;
    type Future = BoxFuture<Response<Self::Response>, Status>;

    fn call(&mut self, request: Request<KataCall>) -> Self::Future {
        let worker = self.0.clone();
        Box::pin(async move { worker.kata(request).await })
    }
}

impl UnaryService<AgentCall> for Agent {
    type Response = AgentAnswer;
    type Future = BoxFuture<Response<Self::Response>, Status>;

    fn call(&mut self, request: Request<AgentCall>) -> Self::Future {
        let worker = self.0.clone();
        Box::pin(async move { worker.agent(request).await })
    }
}

/// Report a fresh kernel observation of the original Pod's workspace. A
/// nonstandard kubelet root or an unrecognized mount yields no live capacity.
fn mounted_workspace(uid: Uuid) -> Option<u64> {
    if uid.is_nil() || !Path::new("/sys/fs/cgroup/cgroup.controllers").is_file() {
        return None;
    }
    let root = PathBuf::from(format!(
        "/var/lib/kubelet/pods/{uid}/volumes/kubernetes.io~empty-dir/agent-workspace"
    ));
    if std::fs::canonicalize(&root).ok()? != root {
        return None;
    }
    let mount = std::fs::read_to_string("/proc/self/mountinfo").ok()?;
    if !mount.lines().any(|line| {
        line.split_ascii_whitespace().nth(4) == root.to_str()
            && line
                .split_once(" - ")
                .is_some_and(|(_, s)| s.starts_with("tmpfs "))
    }) {
        return None;
    }
    use std::os::fd::AsRawFd;
    let fd = std::fs::File::open(&root).ok()?;
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: fd is live and stat points to writable storage for a full statfs.
    if unsafe { libc::fstatfs(fd.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: a successful fstatfs initialized the structure.
    let stat = unsafe { stat.assume_init() };
    // f_type is signed on glibc and unsigned on musl.
    if i128::from(stat.f_type) != i128::from(libc::TMPFS_MAGIC) {
        return None;
    }
    let bytes = stat
        .f_blocks
        .checked_mul(u64::try_from(stat.f_bsize).ok()?)?;
    bytes.is_multiple_of(1 << 20).then_some(bytes >> 20)
}
