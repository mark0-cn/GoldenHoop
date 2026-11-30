//! Fixed Kata operations over the existing mutually authenticated channel.
use std::path::PathBuf;

use serde::Serialize;

use super::*;
use crate::{
    KataVmBinding, KataVmWitness,
    reservation::{KataNodeKey, native_id},
};

pub(super) const KATA_METHOD: &str = "/goldenhoop.node.v1.NodeExecution/Kata";
pub(super) const KATA_FRAME: usize = 4096;
const KATA_BUDGET: Duration = Duration::from_secs(29);

#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub(crate) enum KataStep {
    Prepare = 1,
    Authorize = 2,
    Started = 3,
    Collect = 4,
}

pub(crate) enum KataReply {
    Prepared(Box<KataVmBinding>),
    Authorized,
    Started(String),
    Collected,
}

/// Host installation paths are configured on the worker and never carried
/// in a controller RPC, Pod, or guest response.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KataNodeConfiguration {
    pub(crate) qemu_binary: PathBuf,
    pub(crate) shim_binary: PathBuf,
    pub(crate) guest_image: PathBuf,
}

#[derive(Message)]
pub(super) struct KataCall {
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
    pub(super) allocation_uid: String,
    #[prost(string, tag = "8")]
    pub(super) version: String,
    #[prost(uint64, tag = "9")]
    pub(super) generation: u64,
    #[prost(string, tag = "10")]
    pub(super) pod_uid: String,
    #[prost(enumeration = "KataStep", tag = "11")]
    pub(super) step: i32,
}

#[derive(Message)]
pub(super) struct KataAnswer {
    #[prost(string, tag = "1")]
    pub(super) request_id: String,
    #[prost(string, tag = "2")]
    pub(super) allocation_uid: String,
    #[prost(string, tag = "3")]
    pub(super) pod_uid: String,
    #[prost(string, tag = "4")]
    pub(super) version: String,
    #[prost(uint64, tag = "5")]
    pub(super) generation: u64,
    #[prost(string, tag = "6")]
    pub(super) node: String,
    #[prost(bytes = "vec", tag = "7")]
    pub(super) receipt: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) enum KataReceipt {
    Prepared(Box<KataVmWitness>),
    Authorized,
    Started(String),
    Collected,
}

impl NodeRouter {
    pub(crate) async fn kata(
        &self,
        key: &KataNodeKey,
        step: KataStep,
        binding: Option<&KataVmBinding>,
    ) -> Result<KataReply, RouteError> {
        let scope = &self.reader.scope;
        let profile = scope
            .kata_detached
            .as_ref()
            .ok_or(RouteError::Configuration)?;
        let destination = self.nodes.get(&key.node).ok_or(RouteError::Placement)?;
        let certificate_sha256 = hex::encode(destination.pin);
        let matches = |vm: &KataVmWitness| {
            vm.identifies(
                scope,
                &key.node,
                &key.allocation,
                key.pod_uid,
                &profile.runtime_class,
            )
        };
        if binding.is_none() != (step == KataStep::Prepare)
            || binding.is_some_and(|proof| {
                proof.certificate_sha256 != certificate_sha256 || !matches(&proof.vm)
            })
        {
            return Err(RouteError::Denied);
        }
        let channel = destination.connect(Arc::clone(&self.tls)).await?;
        let mut grpc = Grpc::new(channel)
            .max_encoding_message_size(KATA_FRAME)
            .max_decoding_message_size(KATA_FRAME);
        timeout(CONNECT_BUDGET, grpc.ready())
            .await
            .map_err(|_| RouteError::Connection)?
            .map_err(|_| RouteError::Connection)?;
        let request_id = Uuid::new_v4().to_string();
        let uid = key.pod_uid.to_string();
        let mut request = Request::new(KataCall {
            request_id: request_id.clone(),
            installation_id: scope.installation_id.to_string(),
            namespace: scope.namespace.clone(),
            namespace_uid: scope.namespace_uid.clone(),
            node: key.node.clone(),
            allocation: key.allocation.clone(),
            allocation_uid: key.allocation_uid.clone(),
            version: key.version.clone(),
            generation: key.generation,
            pod_uid: uid.clone(),
            step: step as i32,
        });
        request.set_timeout(KATA_BUDGET);
        let answer: KataAnswer = timeout(
            KATA_BUDGET,
            grpc.unary(
                request,
                PathAndQuery::from_static(KATA_METHOD),
                ProstCodec::default(),
            ),
        )
        .await
        .map_err(|_| RouteError::ObservationUnconfirmed)?
        .map_err(|status| match status.code() {
            Code::PermissionDenied | Code::FailedPrecondition | Code::InvalidArgument => {
                RouteError::Denied
            }
            Code::ResourceExhausted => RouteError::Busy,
            _ => RouteError::ObservationUnconfirmed,
        })?
        .into_inner();
        if answer.request_id != request_id
            || answer.allocation_uid != key.allocation_uid
            || answer.pod_uid != uid
            || answer.version != key.version
            || answer.generation != key.generation
            || answer.node != key.node
        {
            return Err(RouteError::ObservationUnconfirmed);
        }
        let receipt: KataReceipt = serde_json::from_slice(&answer.receipt)
            .map_err(|_| RouteError::ObservationUnconfirmed)?;
        match (step, receipt) {
            (KataStep::Prepare, KataReceipt::Prepared(vm)) if matches(&vm) => {
                Ok(KataReply::Prepared(Box::new(KataVmBinding {
                    vm: *vm,
                    certificate_sha256,
                })))
            }
            (KataStep::Authorize, KataReceipt::Authorized) => Ok(KataReply::Authorized),
            (KataStep::Started, KataReceipt::Started(id))
                if native_id(&id)
                    && binding.is_some_and(|proof| proof.vm.init_container_id != id) =>
            {
                Ok(KataReply::Started(id))
            }
            (KataStep::Collect, KataReceipt::Collected) => Ok(KataReply::Collected),
            _ => Err(RouteError::ObservationUnconfirmed),
        }
    }
}
