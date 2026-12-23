use k8s_openapi::{
    api::core::v1::{
        Container, EmptyDirVolumeSource, EnvVar, ExecAction, PodSecurityContext, Probe,
        SeccompProfile, Volume, VolumeMount,
    },
    apimachinery::pkg::api::resource::Quantity,
};

use crate::reservation::restricted_container;

pub(crate) const AGENT_ANNOTATION: &str = "goldenhoop.io/agent";
pub(crate) const AGENT_MODE: &str = "supervised-v1";
pub(crate) const AGENT_BINARY: &str = "/usr/local/bin/goldenhoop-agent";
pub(crate) const AGENT_ENV: &str = "GOLDENHOOP_ISOLATED_AGENT";
pub(crate) const GUEST_TASK_FLAG: &str = "--guest-task-limit";
pub(crate) const AGENT_READY: &str = "ready";
pub(crate) const AGENT_CAPS: [&str; 6] = [
    "SETUID",
    "SETGID",
    "KILL",
    "CHOWN",
    "FOWNER",
    "DAC_OVERRIDE",
];
const MOUNTS: [(&str, &str, &str); 3] = [
    ("agent-run", "/run/goldenhoop", "4Mi"),
    ("agent-workspace", "/workspace", "64Mi"),
    ("agent-tmp", "/tmp", "16Mi"),
];

/// Guest supervisor privileges match the existing Docker agent. User code is
/// launched separately by the trusted agent, with its workload UID and GID.
pub(crate) fn project(
    container: &mut Container,
    guest_task_limit: Option<u32>,
    development_mib: Option<u32>,
) -> (PodSecurityContext, Vec<Volume>) {
    container.command = Some(vec![AGENT_BINARY.into()]);
    let mut args = vec!["serve".into()];
    if let Some(limit) = guest_task_limit {
        args.extend([GUEST_TASK_FLAG.into(), limit.to_string()]);
        container.readiness_probe = Some(Probe {
            exec: Some(ExecAction {
                command: Some(vec![AGENT_BINARY.into(), AGENT_READY.into()]),
            }),
            timeout_seconds: Some(2),
            period_seconds: Some(2),
            failure_threshold: Some(3),
            success_threshold: Some(1),
            ..Probe::default()
        });
    }
    container.args = Some(args);
    container.env = Some(vec![EnvVar {
        name: AGENT_ENV.into(),
        value: Some("1".into()),
        ..EnvVar::default()
    }]);
    let mut process = restricted_container();
    process
        .capabilities
        .as_mut()
        .expect("restricted capabilities")
        .add = Some(AGENT_CAPS.into_iter().map(str::to_owned).collect());
    container.security_context = Some(process);
    container.volume_mounts = Some(
        MOUNTS
            .iter()
            .map(|&(name, path, _)| VolumeMount {
                name: name.into(),
                mount_path: path.into(),
                ..VolumeMount::default()
            })
            .collect(),
    );
    let volumes = MOUNTS
        .iter()
        .map(|&(name, _, capacity)| Volume {
            name: name.into(),
            empty_dir: Some(EmptyDirVolumeSource {
                medium: Some("Memory".into()),
                mode: None,
                size_limit: Some(Quantity(workspace_limit(name, capacity, development_mib))),
            }),
            ..Volume::default()
        })
        .collect();
    (
        PodSecurityContext {
            run_as_non_root: Some(false),
            run_as_user: Some(0),
            run_as_group: Some(0),
            seccomp_profile: Some(SeccompProfile {
                type_: "RuntimeDefault".into(),
                ..SeccompProfile::default()
            }),
            ..PodSecurityContext::default()
        },
        volumes,
    )
}

// Developer toolchains, source and restore buffers share the existing
// memory limit. These tmpfs ceilings do not change requests or pod memory.
fn workspace_limit(name: &str, base: &str, memory_mib: Option<u32>) -> String {
    let Some(budget) = memory_mib else {
        return base.to_owned();
    };
    match name {
        "agent-workspace" => canonical_mib(initial_workspace_mib(budget)),
        "agent-tmp" => format!("{}Mi", (budget / 8).clamp(16, 512)),
        _ => base.to_owned(),
    }
}

pub(crate) fn initial_workspace_mib(budget: u32) -> u32 {
    // Preserve the initial mount of already admitted Pods. Growth is
    // independently bounded by the immutable memory request.
    (budget / 2).clamp(64, 4096)
}
pub(crate) fn canonical_mib(mib: u32) -> String {
    if mib.is_multiple_of(1024) {
        format!("{}Gi", mib / 1024)
    } else {
        format!("{mib}Mi")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_developer_image_mounts_grow_within_existing_budget() {
        assert_eq!(workspace_limit("agent-run", "4Mi", Some(8192)), "4Mi");
        assert_eq!(workspace_limit("agent-workspace", "64Mi", None), "64Mi");
        assert_eq!(
            workspace_limit("agent-workspace", "64Mi", Some(2048)),
            "1Gi"
        );
        assert_eq!(
            workspace_limit("agent-workspace", "64Mi", Some(65536)),
            "4Gi"
        );
        assert_eq!(workspace_limit("agent-tmp", "16Mi", Some(2048)), "256Mi");
    }
}
