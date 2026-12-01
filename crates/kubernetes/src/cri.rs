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

mod budget;
mod inventory;
mod stream;
pub(crate) use inventory::INVENTORY_LIMIT;
pub(crate) use stream::{AGENT_FRAME_LIMIT, consume_agent_stream};

use crate::{
    NativePodExit, NodeExecError,
    guard::LOOPBACK_HANDLER,
    reservation::{CONTAINER, ExecutionTarget, InventoryTarget, native_id},
};

const CONNECT_LIMIT: Duration = Duration::from_secs(3);
const INSPECT_LIMIT: Duration = Duration::from_secs(4);
pub(crate) const OUTPUT_LIMIT: usize = 1024 * 1024;
const RUNSC: &str = "io.containerd.runsc.v1";
const CONTAINER_RUNNING: i32 = 1;
const CONTAINER_EXITED: i32 = 2;
const SANDBOX_READY: i32 = 0;
const SANDBOX_NOTREADY: i32 = 1;

#[derive(Clone, Copy)]
enum RuntimeFlavor {
    Gvisor,
    #[cfg(target_arch = "x86_64")]
    KataQemu,
    #[cfg(target_arch = "x86_64")]
    KataGuard,
}

impl RuntimeFlavor {
    fn containerd_runtime(self) -> &'static str {
        match self {
            Self::Gvisor => RUNSC,
            #[cfg(target_arch = "x86_64")]
            Self::KataQemu | Self::KataGuard => "io.containerd.kata-qemu-runtime-rs.v2",
        }
    }

    fn handler(self) -> &'static str {
        match self {
            Self::Gvisor => LOOPBACK_HANDLER,
            #[cfg(target_arch = "x86_64")]
            Self::KataQemu | Self::KataGuard => crate::reservation::KATA_QEMU_HANDLER,
        }
    }

    fn container(self) -> &'static str {
        match self {
            #[cfg(target_arch = "x86_64")]
            Self::KataGuard => crate::guard::KATA_GUARD_NAME,
            _ => CONTAINER,
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KataSandbox {
    pub(crate) id: String,
    pub(crate) netns: Option<String>,
    pub(crate) ipv4: Option<std::net::Ipv4Addr>,
}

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
        self.running_container(target).await.map(|_| ())
    }

    pub(crate) async fn check_volume_mounts(
        &mut self,
        target: &ExecutionTarget,
        bindings: &[crate::KubernetesVolumeMount],
    ) -> Result<(), NodeExecError> {
        let info = self.running_container(target).await?;
        let spec: RuntimeMountSpec =
            serde_json::from_value(info.runtime_spec.ok_or(NodeExecError::Unconfirmed)?)
                .map_err(|_| NodeExecError::Unconfirmed)?;
        let mounts: Vec<_> = spec
            .mounts
            .iter()
            .filter(|m| {
                m.destination == "/workspace/volumes"
                    || m.destination.starts_with("/workspace/volumes/")
            })
            .collect();
        if mounts.len() != bindings.len()
            || !bindings.iter().all(|binding| {
                let destination = binding.workspace_path();
                let source = crate::volume::node::published_mount_path(
                    &target.pod_uid,
                    &binding.persistent_volume,
                );
                let access = if binding.read_only { "ro" } else { "rw" };
                let mut at_destination = mounts.iter().filter(|m| m.destination == destination);
                at_destination.next().is_some_and(|m| {
                    m.source == source
                        && m.kind == "bind"
                        && m.options.len() == 3
                        && ["rbind", "rprivate", access]
                            .iter()
                            .all(|required| m.options.iter().any(|option| option == required))
                }) && at_destination.next().is_none()
            })
        {
            return Err(NodeExecError::Unconfirmed);
        }
        Ok(())
    }

    pub(crate) async fn check_agent_target(
        &mut self,
        target: &ExecutionTarget,
    ) -> Result<(), NodeExecError> {
        let info = self.running_container(target).await?;
        if let Some(expected) = target.host_budget {
            budget::confirm(info.pid, &target.pod_uid, &info.sandbox_id, expected).await?;
        }
        Ok(())
    }

    async fn running_container(
        &mut self,
        target: &ExecutionTarget,
    ) -> Result<ContainerInfo, NodeExecError> {
        let (status, info) = self
            .exact_container(
                &target.namespace,
                &target.name,
                &target.pod_uid,
                &target.container_id,
                RuntimeFlavor::Gvisor,
            )
            .await?;
        if status.state != CONTAINER_RUNNING
            || status.started_at <= 0
            || status.finished_at != 0
            || info.pid == 0
            || self
                .sandbox_state(
                    &target.namespace,
                    &target.name,
                    &target.pod_uid,
                    &info.sandbox_id,
                    RuntimeFlavor::Gvisor,
                )
                .await?
                != SANDBOX_READY
        {
            return Err(NodeExecError::RuntimeIdentity);
        }
        Ok(info)
    }

    pub(crate) async fn confirm_exit(
        &mut self,
        target: &InventoryTarget,
        exit: &NativePodExit,
    ) -> Result<(), NodeExecError> {
        let uid = target.pod_uid.to_string();
        let (status, info) = self
            .exact_container(
                &target.namespace,
                &target.allocation,
                &uid,
                &exit.container_id,
                RuntimeFlavor::Gvisor,
            )
            .await?;
        if status.state != CONTAINER_EXITED
            || status.started_at <= 0
            || status.finished_at < status.started_at
            || status.finished_at / 1_000_000_000 != exit.finished_at.timestamp()
            || status.exit_code != exit.exit_code
            || self
                .sandbox_state(
                    &target.namespace,
                    &target.allocation,
                    &uid,
                    &info.sandbox_id,
                    RuntimeFlavor::Gvisor,
                )
                .await?
                != SANDBOX_NOTREADY
            || !self.terminal_inventory(target).await?
        {
            return Err(NodeExecError::Unconfirmed);
        }
        Ok(())
    }

    #[cfg(target_arch = "x86_64")]
    pub(crate) async fn running_kata_sandbox(
        &mut self,
        namespace: &str,
        name: &str,
        uid: &str,
        container_id: &str,
        guard: bool,
    ) -> Result<KataSandbox, NodeExecError> {
        let flavor = if guard {
            RuntimeFlavor::KataGuard
        } else {
            RuntimeFlavor::KataQemu
        };
        let (status, info) = self
            .exact_container(namespace, name, uid, container_id, flavor)
            .await?;
        if status.state != CONTAINER_RUNNING || status.started_at <= 0 || status.finished_at != 0 {
            return Err(NodeExecError::RuntimeIdentity);
        }
        let (current, extra) = self
            .sandbox_snapshot(namespace, name, uid, &info.sandbox_id, flavor, guard)
            .await?;
        if current.state != SANDBOX_READY {
            return Err(NodeExecError::RuntimeIdentity);
        }
        let netns = if guard {
            let details: serde_json::Value = extra
                .get("info")
                .and_then(|data| serde_json::from_str(data).ok())
                .ok_or(NodeExecError::RuntimeIdentity)?;
            let entries = details
                .pointer("/runtimeSpec/linux/namespaces")
                .and_then(serde_json::Value::as_array)
                .ok_or(NodeExecError::RuntimeIdentity)?;
            let mut networks = entries.iter().filter(|entry| entry["type"] == "network");
            let path = networks
                .next()
                .and_then(|entry| entry["path"].as_str())
                .filter(|_| networks.next().is_none())
                .ok_or(NodeExecError::RuntimeIdentity)?;
            Some(path.into())
        } else {
            None
        };
        Ok(KataSandbox {
            id: info.sandbox_id,
            netns,
            ipv4: current
                .network
                .filter(|network| network.additional_ips.is_empty())
                .and_then(|network| network.ip.parse().ok()),
        })
    }

    async fn exact_container(
        &mut self,
        namespace: &str,
        name: &str,
        uid: &str,
        container_id: &str,
        flavor: RuntimeFlavor,
    ) -> Result<(ContainerStatus, ContainerInfo), NodeExecError> {
        let reported: ContainerStatusResponse = self
            .call(
                "/runtime.v1.RuntimeService/ContainerStatus",
                ContainerStatusRequest {
                    container_id: container_id.to_owned(),
                    verbose: true,
                },
                INSPECT_LIMIT,
            )
            .await
            .map_err(|_| NodeExecError::RuntimeUnavailable)?;
        let status = reported.status.ok_or(NodeExecError::RuntimeIdentity)?;
        let container = flavor.container();
        if status.id != container_id
            || !status
                .metadata
                .as_ref()
                .is_some_and(|meta| meta.name == container && meta.attempt == 0)
            || ![
                ("io.kubernetes.pod.uid", uid),
                ("io.kubernetes.pod.namespace", namespace),
                ("io.kubernetes.pod.name", name),
                ("io.kubernetes.container.name", container),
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
            || info.runtime_type != flavor.containerd_runtime()
        {
            return Err(NodeExecError::RuntimeIdentity);
        }
        Ok((status, info))
    }

    async fn sandbox_state(
        &mut self,
        namespace: &str,
        name: &str,
        uid: &str,
        sandbox_id: &str,
        flavor: RuntimeFlavor,
    ) -> Result<i32, NodeExecError> {
        self.sandbox_snapshot(namespace, name, uid, sandbox_id, flavor, false)
            .await
            .map(|(status, _)| status.state)
    }

    async fn sandbox_snapshot(
        &mut self,
        namespace: &str,
        name: &str,
        uid: &str,
        sandbox_id: &str,
        flavor: RuntimeFlavor,
        verbose: bool,
    ) -> Result<(SandboxStatus, HashMap<String, String>), NodeExecError> {
        let snapshot: SandboxStatusResponse = self
            .call(
                "/runtime.v1.RuntimeService/PodSandboxStatus",
                SandboxStatusRequest {
                    sandbox_id: sandbox_id.to_owned(),
                    verbose,
                },
                INSPECT_LIMIT,
            )
            .await
            .map_err(|_| NodeExecError::RuntimeUnavailable)?;
        let sandbox = snapshot.status.ok_or(NodeExecError::RuntimeIdentity)?;
        if sandbox.id != sandbox_id
            || sandbox.created_at <= 0
            || sandbox.runtime_handler != flavor.handler()
            || !sandbox.metadata.as_ref().is_some_and(|meta| {
                meta.uid == uid && meta.name == name && meta.namespace == namespace
            })
        {
            return Err(NodeExecError::RuntimeIdentity);
        }
        Ok((sandbox, snapshot.info))
    }

    pub(crate) async fn execute(
        &mut self,
        target: ExecutionTarget,
        argv: Vec<String>,
        seconds: u32,
    ) -> Result<ExecSyncResponse, NodeExecError> {
        self.execute_container(target.container_id, argv, seconds)
            .await
    }

    #[cfg(target_arch = "x86_64")]
    pub(crate) async fn check_kata_guard_ready(
        &mut self,
        container_id: String,
    ) -> Result<(), NodeExecError> {
        self.kata_guard_reply(container_id, "kata-ready", b"kata-start-ready\n")
            .await
    }

    #[cfg(target_arch = "x86_64")]
    pub(crate) async fn authorize_kata_guard(
        &mut self,
        container_id: String,
    ) -> Result<(), NodeExecError> {
        self.kata_guard_reply(container_id, "kata-authorize", b"kata-start-authorized\n")
            .await
    }

    #[cfg(target_arch = "x86_64")]
    async fn kata_guard_reply(
        &mut self,
        container_id: String,
        action: &str,
        expected: &[u8],
    ) -> Result<(), NodeExecError> {
        let reply = self
            .execute_container(
                container_id,
                vec![crate::guard::GUARD_COMMAND.into(), action.into()],
                5,
            )
            .await?;
        if reply.exit_code != 0 || reply.stdout != expected || !reply.stderr.is_empty() {
            return Err(NodeExecError::Unconfirmed);
        }
        Ok(())
    }

    async fn execute_container(
        &mut self,
        container_id: String,
        argv: Vec<String>,
        seconds: u32,
    ) -> Result<ExecSyncResponse, NodeExecError> {
        self.call(
            "/runtime.v1.RuntimeService/ExecSync",
            ExecSyncRequest {
                container_id,
                cmd: argv,
                timeout: i64::from(seconds),
            },
            Duration::from_secs(u64::from(seconds) + 3),
        )
        .await
        .map_err(|_| NodeExecError::Unconfirmed)
    }

    /// Reserve a one-use stream; this does not launch the process. The only
    /// command available on this channel is the trusted agent's stdio bridge.
    pub(crate) async fn agent_endpoint(
        &mut self,
        container_id: &str,
    ) -> Result<String, NodeExecError> {
        if !native_id(container_id) {
            return Err(NodeExecError::RuntimeIdentity);
        }
        let reply: ExecResponse = self
            .call(
                "/runtime.v1.RuntimeService/Exec",
                ExecRequest {
                    container_id: container_id.to_owned(),
                    cmd: vec![crate::supervisor::AGENT_BINARY.into(), "rpc".into()],
                    tty: false,
                    stdin: true,
                    stdout: true,
                    stderr: true,
                },
                INSPECT_LIMIT,
            )
            .await
            .map_err(|_| NodeExecError::RuntimeUnavailable)?;
        Ok(reply.url)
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
    runtime_spec: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct RuntimeMountSpec {
    #[serde(default)]
    mounts: Vec<RuntimeMount>,
}

#[derive(Deserialize)]
struct RuntimeMount {
    destination: String,
    #[serde(default)]
    source: String,
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    options: Vec<String>,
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
    #[prost(int32, tag = "7")]
    exit_code: i32,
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
    #[prost(bool, tag = "2")]
    verbose: bool,
}

#[derive(Message)]
struct SandboxStatusResponse {
    #[prost(message, optional, tag = "1")]
    status: Option<SandboxStatus>,
    #[prost(map = "string, string", tag = "2")]
    info: HashMap<String, String>,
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
    #[prost(message, optional, tag = "5")]
    network: Option<SandboxNetwork>,
    #[prost(string, tag = "9")]
    runtime_handler: String,
}

#[derive(Message)]
struct SandboxNetwork {
    #[prost(string, tag = "1")]
    ip: String,
    #[prost(message, repeated, tag = "2")]
    additional_ips: Vec<SandboxIp>,
}

#[derive(Message)]
struct SandboxIp {
    #[prost(string, tag = "1")]
    ip: String,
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

#[derive(Message)]
struct ExecRequest {
    #[prost(string, tag = "1")]
    container_id: String,
    #[prost(string, repeated, tag = "2")]
    cmd: Vec<String>,
    #[prost(bool, tag = "3")]
    tty: bool,
    #[prost(bool, tag = "4")]
    stdin: bool,
    #[prost(bool, tag = "5")]
    stdout: bool,
    #[prost(bool, tag = "6")]
    stderr: bool,
}

#[derive(Message)]
struct ExecResponse {
    #[prost(string, tag = "1")]
    url: String,
}
