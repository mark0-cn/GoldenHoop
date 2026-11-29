//! Shared immutable container-placement checks; caller-specific intents retain
//! their original serialized ownership and permit contracts.
use crate::hex_id;
use bollard::models::*;
use std::io;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

pub(crate) fn validate_container(
    actual: &ContainerInspectResponse,
    expected: &ContainerCreateBody,
    name: &str,
    recorded_id: Option<&str>,
    context: &str,
) -> io::Result<String> {
    let id = actual
        .id
        .as_deref()
        .filter(|id| hex_id(id))
        .ok_or_else(|| invalid("invalid rootfs inspector container ID"))?;
    let config = actual
        .config
        .as_ref()
        .ok_or_else(|| invalid("rootfs inspector configuration absent"))?;
    let host = actual
        .host_config
        .as_ref()
        .ok_or_else(|| invalid("rootfs inspector placement absent"))?;
    let wanted = expected.host_config.as_ref().expect("fixed host config");
    let caps = |values: &Option<Vec<String>>| {
        let mut caps = values
            .clone()
            .unwrap_or_default()
            .into_iter()
            .map(|s| s.strip_prefix("CAP_").unwrap_or(&s).to_owned())
            .collect::<Vec<_>>();
        caps.sort();
        caps
    };
    let actual_mounts = actual.mounts.as_deref().unwrap_or_default();
    let requested = wanted.mounts.as_deref().unwrap_or_default();
    let observed_mounts = host.mounts.as_deref().unwrap_or_default();
    // Moby omits Mount.ReadOnly=false and serializes an empty Cmd as null.
    // Normalize only those defaults; required read-only mounts stay true.
    let checks = [
        ("recorded_id", !recorded_id.is_some_and(|v| v != id)),
        ("image", actual.image == expected.image),
        (
            "name",
            actual.name.as_deref() == Some(format!("/{name}").as_str()),
        ),
        ("restart_count", actual.restart_count.unwrap_or(0) == 0),
        ("user", config.user == expected.user),
        ("hostname", config.hostname == expected.hostname),
        ("entrypoint", config.entrypoint == expected.entrypoint),
        (
            "cmd",
            config.cmd.as_deref().unwrap_or_default()
                == expected.cmd.as_deref().unwrap_or_default(),
        ),
        ("tty", config.tty != Some(true)),
        ("healthcheck", config.healthcheck.is_none()),
        ("open_stdin", config.open_stdin == expected.open_stdin),
        ("stdin_once", config.stdin_once != Some(true)),
        (
            "labels",
            config.labels.as_ref().is_some_and(|v| {
                expected
                    .labels
                    .as_ref()
                    .is_some_and(|wanted| wanted.iter().all(|(k, x)| v.get(k) == Some(x)))
            }),
        ),
        ("runtime", host.runtime == wanted.runtime),
        ("network_mode", host.network_mode == wanted.network_mode),
        ("readonly_rootfs", host.readonly_rootfs == Some(true)),
        ("privileged", host.privileged != Some(true)),
        ("ipc_mode", host.ipc_mode == wanted.ipc_mode),
        (
            "pid_mode",
            !host.pid_mode.as_deref().is_some_and(|v| !v.is_empty()),
        ),
        (
            "uts_mode",
            !host.uts_mode.as_deref().is_some_and(|v| !v.is_empty()),
        ),
        ("binds", !host.binds.as_ref().is_some_and(|v| !v.is_empty())),
        ("tmpfs", !host.tmpfs.as_ref().is_some_and(|v| !v.is_empty())),
        (
            "devices",
            !host.devices.as_ref().is_some_and(|v| !v.is_empty()),
        ),
        (
            "device_requests",
            !host.device_requests.as_ref().is_some_and(|v| !v.is_empty()),
        ),
        ("cap_add", caps(&host.cap_add) == caps(&wanted.cap_add)),
        (
            "cap_drop",
            host.cap_drop.as_deref() == Some(&["ALL".into()]),
        ),
        (
            "security_opt",
            host.security_opt.as_ref().is_some_and(|v| {
                v.iter()
                    .any(|v| v == "no-new-privileges" || v == "no-new-privileges:true")
            }),
        ),
        ("memory", host.memory == wanted.memory),
        ("memory_swap", host.memory_swap == wanted.memory_swap),
        ("pids_limit", host.pids_limit == wanted.pids_limit),
        ("cpu_quota", host.cpu_quota == wanted.cpu_quota),
        ("cpu_period", host.cpu_period == wanted.cpu_period),
        ("nano_cpus", !host.nano_cpus.is_some_and(|v| v != 0)),
        (
            "mount_count",
            actual_mounts.len() == requested.len() && observed_mounts.len() == requested.len(),
        ),
        (
            "mounted_volumes",
            requested.iter().all(|m| {
                actual_mounts.iter().any(|v| {
                    v.typ.as_deref() == Some("volume")
                        && v.name == m.source
                        && v.destination == m.target
                        && v.rw == Some(m.read_only != Some(true))
                })
            }),
        ),
        (
            "requested_mounts",
            requested.iter().all(|m| {
                observed_mounts
                    .iter()
                    .any(|v| crate::prepare::same_mount(v, m))
            }),
        ),
    ];
    let different = checks
        .into_iter()
        .filter_map(|(field, matches)| (!matches).then_some(field))
        .collect::<Vec<_>>();
    if !different.is_empty() {
        return Err(invalid(&format!(
            "{context} immutable object or isolated placement differs: {}",
            different.join(", ")
        )));
    }
    Ok(id.into())
}
