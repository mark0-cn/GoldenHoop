//! Durable identities shared by the operator and the authenticated node.
use std::net::Ipv4Addr;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KataVmWitness {
    pub(crate) installation_id: Uuid,
    #[schemars(length(min = 1, max = 128))]
    pub(crate) namespace_uid: String,
    #[schemars(length(min = 1, max = 253))]
    pub(crate) node: String,
    #[schemars(length(min = 1, max = 253))]
    pub(crate) pod: String,
    pub(crate) pod_uid: Uuid,
    #[schemars(length(min = 1, max = 253))]
    pub(crate) runtime_class: String,
    #[schemars(length(min = 1, max = 128))]
    pub(crate) runtime_class_uid: String,
    #[schemars(length(min = 64, max = 64))]
    pub(crate) runtime_id: String,
    #[schemars(length(min = 64, max = 64))]
    pub(crate) sandbox_id: String,
    #[schemars(length(min = 64, max = 64))]
    pub(crate) init_container_id: String,
    pub(crate) qemu_pid: u32,
    pub(crate) qemu_start_ticks: u64,
    pub(crate) shim_pid: u32,
    pub(crate) shim_start_ticks: u64,
    pub(crate) network: CniLease,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CniLease {
    pub(crate) namespace: Uuid,
    #[schemars(with = "String", length(min = 7, max = 15))]
    pub(crate) address: Ipv4Addr,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KataVmBinding {
    pub(crate) vm: KataVmWitness,
    #[schemars(length(min = 64, max = 64))]
    pub(crate) certificate_sha256: String,
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum KataCollection {
    Unbound,
    Native,
}
