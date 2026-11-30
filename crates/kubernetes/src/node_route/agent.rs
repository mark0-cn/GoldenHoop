use goldenhoop_protocol::{AgentReply, AgentRequest};

use super::*;
use crate::cri::AGENT_FRAME_LIMIT;

pub(super) const AGENT_METHOD: &str = "/goldenhoop.node.v1.NodeExecution/Agent";
pub(super) const AGENT_ENVELOPE: usize = AGENT_FRAME_LIMIT + 4096;
const AGENT_ROUTE_BUDGET: Duration = Duration::from_secs(38);
pub(super) const AGENT_STREAM_BUDGET: Duration = Duration::from_secs(15);

impl NodeRouter {
    /// Call the existing agent protocol on the original supervised Pod.
    /// A lost native or private RPC reply is never replayed by this transport.
    pub async fn agent_rpc(
        &self,
        allocation: &str,
        pod_uid: Uuid,
        request: &AgentRequest,
    ) -> Result<AgentReply, RouteError> {
        let payload = serde_json::to_vec(request).map_err(|_| RouteError::Intent)?;
        if payload.len() >= AGENT_FRAME_LIMIT {
            return Err(RouteError::OutputLimit);
        }
        let uid = pod_uid.to_string();
        let target = timeout(PLACEMENT_BUDGET, self.reader.agent_target(allocation, &uid))
            .await
            .map_err(|_| RouteError::Placement)?
            .map_err(|_| RouteError::Placement)?;
        let destination = self.nodes.get(&target.node).ok_or(RouteError::Placement)?;
        if !target
            .binding
            .as_ref()
            .is_some_and(|binding| binding.certificate_sha256 == hex::encode(destination.pin))
        {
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
            namespace: target.namespace,
            namespace_uid: self.reader.scope.namespace_uid.clone(),
            node: target.node,
            allocation: allocation.to_owned(),
            pod_uid: uid.clone(),
            container_id: target.container_id.clone(),
            payload,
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
            || response.pod_uid != uid
            || response.container_id != target.container_id
            || response.payload.len() >= AGENT_FRAME_LIMIT
        {
            return Err(RouteError::AgentUnconfirmed);
        }
        serde_json::from_slice(&response.payload).map_err(|_| RouteError::AgentUnconfirmed)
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
}
