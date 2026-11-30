//! Private worker RPC for one guarded, synchronous execution on a placed Pod.

use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    net::SocketAddr,
    sync::Arc,
    time::Duration,
};

use hyper_util::rt::TokioIo;
use prost::Message;
use rustls::{
    ClientConfig, RootCertStore,
    pki_types::{CertificateDer, PrivateKeyDer, ServerName, pem::PemObject},
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::{net::TcpStream, time::timeout};
use tokio_rustls::TlsConnector;
use tonic::{
    Code, Request,
    client::Grpc,
    codegen::http::uri::PathAndQuery,
    transport::{Channel, Endpoint},
};
use tonic_prost::ProstCodec;
use uuid::Uuid;

use crate::{
    NodeCommand, NodeExecError, NodeExit, Reconciler, cri::OUTPUT_LIMIT, reservation::dns_name,
};

mod server;

pub use server::NodeWorker;

const SERVICE: &str = "goldenhoop.node.v1.NodeExecution";
const METHOD: &str = "/goldenhoop.node.v1.NodeExecution/Execute";
const REQUEST_LIMIT: usize = 65536;
const RESPONSE_LIMIT: usize = OUTPUT_LIMIT + 4096;
const CONNECT_BUDGET: Duration = Duration::from_secs(5);
const PLACEMENT_BUDGET: Duration = Duration::from_secs(12);

#[derive(Debug, Error)]
pub enum RouteError {
    #[error("invalid private node route or TLS configuration")]
    Configuration,
    #[error("invalid node command intent")]
    Intent,
    #[error("the original workload placement or its registered node route is unavailable")]
    Placement,
    #[error("could not authenticate or connect to the expected node")]
    Connection,
    #[error("the node rejected the pinned workload or the caller identity")]
    Denied,
    #[error("the node execution limit is busy")]
    Busy,
    #[error("command execution ended without a confirmed result")]
    Unconfirmed,
    #[error("command output exceeds the supported result size")]
    OutputLimit,
}

/// An operator-supplied endpoint. Pod-controlled addresses are never used.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NodeRoute {
    pub node: String,
    pub address: SocketAddr,
    pub tls_name: String,
    pub certificate_sha256: String,
}

struct Destination {
    address: SocketAddr,
    tls_name: ServerName<'static>,
    pin: [u8; 32],
}

/// Routes a request by a fresh observation of the original released Pod.
pub struct NodeRouter {
    reader: Reconciler,
    nodes: BTreeMap<String, Destination>,
    tls: Arc<ClientConfig>,
}

impl NodeRouter {
    pub fn new(
        reader: Reconciler,
        routes: Vec<NodeRoute>,
        server_ca_pem: &[u8],
        client_certificate_pem: &[u8],
        client_key_pem: &[u8],
    ) -> Result<Self, RouteError> {
        if routes.is_empty() || routes.len() > 1024 {
            return Err(RouteError::Configuration);
        }
        let mut nodes = BTreeMap::new();
        let (mut addresses, mut dns_names, mut pins) =
            (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
        for route in routes {
            let tls_name = ServerName::try_from(route.tls_name.clone())
                .map_err(|_| RouteError::Configuration)?;
            let pin = fingerprint(&route.certificate_sha256)?;
            if !dns_name(&route.node)
                || !dns_name(&route.tls_name)
                || !matches!(tls_name, ServerName::DnsName(_))
                || route.address.port() == 0
                || route.address.ip().is_unspecified()
                || route.address.ip().is_multicast()
                || !addresses.insert(route.address)
                || !dns_names.insert(route.tls_name)
                || !pins.insert(pin)
                || nodes
                    .insert(
                        route.node,
                        Destination {
                            address: route.address,
                            tls_name,
                            pin,
                        },
                    )
                    .is_some()
            {
                return Err(RouteError::Configuration);
            }
        }

        let mut roots = RootCertStore::empty();
        for ca in certificates(server_ca_pem)? {
            roots.add(ca).map_err(|_| RouteError::Configuration)?;
        }
        let mut tls =
            ClientConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
                .with_protocol_versions(&[&rustls::version::TLS13])
                .map_err(|_| RouteError::Configuration)?
                .with_root_certificates(roots)
                .with_client_auth_cert(
                    certificates(client_certificate_pem)?,
                    PrivateKeyDer::from_pem_slice(client_key_pem)
                        .map_err(|_| RouteError::Configuration)?,
                )
                .map_err(|_| RouteError::Configuration)?;
        tls.alpn_protocols = vec![b"h2".to_vec()];
        Ok(Self {
            reader,
            nodes,
            tls: Arc::new(tls),
        })
    }

    pub async fn execute(&self, command: NodeCommand) -> Result<NodeExit, RouteError> {
        command.verify().map_err(|_| RouteError::Intent)?;
        let uid = command.pod_uid.to_string();
        let placement = timeout(
            PLACEMENT_BUDGET,
            self.reader.execution_target(&command.allocation, &uid),
        )
        .await
        .map_err(|_| RouteError::Placement)?
        .map_err(|error| match error {
            NodeExecError::Intent => RouteError::Intent,
            _ => RouteError::Placement,
        })?;
        let destination = self
            .nodes
            .get(&placement.node)
            .ok_or(RouteError::Placement)?;
        let channel = destination.connect(Arc::clone(&self.tls)).await?;
        let mut grpc = Grpc::new(channel)
            .max_encoding_message_size(REQUEST_LIMIT)
            .max_decoding_message_size(RESPONSE_LIMIT);
        timeout(CONNECT_BUDGET, grpc.ready())
            .await
            .map_err(|_| RouteError::Connection)?
            .map_err(|_| RouteError::Connection)?;

        let request_id = Uuid::new_v4().to_string();
        let budget = Duration::from_secs(u64::from(command.timeout_seconds) + 18);
        let mut request = Request::new(ExecuteRequest {
            request_id: request_id.clone(),
            installation_id: self.reader.scope.installation_id.to_string(),
            namespace: placement.namespace,
            namespace_uid: self.reader.scope.namespace_uid.clone(),
            node: placement.node,
            allocation: command.allocation,
            pod_uid: uid.clone(),
            container_id: placement.container_id.clone(),
            timeout_seconds: command.timeout_seconds,
            argv: command.argv,
        });
        request.set_timeout(budget);
        // Once the unary request may have been submitted, a transport failure
        // cannot establish that it did not run. Do not replay it elsewhere.
        let response: ExecuteResponse = timeout(
            budget,
            grpc.unary(
                request,
                PathAndQuery::from_static(METHOD),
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
            Code::OutOfRange => RouteError::OutputLimit,
            _ => RouteError::Unconfirmed,
        })?
        .into_inner();
        if response.request_id != request_id
            || response.pod_uid != uid
            || response.container_id != placement.container_id
        {
            return Err(RouteError::Unconfirmed);
        }
        NodeExit::from_runtime(
            command.pod_uid,
            response.exit_code,
            &response.stdout,
            &response.stderr,
        )
        .map_err(|error| match error {
            NodeExecError::OutputLimit => RouteError::OutputLimit,
            _ => RouteError::Unconfirmed,
        })
    }
}

impl Destination {
    async fn connect(&self, tls: Arc<ClientConfig>) -> Result<Channel, RouteError> {
        let (address, name, pin) = (self.address, self.tls_name.clone(), self.pin);
        let connector = TlsConnector::from(tls);
        // Tonic receives an already authenticated HTTP/2 stream from this
        // connector. The address is literal and the TLS name is from the registry.
        let endpoint = Endpoint::from_static("http://localhost").connect_timeout(CONNECT_BUDGET);
        let connect = endpoint.connect_with_connector(tower::service_fn(move |_| {
            let connector = connector.clone();
            let name = name.clone();
            async move {
                let socket = TcpStream::connect(address).await?;
                let stream = connector.connect(name, socket).await?;
                let tls = stream.get_ref().1;
                let leaf = tls.peer_certificates().and_then(|chain| chain.first());
                if tls.alpn_protocol() != Some(b"h2")
                    || !leaf.is_some_and(|certificate| thumbprint(certificate) == pin)
                {
                    return Err(io::Error::other("unexpected node TLS identity"));
                }
                Ok(TokioIo::new(stream))
            }
        }));
        timeout(CONNECT_BUDGET, connect)
            .await
            .map_err(|_| RouteError::Connection)?
            .map_err(|_| RouteError::Connection)
    }
}

fn certificates(pem: &[u8]) -> Result<Vec<CertificateDer<'static>>, RouteError> {
    let certs: Vec<_> = CertificateDer::pem_slice_iter(pem)
        .collect::<Result<_, _>>()
        .map_err(|_| RouteError::Configuration)?;
    if certs.is_empty() || certs.len() > 16 {
        return Err(RouteError::Configuration);
    }
    Ok(certs)
}

fn fingerprint(hex_value: &str) -> Result<[u8; 32], RouteError> {
    let mut bytes = [0; 32];
    hex::decode_to_slice(hex_value, &mut bytes).map_err(|_| RouteError::Configuration)?;
    Ok(bytes)
}

fn thumbprint(certificate: &CertificateDer<'_>) -> [u8; 32] {
    Sha256::digest(certificate.as_ref()).into()
}

#[derive(Message)]
struct ExecuteRequest {
    #[prost(string, tag = "1")]
    request_id: String,
    #[prost(string, tag = "2")]
    installation_id: String,
    #[prost(string, tag = "3")]
    namespace: String,
    #[prost(string, tag = "4")]
    namespace_uid: String,
    #[prost(string, tag = "5")]
    node: String,
    #[prost(string, tag = "6")]
    allocation: String,
    #[prost(string, tag = "7")]
    pod_uid: String,
    #[prost(string, tag = "8")]
    container_id: String,
    #[prost(uint32, tag = "9")]
    timeout_seconds: u32,
    #[prost(string, repeated, tag = "10")]
    argv: Vec<String>,
}

#[derive(Message)]
struct ExecuteResponse {
    #[prost(string, tag = "1")]
    request_id: String,
    #[prost(string, tag = "2")]
    pod_uid: String,
    #[prost(string, tag = "3")]
    container_id: String,
    #[prost(int32, tag = "4")]
    exit_code: i32,
    #[prost(bytes = "vec", tag = "5")]
    stdout: Vec<u8>,
    #[prost(bytes = "vec", tag = "6")]
    stderr: Vec<u8>,
}
