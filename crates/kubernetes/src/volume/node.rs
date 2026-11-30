//! Fresh CSI publish/unpublish observations in the original node's
//! kubelet mount namespace. No mount action or host path comes from RPC.
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{ErrorKind, Read},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

use serde::Deserialize;
use uuid::Uuid;

use crate::{KubernetesVolumeMount, NodeExecError};

const ROOT: &str = "/var/lib/kubelet";
const MOUNTINFO_LIMIT: usize = 8 * 1024 * 1024;
const CSI_INFO_LIMIT: usize = 16 * 1024;

pub(crate) fn verify(
    pod: Uuid,
    mounts: &[KubernetesVolumeMount],
    driver: &str,
    collected: bool,
) -> Result<(), NodeExecError> {
    if mounts.is_empty() || pod.is_nil() {
        return Err(NodeExecError::Unconfirmed);
    }
    let before = kubelet_view().ok_or(NodeExecError::Unconfirmed)?;
    let paths = mountinfo().ok_or(NodeExecError::Unconfirmed)?;
    let parent = format!("{ROOT}/pods/{pod}/volumes/kubernetes.io~csi");
    if collected && paths.keys().any(|path| below(path, &parent)) {
        return Err(NodeExecError::Unconfirmed);
    }
    for binding in mounts {
        let dir = format!("{parent}/{}", binding.persistent_volume);
        if collected {
            match fs::symlink_metadata(&dir) {
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                _ => return Err(NodeExecError::Unconfirmed),
            }
        } else {
            let target = published_mount_path(&pod.to_string(), &binding.persistent_volume);
            let access = paths.get(&target).ok_or(NodeExecError::Unconfirmed)?;
            // The host CSI target and the sandbox's private bind are different
            // mounts. The OCI bind is the authority for sandbox read-only.
            if (*access && !binding.read_only)
                || paths
                    .keys()
                    .any(|path| path != &target && below(path, &target))
            {
                return Err(NodeExecError::Unconfirmed);
            }
            let meta = read_bounded(Path::new(&dir).join("vol_data.json"), CSI_INFO_LIMIT)
                .and_then(|buf| serde_json::from_slice::<CsiPublishMetadata>(&buf).ok())
                .ok_or(NodeExecError::Unconfirmed)?;
            if meta.spec_vol_id != binding.persistent_volume
                || meta.driver_name != driver
                || meta.volume_handle != binding.csi_handle
                || meta.volume_lifecycle_mode != "Persistent"
            {
                return Err(NodeExecError::Unconfirmed);
            }
        }
    }
    if kubelet_view().as_ref() != Some(&before) {
        return Err(NodeExecError::Unconfirmed);
    }
    if collected && mountinfo().is_none_or(|second| second.keys().any(|p| below(p, &parent))) {
        return Err(NodeExecError::Unconfirmed);
    }
    Ok(())
}

pub(crate) fn published_mount_path(pod_uid: &str, volume: &str) -> String {
    format!("{ROOT}/pods/{pod_uid}/volumes/kubernetes.io~csi/{volume}/mount")
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CsiPublishMetadata {
    #[serde(rename = "specVolID")]
    spec_vol_id: String,
    driver_name: String,
    volume_handle: String,
    volume_lifecycle_mode: String,
}

fn below(path: &str, root: &str) -> bool {
    path == root || path.strip_prefix(root).is_some_and(|v| v.starts_with('/'))
}

fn read_bounded(path: impl AsRef<Path>, limit: usize) -> Option<Vec<u8>> {
    let file = File::open(path).ok()?;
    let mut output = Vec::new();
    file.take((limit + 1) as u64)
        .read_to_end(&mut output)
        .ok()?;
    (output.len() <= limit).then_some(output)
}

fn mountinfo() -> Option<BTreeMap<String, bool>> {
    let bytes = read_bounded("/proc/self/mountinfo", MOUNTINFO_LIMIT)?;
    decode_mountinfo(std::str::from_utf8(&bytes).ok()?)
}

fn decode_mountinfo(value: &str) -> Option<BTreeMap<String, bool>> {
    if value.is_empty() || !value.ends_with('\n') {
        return None;
    }
    let mut result = BTreeMap::new();
    for line in value.lines() {
        let (fields, _) = line.split_once(" - ")?;
        let mut fields = fields.split_ascii_whitespace().skip(4);
        let path = fields.next()?;
        if !path.starts_with('/') {
            return None;
        }
        // The only keys we use have ASCII safe DNS names and UUIDs.
        if !below(path, ROOT) {
            continue;
        }
        let opts = fields.next()?;
        let ro = opts.split(',').any(|option| option == "ro");
        let rw = opts.split(',').any(|option| option == "rw");
        if ro == rw || result.insert(path.to_string(), ro).is_some() {
            return None;
        }
    }
    Some(result)
}

#[derive(Debug, PartialEq, Eq)]
struct KubeletView {
    process: PathBuf,
    mount_namespace: PathBuf,
    start: String,
}

fn kubelet_view() -> Option<KubeletView> {
    let our_ns = fs::read_link("/proc/self/ns/mnt").ok()?;
    let root = fs::metadata("/").ok()?;
    if !fs::symlink_metadata(ROOT).ok()?.is_dir()
        || !fs::symlink_metadata(format!("{ROOT}/pods")).ok()?.is_dir()
    {
        return None;
    }
    let mut matched = None;
    for (index, entry) in fs::read_dir("/proc").ok()?.enumerate() {
        if index >= 65_536 {
            return None;
        }
        let entry = entry.ok()?;
        if !entry
            .file_name()
            .to_str()
            .is_some_and(|name| !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit()))
        {
            continue;
        }
        let path = entry.path();
        if read_bounded(path.join("comm"), 64).as_deref() != Some(b"kubelet\n") {
            continue;
        }
        if fs::read_link(path.join("exe"))
            .ok()?
            .file_name()?
            .to_str()?
            != "kubelet"
            || fs::read_link(path.join("ns/mnt")).ok()? != our_ns
            || !default_root(&read_bounded(path.join("cmdline"), 64 * 1024)?)
        {
            return None;
        }
        let theirs = fs::metadata(path.join("root")).ok()?;
        if (theirs.dev(), theirs.ino()) != (root.dev(), root.ino()) || matched.is_some() {
            return None;
        }
        let stat = String::from_utf8(read_bounded(path.join("stat"), 8192)?).ok()?;
        let (_, trailing) = stat.rsplit_once(") ")?;
        let start = trailing.split_ascii_whitespace().nth(19)?;
        start.parse::<u64>().ok()?;
        matched = Some(KubeletView {
            process: path,
            mount_namespace: our_ns.clone(),
            start: start.into(),
        });
    }
    matched
}

fn default_root(cmdline: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(cmdline) else {
        return false;
    };
    let mut args = text.split_terminator('\0');
    if args.next().is_none() {
        return false;
    }
    while let Some(arg) = args.next() {
        let supplied = if arg == "--root-dir" {
            args.next()
        } else if let Some(path) = arg.strip_prefix("--root-dir=") {
            Some(path)
        } else {
            continue;
        };
        if supplied.map(Path::new) != Some(Path::new(ROOT)) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_kubelet_persistent_publish_identity() {
        let recorded = br#"{"specVolID":"pvc-example","driverName":"example.csi.test","volumeHandle":"original","volumeLifecycleMode":"Persistent"}"#;
        let parsed: CsiPublishMetadata = serde_json::from_slice(recorded).unwrap();
        assert_eq!(parsed.spec_vol_id, "pvc-example");
        assert_eq!(parsed.volume_handle, "original");
        assert_eq!(parsed.volume_lifecycle_mode, "Persistent");
    }

    #[test]
    fn mount_samples_require_a_complete_unique_local_path() {
        let one = format!("10 1 0:1 / {ROOT}/pods/sample/mount ro,relatime - tmpfs tmpfs rw\n");
        let map = decode_mountinfo(&one).unwrap();
        assert_eq!(map.get(&format!("{ROOT}/pods/sample/mount")), Some(&true));
        assert!(decode_mountinfo(one.trim_end()).is_none());
        assert!(decode_mountinfo(&format!("{one}{one}")).is_none());
        assert!(default_root(
            b"/usr/bin/kubelet\0--root-dir=/var/lib/kubelet\0"
        ));
        assert!(!default_root(b"/usr/bin/kubelet\0--root-dir\0/other\0"));
    }
}
