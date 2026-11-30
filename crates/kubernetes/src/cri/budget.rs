//! Verify the kubelet's Pod-wide limits against the original gVisor Sentry.
use std::path::{Path, PathBuf};

use crate::{
    NodeExecError,
    reservation::{HostBudget, native_id},
};

pub(super) async fn confirm(
    pid: u32,
    uid: &str,
    sandbox_id: &str,
    expected: HostBudget,
) -> Result<(), NodeExecError> {
    let root = Path::new("/sys/fs/cgroup");
    let task = format!("/proc/{pid}/cgroup");
    let proof = |_: std::io::Error| NodeExecError::RuntimeIdentity;
    // These are host files. Nothing from an agent response can select a path.
    let before = tokio::fs::read_to_string(&task).await.map_err(proof)?;
    let group = pod_group(&before, uid, sandbox_id).ok_or(NodeExecError::RuntimeIdentity)?;
    let group = root.join(group);
    let (tasks, cpu, memory) = tokio::try_join!(
        tokio::fs::read_to_string(group.join("pids.max")),
        tokio::fs::read_to_string(group.join("cpu.max")),
        tokio::fs::read_to_string(group.join("memory.max")),
    )
    .map_err(proof)?;
    if !limits_match(&tasks, &cpu, &memory, expected)
        || tokio::fs::read_to_string(&task).await.map_err(proof)? != before
    {
        return Err(NodeExecError::RuntimeIdentity);
    }
    Ok(())
}

fn pod_group(membership: &str, uid: &str, sandbox_id: &str) -> Option<PathBuf> {
    if membership.len() > 4096
        || !uuid::Uuid::parse_str(uid).is_ok_and(|id| !id.is_nil() && id.to_string() == uid)
        || !native_id(sandbox_id)
    {
        return None;
    }
    let path = membership.strip_suffix('\n')?.strip_prefix("0::/")?;
    let (pod, runtime) = path.rsplit_once('/')?;
    if runtime != format!("cri-containerd-{sandbox_id}.scope")
        || pod.split('/').any(|name| {
            name.is_empty()
                || name == "."
                || name == ".."
                || !name
                    .bytes()
                    .all(|ch| ch.is_ascii_alphanumeric() || b"-_.".contains(&ch))
        })
    {
        return None;
    }
    let leaf = pod.rsplit('/').next()?;
    let pod_suffix = format!("kubepods-pod{}.slice", uid.replace('-', "_"));
    // kubelet may put kubepods under a dedicated systemd slice. Require the
    // same prefix in the parent; a similarly named unrelated group is invalid.
    let prefix = leaf.strip_suffix(&pod_suffix)?;
    if !prefix.is_empty() && !prefix.ends_with('-') {
        return None;
    }
    let (parent, _) = pod.rsplit_once('/')?;
    if parent.rsplit('/').next()? != format!("{prefix}kubepods.slice") {
        return None;
    }
    Some(PathBuf::from(pod))
}

fn limits_match(tasks: &str, cpu: &str, memory: &str, expected: HostBudget) -> bool {
    let mut fields = cpu.split_ascii_whitespace();
    let quota = fields.next().and_then(|v| v.parse::<u64>().ok());
    let period = fields.next().and_then(|v| v.parse::<u64>().ok());
    tasks.trim().parse::<u32>().ok() == Some(expected.tasks)
        && memory.trim().parse::<u64>().ok() == Some(u64::from(expected.memory_mib) << 20)
        && fields.next().is_none()
        && quota.zip(period).is_some_and(|(quota, period)| {
            period != 0
                && quota != 0
                && u128::from(quota) * 1000 == u128::from(period) * u128::from(expected.cpu_millis)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_budget_must_come_from_the_original_unified_pod_group() {
        let uid = "ad7686ae-45f5-4a2f-bdb4-7b6d08b9ecf2";
        let id = "12".repeat(32);
        let pod = format!("kubelet-kubepods-pod{}.slice", uid.replace('-', "_"));
        let path = format!("kubelet.slice/kubelet-kubepods.slice/{pod}");
        let observed = format!("0::/{path}/cri-containerd-{id}.scope\n");
        assert_eq!(pod_group(&observed, uid, &id), Some(path.into()));
        assert!(pod_group(&observed, uid, &"34".repeat(32)).is_none());
        assert!(pod_group(&observed.replace("0::", "2:pids:"), uid, &id).is_none());
        assert!(pod_group(&observed.replace("kubelet.slice/", "../"), uid, &id).is_none());
        assert!(
            pod_group(
                &observed.replace("kubelet-kubepods.slice/", "foreign.slice/"),
                uid,
                &id
            )
            .is_none()
        );
        let expected = HostBudget {
            tasks: 256,
            cpu_millis: 250,
            memory_mib: 384,
        };
        assert!(limits_match("256", "25000 100000", "402653184", expected));
        assert!(!limits_match("max", "25000 100000", "402653184", expected));
        assert!(!limits_match("256", "max 100000", "402653184", expected));
        assert!(!limits_match("256", "25000 100000", "max", expected));
        assert!(!limits_match("256", "50000 100000", "402653184", expected));
    }
}
