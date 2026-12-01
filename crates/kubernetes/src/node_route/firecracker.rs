//! Mutually authenticated operations on the original scheduled Firecracker node.
use std::{convert::Infallible, future::Future};

use goldenhoop_firecracker::lifecycle::FixedBootClosure;
use goldenhoop_protocol::{AGENT_RPC_FRAME_LIMIT, AgentReply, AgentRequest};
use goldenhoop_runtime::{RuntimeHandle, RuntimeObservation};
use serde::{Deserialize, Serialize};
use tokio::{net::TcpListener, sync::Semaphore};
use tokio_stream::wrappers::TcpListenerStream;
use tonic::{
    Response, Status,
    body::Body,
    codegen::{BoxFuture, Service, http},
    server::{Grpc as ServerGrpc, NamedService, UnaryService},
    transport::{Certificate, Identity, Server, ServerTlsConfig},
};

use crate::{
    NodeVmJournal, NodeVmPhase, NodeVmPlacement, NodeVmRecord, NodeVmWorker, NodeVmWorkerError,
};

use super::*;

const VM_SERVICE: &str = "goldenhoop.node.v1.Firecracker";
const VM_METHOD: &str = "/goldenhoop.node.v1.Firecracker/Call";
const VM_FRAME: usize = AGENT_RPC_FRAME_LIMIT + 4096;
const CONCURRENCY: usize = 8;

#[derive(Clone, Message)]
struct Frame {
    #[prost(bytes = "vec", tag = "1")]
    payload: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
#[serde(
    tag = "operation",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
enum Action {
    Start,
    Inspect,
    Guest(Box<AgentRequest>),
    Collect,
}

impl Action {
    fn budget(&self) -> Duration {
        Duration::from_secs(match self {
            Self::Start => 205,
            Self::Inspect | Self::Guest(_) => 65,
            Self::Collect => 85,
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    request_id: Uuid,
    placement: NodeVmPlacement,
    action: Action,
}

#[derive(Serialize, Deserialize)]
#[serde(
    tag = "result",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
enum ResultValue {
    Started(RuntimeHandle),
    Observed(RuntimeObservation),
    Guest(Box<AgentReply>),
    Collected(FixedBootClosure),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    request_id: Uuid,
    placement: NodeVmPlacement,
    value: ResultValue,
}

/// Resolves the original host from the durable placement only. Each unary
/// operation connects to the expected DNS name and exact leaf certificate.
pub struct FirecrackerNodeRouter {
    journal: NodeVmJournal,
    routes: PinnedRoutes,
}

impl FirecrackerNodeRouter {
    pub fn new(
        journal: NodeVmJournal,
        routes: Vec<NodeRoute>,
        server_ca_pem: &[u8],
        certificate_pem: &[u8],
        key_pem: &[u8],
    ) -> Result<Self, RouteError> {
        Ok(Self {
            journal,
            routes: PinnedRoutes::new(routes, server_ca_pem, certificate_pem, key_pem)?,
        })
    }

    async fn original(&self, sandbox: Uuid) -> Result<NodeVmRecord, RouteError> {
        if sandbox.is_nil() {
            return Err(RouteError::Intent);
        }
        self.journal
            .read(sandbox)
            .await
            .map_err(|_| RouteError::Placement)
    }

    pub async fn start(&self, sandbox: Uuid) -> Result<RuntimeHandle, RouteError> {
        let before = self.original(sandbox).await?;
        if !matches!(
            before.phase,
            NodeVmPhase::Placed | NodeVmPhase::Starting | NodeVmPhase::Ready
        ) {
            return Err(RouteError::Denied);
        }
        let ResultValue::Started(handle) = self.call(&before.boot.placement, Action::Start).await?
        else {
            return Err(RouteError::Unconfirmed);
        };
        let after = self.original(sandbox).await?;
        if after.phase != NodeVmPhase::Ready || after.handle.as_ref() != Some(&handle) {
            return Err(RouteError::Unconfirmed);
        }
        Ok(handle)
    }

    pub async fn inspect(&self, sandbox: Uuid) -> Result<RuntimeObservation, RouteError> {
        let original = self.original(sandbox).await?;
        if original.phase != NodeVmPhase::Ready {
            return Err(RouteError::Denied);
        }
        match self.call(&original.boot.placement, Action::Inspect).await? {
            ResultValue::Observed(observation) => Ok(observation),
            _ => Err(RouteError::ObservationUnconfirmed),
        }
    }

    pub async fn rpc(&self, sandbox: Uuid, input: &AgentRequest) -> Result<AgentReply, RouteError> {
        let original = self.original(sandbox).await?;
        if original.phase != NodeVmPhase::Ready {
            return Err(RouteError::Denied);
        }
        match self
            .call(
                &original.boot.placement,
                Action::Guest(Box::new(input.clone())),
            )
            .await?
        {
            ResultValue::Guest(reply) => Ok(*reply),
            _ => Err(RouteError::AgentUnconfirmed),
        }
    }

    pub async fn collect(&self, sandbox: Uuid) -> Result<FixedBootClosure, RouteError> {
        let before = self.original(sandbox).await?;
        if before.phase == NodeVmPhase::Closed {
            return before.collection.ok_or(RouteError::Unconfirmed);
        }
        if before.phase != NodeVmPhase::Collecting {
            return Err(RouteError::Denied);
        }
        let ResultValue::Collected(receipt) =
            self.call(&before.boot.placement, Action::Collect).await?
        else {
            return Err(RouteError::Unconfirmed);
        };
        let after = self.original(sandbox).await?;
        if after.phase != NodeVmPhase::Closed || after.collection.as_ref() != Some(&receipt) {
            return Err(RouteError::Unconfirmed);
        }
        Ok(receipt)
    }

    async fn call(
        &self,
        placement: &NodeVmPlacement,
        action: Action,
    ) -> Result<ResultValue, RouteError> {
        let budget = action.budget();
        let request_id = Uuid::new_v4();
        let payload = encode(&Call {
            request_id,
            placement: placement.clone(),
            action,
        })
        .map_err(|_| RouteError::OutputLimit)?;
        let destination = self
            .routes
            .nodes
            .get(&placement.node)
            .ok_or(RouteError::Placement)?;
        let channel = destination.connect(Arc::clone(&self.routes.tls)).await?;
        let mut grpc = Grpc::new(channel)
            .max_encoding_message_size(VM_FRAME)
            .max_decoding_message_size(VM_FRAME);
        timeout(CONNECT_BUDGET, grpc.ready())
            .await
            .map_err(|_| RouteError::Connection)?
            .map_err(|_| RouteError::Connection)?;
        let mut input = Request::new(Frame { payload });
        input.set_timeout(budget);
        let response: Frame = timeout(
            budget,
            grpc.unary(
                input,
                PathAndQuery::from_static(VM_METHOD),
                ProstCodec::default(),
            ),
        )
        .await
        .map_err(|_| RouteError::Unconfirmed)?
        .map_err(|status| match status.code() {
            Code::PermissionDenied | Code::FailedPrecondition | Code::InvalidArgument => {
                RouteError::Denied
            }
            Code::ResourceExhausted => RouteError::Busy,
            _ => RouteError::Unconfirmed,
        })?
        .into_inner();
        let reply: Reply = decode(&response.payload).map_err(|_| RouteError::Unconfirmed)?;
        if &reply.placement != placement || reply.request_id != request_id {
            return Err(RouteError::Unconfirmed);
        }
        Ok(reply.value)
    }
}

struct ServerState {
    worker: Arc<NodeVmWorker>,
    controller_pins: BTreeSet<[u8; 32]>,
    slots: Semaphore,
}

#[derive(Clone)]
pub struct FirecrackerNodeServer(Arc<ServerState>);

impl FirecrackerNodeServer {
    pub fn new(worker: Arc<NodeVmWorker>, controller_pins: &[String]) -> Result<Self, RouteError> {
        if controller_pins.is_empty() || controller_pins.len() > 8 {
            return Err(RouteError::Configuration);
        }
        let controller_pins = controller_pins
            .iter()
            .map(|pin| fingerprint(pin))
            .collect::<Result<_, _>>()?;
        Ok(Self(Arc::new(ServerState {
            worker,
            controller_pins,
            slots: Semaphore::new(CONCURRENCY),
        })))
    }

    pub async fn serve(
        self,
        listener: TcpListener,
        controller_ca_pem: &[u8],
        certificate_pem: &[u8],
        key_pem: &[u8],
        stop: impl Future<Output = ()>,
    ) -> Result<(), tonic::transport::Error> {
        crate::reservation::configure_kube_tls();
        Server::builder()
            .tls_config(
                ServerTlsConfig::new()
                    .identity(Identity::from_pem(certificate_pem, key_pem))
                    .client_ca_root(Certificate::from_pem(controller_ca_pem))
                    .timeout(CONNECT_BUDGET),
            )?
            .max_concurrent_streams(Some(CONCURRENCY as u32))
            .add_service(self)
            .serve_with_incoming_shutdown(TcpListenerStream::new(listener), stop)
            .await
    }

    async fn operate(&self, input: Request<Frame>) -> Result<Response<Frame>, Status> {
        let state = &self.0;
        if !input
            .peer_certs()
            .and_then(|chain| chain.first().map(thumbprint))
            .is_some_and(|pin| state.controller_pins.contains(&pin))
        {
            return Err(Status::permission_denied(
                "unregistered controller identity",
            ));
        }
        let _permit = state
            .slots
            .try_acquire()
            .map_err(|_| Status::resource_exhausted("node operations busy"))?;
        let call: Call = decode(&input.into_inner().payload)
            .map_err(|_| Status::invalid_argument("invalid Firecracker request frame"))?;
        if call.request_id.is_nil() {
            return Err(Status::invalid_argument(
                "invalid Firecracker request identity",
            ));
        }
        let worker = &state.worker;
        worker
            .authorize_route(&call.placement)
            .await
            .map_err(worker_status)?;
        let sandbox = call.placement.sandbox;
        let value = match call.action {
            Action::Start => {
                ResultValue::Started(worker.start(sandbox).await.map_err(worker_status)?)
            }
            Action::Inspect => {
                ResultValue::Observed(worker.inspect(sandbox).await.map_err(worker_status)?)
            }
            Action::Guest(input) => ResultValue::Guest(Box::new(
                worker.rpc(sandbox, &input).await.map_err(worker_status)?,
            )),
            Action::Collect => {
                ResultValue::Collected(worker.collect(sandbox).await.map_err(worker_status)?)
            }
        };
        let payload = encode(&Reply {
            request_id: call.request_id,
            placement: call.placement,
            value,
        })
        .map_err(|_| Status::out_of_range("Firecracker reply exceeds node frame limit"))?;
        Ok(Response::new(Frame { payload }))
    }
}

fn worker_status(error: NodeVmWorkerError) -> Status {
    match error {
        NodeVmWorkerError::Intent => Status::invalid_argument("invalid Firecracker boot intent"),
        NodeVmWorkerError::Ownership | NodeVmWorkerError::Missing | NodeVmWorkerError::Conflict => {
            Status::permission_denied("original Firecracker ownership differs")
        }
        NodeVmWorkerError::Phase => {
            Status::failed_precondition("Firecracker operation not authorized in this phase")
        }
        _ => Status::unavailable("original Firecracker operation unconfirmed"),
    }
}

fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>, ()> {
    let bytes = serde_json::to_vec(value).map_err(|_| ())?;
    (bytes.len() <= VM_FRAME - 16).then_some(bytes).ok_or(())
}

fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, ()> {
    if bytes.len() > VM_FRAME - 16 {
        return Err(());
    }
    serde_json::from_slice(bytes).map_err(|_| ())
}

impl NamedService for FirecrackerNodeServer {
    const NAME: &'static str = VM_SERVICE;
}

impl Service<http::Request<Body>> for FirecrackerNodeServer {
    type Response = http::Response<Body>;
    type Error = Infallible;
    type Future = BoxFuture<Self::Response, Self::Error>;

    fn poll_ready(
        &mut self,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn call(&mut self, input: http::Request<Body>) -> Self::Future {
        let server = self.clone();
        Box::pin(async move {
            Ok(if input.uri().path() == VM_METHOD {
                ServerGrpc::new(ProstCodec::default())
                    .max_decoding_message_size(VM_FRAME)
                    .max_encoding_message_size(VM_FRAME)
                    .unary(Handler(server), input)
                    .await
            } else {
                Status::unimplemented("unknown Firecracker node operation").into_http()
            })
        })
    }
}

struct Handler(FirecrackerNodeServer);

impl UnaryService<Frame> for Handler {
    type Response = Frame;
    type Future = BoxFuture<Response<Frame>, Status>;

    fn call(&mut self, input: Request<Frame>) -> Self::Future {
        let server = self.0.clone();
        Box::pin(async move { server.operate(input).await })
    }
}
