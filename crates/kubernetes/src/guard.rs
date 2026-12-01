use std::collections::BTreeMap;

use k8s_openapi::{
    api::core::v1::{Container, ResourceRequirements},
    apimachinery::pkg::api::resource::Quantity,
};
use serde::{Deserialize, Serialize};

use crate::reservation::restricted_container;

pub(crate) const LOOPBACK_HANDLER: &str = "runsc-loopback";
pub(crate) const GUARD_NAME: &str = "goldenhoop-runtime-guard";
pub(crate) const KATA_GUARD_NAME: &str = "goldenhoop-kata-start-guard";
pub(crate) const GUARD_COMMAND: &str = "/goldenhoop-kube-guard";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GvisorLoopback {
    pub runtime_class: String,
    /// Digest-pinned image built from the trusted runtime guard source.
    pub guard_image: String,
}

/// Administrator-selected profile for a guarded, disconnected Kata Pod.
/// The reservation remains unscheduled until a native startup route is installed.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct KataDetached {
    pub runtime_class: String,
    pub guard_image: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<KataAgent>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct KataAgent {
    pub image: String,
    pub guest_task_limit: u32,
}

pub(crate) fn kata_init_container(image: &str) -> Container {
    Container {
        name: KATA_GUARD_NAME.into(),
        args: Some(vec!["kata-hold".into()]),
        ..init_container(image)
    }
}

pub(crate) fn init_container(image: &str) -> Container {
    let limits = BTreeMap::from([
        ("cpu".into(), Quantity("50m".into())),
        ("memory".into(), Quantity("32Mi".into())),
    ]);
    Container {
        name: GUARD_NAME.into(),
        image: Some(image.into()),
        image_pull_policy: Some("IfNotPresent".into()),
        command: Some(vec![GUARD_COMMAND.into()]),
        resources: Some(ResourceRequirements {
            requests: Some(limits.clone()),
            limits: Some(limits),
            ..Default::default()
        }),
        security_context: Some(restricted_container()),
        termination_message_path: Some("/dev/termination-log".into()),
        termination_message_policy: Some("File".into()),
        ..Default::default()
    }
}
