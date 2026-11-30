use std::{convert::Infallible, future::Future, path::PathBuf};

use tokio::{net::TcpListener, sync::Semaphore};
use tokio_stream::wrappers::TcpListenerStream;
use tonic::{
    Response, Status,
    body::Body,
    codegen::{BoxFuture, Service, http},
    server::{Grpc, NamedService, UnaryService},
    transport::{Certificate, Identity, Server, ServerTlsConfig},
};

use super::*;
use crate::{cri::Cri, node_exec::execute_original, reservation::native_id};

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
        })))
    }

    pub async fn serve(
        self,
        listener: TcpListener,
        controller_ca_pem: &[u8],
        node_certificate_pem: &[u8],
        node_key_pem: &[u8],
        stop: impl Future<Output = ()>,
    ) -> Result<(), tonic::transport::Error> {
        // Tonic's TLS listener uses the process provider. Select ring when the
        // binary has not already selected one, including workspace builds
        // where another crate also enables the AWS-LC feature.
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            let _ = rustls::crypto::ring::default_provider().install_default();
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
        let config = &self.0;
        let _slot = config
            .active
            .try_acquire()
            .map_err(|_| Status::resource_exhausted("node request limit in use"))?;
        let target = timeout(
            PLACEMENT_BUDGET,
            config.reader.inventory_target(&input.allocation, pod_uid),
        )
        .await
        .map_err(|_| Status::deadline_exceeded("original placement unconfirmed"))?
        .map_err(|_| Status::failed_precondition("original placement unverified"))?;
        if target.allocation_uid != input.allocation_uid || target.node != config.node {
            return Err(Status::failed_precondition("original placement changed"));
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
            }),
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
