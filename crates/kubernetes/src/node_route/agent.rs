use goldenhoop_protocol::{AgentReply, AgentRequest};

use super::*;
use crate::cri::AGENT_FRAME_LIMIT;

pub(super) const AGENT_METHOD: &str = "/goldenhoop.node.v1.NodeExecution/Agent";
pub(super) const AGENT_ENVELOPE: usize = AGENT_FRAME_LIMIT + 4096;
const AGENT_ROUTE_BUDGET: Duration = Duration::from_secs(38);
pub(super) const AGENT_STREAM_BUDGET: Duration = Duration::from_secs(15);

struct AgentDestination {
    node: String,
    allocation_uid: String,
    container_id: String,
    certificate_sha256: String,
    kata_version: String,
}

type KataMatch<'a> = (&'a crate::KataVmBinding, &'a str, Uuid);

impl NodeRouter {
    /// Call the existing agent protocol on the original supervised Pod.
    /// A lost native or private RPC reply is never replayed by this transport.
    pub async fn agent_rpc(
        &self,
        allocation: &str,
        pod_uid: Uuid,
        request: &AgentRequest,
    ) -> Result<AgentReply, RouteError> {
        self.agent_rpc_checked(allocation, None, pod_uid, request, false, None)
            .await
    }

    /// Route supported requests only to the original released Kata supervisor.
    #[cfg(target_arch = "x86_64")]
    pub async fn kata_agent_rpc(
        &self,
        allocation: &str,
        pod_uid: Uuid,
        request: &AgentRequest,
    ) -> Result<AgentReply, RouteError> {
        self.agent_rpc_checked(allocation, None, pod_uid, request, true, None)
            .await
    }

    #[cfg(feature = "runtime")]
    pub(crate) async fn agent_rpc_bound(
        &self,
        receipt: &crate::AllocationReceipt,
        pod_uid: Uuid,
        request: &AgentRequest,
    ) -> Result<AgentReply, RouteError> {
        if receipt.installation_id != self.reader.scope.installation_id
            || receipt.namespace_uid != self.reader.scope.namespace_uid
        {
            return Err(RouteError::Denied);
        }
        self.agent_rpc_checked(
            &receipt.allocation,
            Some(&receipt.allocation_uid),
            pod_uid,
            request,
            false,
            None,
        )
        .await
    }

    #[cfg(all(feature = "runtime", target_arch = "x86_64"))]
    pub(crate) async fn kata_agent_rpc_bound(
        &self,
        receipt: &crate::AllocationReceipt,
        pod_uid: Uuid,
        binding: &crate::KataVmBinding,
        container: &str,
        request: &AgentRequest,
    ) -> Result<AgentReply, RouteError> {
        if receipt.installation_id != self.reader.scope.installation_id
            || receipt.namespace_uid != self.reader.scope.namespace_uid
        {
            return Err(RouteError::Denied);
        }
        self.agent_rpc_checked(
            &receipt.allocation,
            Some(&receipt.allocation_uid),
            pod_uid,
            request,
            true,
            Some((binding, container, receipt.submission_id)),
        )
        .await
    }

    #[cfg(feature = "runtime")]
    pub(crate) async fn supervised_terminal(
        &self,
        receipt: &crate::AllocationReceipt,
        uid: Uuid,
    ) -> Result<bool, RouteError> {
        timeout(
            PLACEMENT_BUDGET,
            self.reader.supervised_terminal(receipt, uid),
        )
        .await
        .map_err(|_| RouteError::Placement)?
        .map_err(|_| RouteError::Placement)
    }

    async fn agent_rpc_checked(
        &self,
        allocation: &str,
        expected_allocation_uid: Option<&str>,
        pod_uid: Uuid,
        request: &AgentRequest,
        require_kata: bool,
        expected_kata: Option<KataMatch<'_>>,
    ) -> Result<AgentReply, RouteError> {
        let payload = serde_json::to_vec(request).map_err(|_| RouteError::Intent)?;
        if payload.len() >= AGENT_FRAME_LIMIT {
            return Err(RouteError::OutputLimit);
        }
        let uid = pod_uid.to_string();
        let target = timeout(
            PLACEMENT_BUDGET,
            self.agent_destination(allocation, pod_uid, require_kata, expected_kata),
        )
        .await
        .map_err(|_| RouteError::Placement)??;
        if expected_allocation_uid.is_some_and(|id| target.allocation_uid != id) {
            return Err(RouteError::Denied);
        }
        let destination = self.nodes.get(&target.node).ok_or(RouteError::Placement)?;
        if target.certificate_sha256 != hex::encode(destination.pin) {
            return Err(RouteError::Denied);
        }
        let channel = destination.connect(Arc::clone(&self.tls)).await?;
        let mut grpc = Grpc::new(channel)
            .max_encoding_message_size(AGENT_ENVELOPE)
            .max_decoding_message_size(AGENT_ENVELOPE);
        timeout(CONNECT_BUDGET, grpc.ready())
            .await
            .map_err(|_| RouteError::Connection)?
            .map_err(|_| RouteError::Connection)?;
        let request_id = Uuid::new_v4().to_string();
        let mut message = Request::new(AgentCall {
            request_id: request_id.clone(),
            installation_id: self.reader.scope.installation_id.to_string(),
            namespace: self.reader.scope.namespace.clone(),
            namespace_uid: self.reader.scope.namespace_uid.clone(),
            node: target.node,
            allocation: allocation.to_owned(),
            allocation_uid: target.allocation_uid.clone(),
            pod_uid: uid.clone(),
            container_id: target.container_id.clone(),
            payload,
            require_kata,
            kata_version: target.kata_version,
        });
        message.set_timeout(AGENT_ROUTE_BUDGET);
        let response: AgentAnswer = timeout(
            AGENT_ROUTE_BUDGET,
            grpc.unary(
                message,
                PathAndQuery::from_static(AGENT_METHOD),
                ProstCodec::default(),
            ),
        )
        .await
        .map_err(|_| RouteError::AgentUnconfirmed)?
        .map_err(|status| match status.code() {
            Code::PermissionDenied | Code::FailedPrecondition | Code::InvalidArgument => {
                RouteError::Denied
            }
            Code::ResourceExhausted => RouteError::Busy,
            Code::OutOfRange => RouteError::OutputLimit,
            _ => RouteError::AgentUnconfirmed,
        })?
        .into_inner();
        if response.request_id != request_id
            || response.allocation_uid != target.allocation_uid
            || response.pod_uid != uid
            || response.container_id != target.container_id
            || response.payload.len() >= AGENT_FRAME_LIMIT
        {
            return Err(RouteError::AgentUnconfirmed);
        }
        serde_json::from_slice(&response.payload).map_err(|_| RouteError::AgentUnconfirmed)
    }

    async fn agent_destination(
        &self,
        allocation: &str,
        pod_uid: Uuid,
        require_kata: bool,
        expected_kata: Option<KataMatch<'_>>,
    ) -> Result<AgentDestination, RouteError> {
        if !require_kata && expected_kata.is_some() {
            return Err(RouteError::Denied);
        }
        if require_kata {
            #[cfg(target_arch = "x86_64")]
            {
                let target = self
                    .reader
                    .kata_agent_target(allocation, pod_uid)
                    .await
                    .map_err(|_| RouteError::Placement)?;
                if expected_kata.is_some_and(|(binding, container, submission)| {
                    &target.binding != binding
                        || target.container_id != container
                        || target.submission_id != Some(submission)
                }) {
                    return Err(RouteError::Denied);
                }
                return Ok(AgentDestination {
                    node: target.key.node,
                    allocation_uid: target.key.allocation_uid,
                    container_id: target.container_id,
                    certificate_sha256: target.binding.certificate_sha256,
                    kata_version: target.key.version,
                });
            }
            #[cfg(not(target_arch = "x86_64"))]
            return Err(RouteError::Denied);
        }
        let target = self
            .reader
            .agent_target(allocation, &pod_uid.to_string())
            .await
            .map_err(|_| RouteError::Placement)?;
        Ok(AgentDestination {
            node: target.node,
            allocation_uid: target.allocation_uid,
            container_id: target.container_id,
            certificate_sha256: target.binding.ok_or(RouteError::Denied)?.certificate_sha256,
            kata_version: String::new(),
        })
    }
}

#[derive(Message)]
pub(super) struct AgentCall {
    #[prost(string, tag = "1")]
    pub(super) request_id: String,
    #[prost(string, tag = "2")]
    pub(super) installation_id: String,
    #[prost(string, tag = "3")]
    pub(super) namespace: String,
    #[prost(string, tag = "4")]
    pub(super) namespace_uid: String,
    #[prost(string, tag = "5")]
    pub(super) node: String,
    #[prost(string, tag = "6")]
    pub(super) allocation: String,
    #[prost(string, tag = "7")]
    pub(super) pod_uid: String,
    #[prost(string, tag = "8")]
    pub(super) container_id: String,
    #[prost(bytes = "vec", tag = "9")]
    pub(super) payload: Vec<u8>,
    #[prost(string, tag = "10")]
    pub(super) allocation_uid: String,
    #[prost(bool, tag = "11")]
    pub(super) require_kata: bool,
    #[prost(string, tag = "12")]
    pub(super) kata_version: String,
}

#[derive(Message)]
pub(super) struct AgentAnswer {
    #[prost(string, tag = "1")]
    pub(super) request_id: String,
    #[prost(string, tag = "2")]
    pub(super) pod_uid: String,
    #[prost(string, tag = "3")]
    pub(super) container_id: String,
    #[prost(bytes = "vec", tag = "4")]
    pub(super) payload: Vec<u8>,
    #[prost(string, tag = "5")]
    pub(super) allocation_uid: String,
}
