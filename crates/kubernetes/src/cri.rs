//! Subset of Kubernetes CRI `runtime.v1` used by the containerd node adapter.
//! Field numbers follow Kubernetes v1.36.4's cri-api runtime.proto.
use std::{collections::HashMap, os::unix::fs::FileTypeExt, path::Path, time::Duration};

use hyper_util::rt::TokioIo;
use prost::Message;
use serde::Deserialize;
use tokio::net::UnixStream;
use tonic::{
    Request, Status,
    client::Grpc,
    codegen::http::uri::PathAndQuery,
    transport::{Channel, Endpoint},
};
use tonic_prost::ProstCodec;

mod inventory;
pub(crate) use inventory::INVENTORY_LIMIT;

use crate::{
    NodeExecError,
    guard::LOOPBACK_HANDLER,
    reservation::{CONTAINER, ExecutionTarget, native_id},
};

const CONNECT_LIMIT: Duration = Duration::from_secs(3);
const INSPECT_LIMIT: Duration = Duration::from_secs(4);
pub(crate) const OUTPUT_LIMIT: usize = 1024 * 1024;
const RUNSC: &str = "io.containerd.runsc.v1";
const CONTAINER_RUNNING: i32 = 1;
const SANDBOX_READY: i32 = 0;

pub(crate) struct Cri(Grpc<Channel>);

impl Cri {
    pub(crate) async fn connect(socket: &Path) -> Result<Self, NodeExecError> {
        if !socket.is_absolute()
            || !tokio::fs::symlink_metadata(socket)
                .await
                .is_ok_and(|stat| stat.file_type().is_socket())
        {
            return Err(NodeExecError::RuntimeUnavailable);
        }
        let path = socket.to_owned();
        let channel = Endpoint::from_static("http://localhost")
            .connect_timeout(CONNECT_LIMIT)
            .connect_with_connector(tower::service_fn(move |_| {
                let path = path.clone();
                async move { UnixStream::connect(path).await.map(TokioIo::new) }
            }))
            .await
            .map_err(|_| NodeExecError::RuntimeUnavailable)?;
        Ok(Self(
            Grpc::new(channel)
                .max_decoding_message_size(OUTPUT_LIMIT + 65536)
                .max_encoding_message_size(65536),
        ))
    }

    pub(crate) async fn check_target(
        &mut self,
        target: &ExecutionTarget,
    ) -> Result<(), NodeExecError> {
        let reported: ContainerStatusResponse = self
            .call(
                "/runtime.v1.RuntimeService/ContainerStatus",
                ContainerStatusRequest {
                    container_id: target.container_id.clone(),
                    verbose: true,
                },
                INSPECT_LIMIT,
            )
            .await
            .map_err(|_| NodeExecError::RuntimeUnavailable)?;
        let status = reported.status.ok_or(NodeExecError::RuntimeIdentity)?;
        if status.id != target.container_id
            || status.state != CONTAINER_RUNNING
            || status.started_at <= 0
            || status.finished_at != 0
            || !status
                .metadata
                .is_some_and(|meta| meta.name == CONTAINER && meta.attempt == 0)
            || ![
                ("io.kubernetes.pod.uid", target.pod_uid.as_str()),
                ("io.kubernetes.pod.namespace", target.namespace.as_str()),
                ("io.kubernetes.pod.name", target.name.as_str()),
                ("io.kubernetes.container.name", CONTAINER),
            ]
            .into_iter()
            .all(|(key, expected)| status.labels.get(key).map(String::as_str) == Some(expected))
        {
            return Err(NodeExecError::RuntimeIdentity);
        }
        let info: ContainerInfo = reported
            .info
            .get("info")
            .and_then(|json| serde_json::from_str(json).ok())
            .ok_or(NodeExecError::RuntimeIdentity)?;
        if !native_id(&info.sandbox_id)
            || info.removing
            || info.pid == 0
            || info.runtime_type != RUNSC
        {
            return Err(NodeExecError::RuntimeIdentity);
        }
        let sandbox: SandboxStatusResponse = self
            .call(
                "/runtime.v1.RuntimeService/PodSandboxStatus",
                SandboxStatusRequest {
                    sandbox_id: info.sandbox_id.clone(),
                },
                INSPECT_LIMIT,
            )
            .await
            .map_err(|_| NodeExecError::RuntimeUnavailable)?;
        let sandbox = sandbox.status.ok_or(NodeExecError::RuntimeIdentity)?;
        if sandbox.id != info.sandbox_id
            || sandbox.state != SANDBOX_READY
            || sandbox.created_at <= 0
            || sandbox.runtime_handler != LOOPBACK_HANDLER
            || !sandbox.metadata.is_some_and(|meta| {
                meta.uid == target.pod_uid
                    && meta.name == target.name
                    && meta.namespace == target.namespace
            })
        {
            return Err(NodeExecError::RuntimeIdentity);
        }
        Ok(())
    }

    pub(crate) async fn execute(
        &mut self,
        target: ExecutionTarget,
        argv: Vec<String>,
        seconds: u32,
    ) -> Result<ExecSyncResponse, NodeExecError> {
        self.call(
            "/runtime.v1.RuntimeService/ExecSync",
            ExecSyncRequest {
                container_id: target.container_id,
                cmd: argv,
                timeout: i64::from(seconds),
            },
            Duration::from_secs(u64::from(seconds) + 3),
        )
        .await
        .map_err(|_| NodeExecError::Unconfirmed)
    }

    async fn call<M, N>(
        &mut self,
        path: &'static str,
        message: M,
        budget: Duration,
    ) -> Result<N, Status>
    where
        M: Message + Send + 'static,
        N: Message + Default + Send + 'static,
    {
        tokio::time::timeout(budget, async {
            self.0
                .ready()
                .await
                .map_err(|_| Status::unavailable("CRI channel unavailable"))?;
            let mut request = Request::new(message);
            request.set_timeout(budget);
            self.0
                .unary(
                    request,
                    PathAndQuery::from_static(path),
                    ProstCodec::default(),
                )
                .await
                .map(tonic::Response::into_inner)
        })
        .await
        .map_err(|_| Status::deadline_exceeded("CRI response unconfirmed"))?
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ContainerInfo {
    #[serde(rename = "sandboxID")]
    sandbox_id: String,
    runtime_type: String,
    pid: u32,
    removing: bool,
}

#[derive(Message)]
struct ContainerStatusRequest {
    #[prost(string, tag = "1")]
    container_id: String,
    #[prost(bool, tag = "2")]
    verbose: bool,
}

#[derive(Message)]
struct ContainerStatusResponse {
    #[prost(message, optional, tag = "1")]
    status: Option<ContainerStatus>,
    #[prost(map = "string, string", tag = "2")]
    info: HashMap<String, String>,
}

#[derive(Message)]
struct ContainerStatus {
    #[prost(string, tag = "1")]
    id: String,
    #[prost(message, optional, tag = "2")]
    metadata: Option<ContainerMetadata>,
    #[prost(int32, tag = "3")]
    state: i32,
    #[prost(int64, tag = "5")]
    started_at: i64,
    #[prost(int64, tag = "6")]
    finished_at: i64,
    #[prost(map = "string, string", tag = "12")]
    labels: HashMap<String, String>,
}

#[derive(Message)]
struct ContainerMetadata {
    #[prost(string, tag = "1")]
    name: String,
    #[prost(uint32, tag = "2")]
    attempt: u32,
}

#[derive(Message)]
struct SandboxStatusRequest {
    #[prost(string, tag = "1")]
    sandbox_id: String,
}

#[derive(Message)]
struct SandboxStatusResponse {
    #[prost(message, optional, tag = "1")]
    status: Option<SandboxStatus>,
}

#[derive(Message)]
struct SandboxStatus {
    #[prost(string, tag = "1")]
    id: String,
    #[prost(message, optional, tag = "2")]
    metadata: Option<SandboxMetadata>,
    #[prost(int32, tag = "3")]
    state: i32,
    #[prost(int64, tag = "4")]
    created_at: i64,
    #[prost(string, tag = "9")]
    runtime_handler: String,
}

#[derive(Message)]
struct SandboxMetadata {
    #[prost(string, tag = "1")]
    name: String,
    #[prost(string, tag = "2")]
    uid: String,
    #[prost(string, tag = "3")]
    namespace: String,
}

#[derive(Message)]
struct ExecSyncRequest {
    #[prost(string, tag = "1")]
    container_id: String,
    #[prost(string, repeated, tag = "2")]
    cmd: Vec<String>,
    #[prost(int64, tag = "3")]
    timeout: i64,
}

#[derive(Message)]
pub(crate) struct ExecSyncResponse {
    #[prost(bytes = "vec", tag = "1")]
    pub(crate) stdout: Vec<u8>,
    #[prost(bytes = "vec", tag = "2")]
    pub(crate) stderr: Vec<u8>,
    #[prost(int32, tag = "3")]
    pub(crate) exit_code: i32,
}
