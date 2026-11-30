use std::collections::BTreeMap;

use k8s_openapi::{
    api::core::v1::{Container, ResourceRequirements},
    apimachinery::pkg::api::resource::Quantity,
};
use serde::{Deserialize, Serialize};

use crate::reservation::restricted_container;

pub(crate) const LOOPBACK_HANDLER: &str = "runsc-loopback";
pub(crate) const GUARD_NAME: &str = "goldenhoop-runtime-guard";
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(crate) const KATA_GUARD_NAME: &str = "goldenhoop-kata-start-guard";
pub(crate) const GUARD_COMMAND: &str = "/goldenhoop-kube-guard";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GvisorLoopback {
    pub runtime_class: String,
    /// Digest-pinned image built from the trusted runtime guard source.
    pub guard_image: String,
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
