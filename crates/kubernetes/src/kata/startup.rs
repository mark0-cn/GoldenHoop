//! The trusted init is the only container allowed to run before this check.
use std::{fs, os::unix::fs::MetadataExt, path::Path};

use k8s_openapi::api::core::v1::{ContainerStatus, Pod};
use serde::Deserialize;
use tokio::process::Command;

use crate::{
    KataVmWitness,
    guard::{GUARD_COMMAND, KATA_GUARD_NAME},
    reservation::{CONTAINER, USER, native_id, restricted_container},
    supervisor::{AGENT_ANNOTATION, AGENT_MODE},
};

pub(super) fn started_workload(pod: &Pod, original: &KataVmWitness) -> Option<String> {
    if pod.metadata.uid.as_deref() != Some(original.pod_uid.to_string().as_str())
        || pod.metadata.deletion_timestamp.is_some()
    {
        return None;
    }
    let status = pod
        .status
        .as_ref()
        .filter(|status| status.phase.as_deref() == Some("Running"))?;
    let [guard] = status.init_container_statuses.as_deref()? else {
        return None;
    };
    let guard_id = guard
        .container_id
        .as_deref()?
        .strip_prefix("containerd://")?;
    let exited = guard.state.as_ref()?.terminated.as_ref()?;
    if guard.name != KATA_GUARD_NAME
        || guard.restart_count != 0
        || guard_id != original.init_container_id
        || exited.exit_code != 0
        || exited.container_id.as_deref() != guard.container_id.as_deref()
    {
        return None;
    }
    let [workload] = status.container_statuses.as_deref()? else {
        return None;
    };
    if workload.name != CONTAINER
        || !workload.ready
        || workload.restart_count != 0
        || workload.state.as_ref()?.running.is_none()
    {
        return None;
    }
    workload
        .container_id
        .as_deref()?
        .strip_prefix("containerd://")
        .filter(|id| native_id(id) && *id != original.init_container_id)
        .map(str::to_owned)
}

use super::{
    KataObservationError,
    collection::namespace_id,
    host::{VerifiedVm, detached_qemu, executable},
};

pub(super) fn held_init<'a>(pod: &'a Pod, image: &str) -> Option<&'a ContainerStatus> {
    let spec = pod.spec.as_ref()?;
    let status = pod.status.as_ref()?;
    if status.phase.as_deref() != Some("Pending")
        || spec.restart_policy.as_deref() != Some("Never")
        || spec.automount_service_account_token != Some(false)
        || spec.host_network == Some(true)
        || spec.host_pid == Some(true)
        || spec.host_ipc == Some(true)
        || spec.share_process_namespace == Some(true)
        || spec
            .ephemeral_containers
            .as_ref()
            .is_some_and(|v| !v.is_empty())
        || !matches!(spec.containers.as_slice(), [workload] if workload.name == CONTAINER)
        || !status
            .container_statuses
            .as_deref()
            .unwrap_or_default()
            .iter()
            .all(|w| {
                w.name == CONTAINER
                    && !w.ready
                    && w.restart_count == 0
                    && w.container_id.as_ref().is_none_or(String::is_empty)
                    && w.state.as_ref().is_some_and(|s| {
                        s.waiting.is_some() && s.running.is_none() && s.terminated.is_none()
                    })
            })
    {
        return None;
    }
    let [guard] = spec.init_containers.as_deref()? else {
        return None;
    };
    let context = spec.security_context.as_ref()?;
    let mut expected = restricted_container();
    if pod
        .metadata
        .annotations
        .as_ref()
        .and_then(|annotations| annotations.get(AGENT_ANNOTATION))
        .is_some_and(|mode| mode == AGENT_MODE)
    {
        if context.run_as_user != Some(0) || context.run_as_non_root != Some(false) {
            return None;
        }
        expected.run_as_non_root = Some(true);
        expected.run_as_user = Some(USER);
        expected.run_as_group = Some(USER);
    } else if context.run_as_non_root != Some(true)
        || context.run_as_user.is_none_or(|uid| uid <= 0)
    {
        return None;
    }
    if guard.name != KATA_GUARD_NAME
        || guard.image.as_deref() != Some(image)
        || !matches!(guard.command.as_deref(), Some([arg]) if arg == GUARD_COMMAND)
        || !matches!(guard.args.as_deref(), Some([arg]) if arg == "kata-hold")
        || guard.restart_policy.is_some()
        || guard.security_context.as_ref() != Some(&expected)
        || guard.env.as_ref().is_some_and(|v| !v.is_empty())
        || guard.env_from.as_ref().is_some_and(|v| !v.is_empty())
        || guard.volume_mounts.as_ref().is_some_and(|v| !v.is_empty())
        || guard.volume_devices.as_ref().is_some_and(|v| !v.is_empty())
        || guard.lifecycle.is_some()
        || guard.stdin == Some(true)
        || guard.tty == Some(true)
    {
        return None;
    }
    let [active] = status.init_container_statuses.as_deref()? else {
        return None;
    };
    (active.name == KATA_GUARD_NAME).then_some(active)
}

#[derive(Debug, Deserialize)]
struct Link {
    ifname: String,
    link_type: Option<String>,
    link_index: Option<u32>,
    master: Option<String>,
    linkinfo: Option<LinkInfo>,
}

#[derive(Debug, Deserialize)]
struct LinkInfo {
    info_kind: String,
}

pub(super) async fn detached(
    vm: VerifiedVm,
    sandbox: &str,
    netns: &str,
    guest_image: &Path,
) -> Result<(), KataObservationError> {
    const NSENTER: &str = "/usr/bin/nsenter";
    const IP: &str = "/usr/sbin/ip";
    if namespace_id(netns).is_none() {
        return Err(KataObservationError::NetworkNamespace);
    }
    if executable(Path::new(NSENTER)).is_none() || executable(Path::new(IP)).is_none() {
        return Err(KataObservationError::NetworkInspection);
    }
    let original = namespace_identity(netns).ok_or(KataObservationError::NetworkNamespace)?;
    let output = Command::new(NSENTER)
        .arg(format!("--net={netns}"))
        .args(["--", IP, "-details", "-json", "link", "show"])
        .env_clear()
        .kill_on_drop(true)
        .output()
        .await;
    let output = output.map_err(|_| KataObservationError::NetworkInspection)?;
    if !output.status.success() || !output.stderr.is_empty() || output.stdout.len() > 16 * 1024 {
        return Err(KataObservationError::NetworkInspection);
    }
    let links = serde_json::from_slice::<Vec<Link>>(&output.stdout)
        .map_err(|_| KataObservationError::NetworkInspection)?;
    let lo = links
        .iter()
        .any(|link| link.ifname == "lo" && link.link_type.as_deref() == Some("loopback"));
    let dummy = links.iter().any(|link| {
        link.ifname == "eth0"
            && link.link_index.is_none()
            && link.master.is_none()
            && link
                .linkinfo
                .as_ref()
                .is_some_and(|info| info.info_kind == "dummy")
    });
    if namespace_identity(netns) != Some(original) {
        return Err(KataObservationError::NetworkNamespace);
    }
    if links.len() != 2 || !lo || !dummy {
        return Err(KataObservationError::Network);
    }
    if !detached_qemu(vm, sandbox, guest_image) {
        return Err(KataObservationError::NetworkOptions);
    }
    Ok(())
}

fn namespace_identity(path: &str) -> Option<(u64, u64)> {
    let file = fs::symlink_metadata(path).ok()?;
    (file.is_file() && file.uid() == 0 && file.mode() & 0o022 == 0)
        .then_some((file.dev(), file.ino()))
}
