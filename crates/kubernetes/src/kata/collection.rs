//! Node-local evidence for one sandbox, captured before authorizing its init.
use std::{
    fs::OpenOptions,
    io::{self, Read},
    net::Ipv4Addr,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

use k8s_openapi::api::core::v1::Pod;
use kube::{Api, ResourceExt};
use serde::{Deserialize, Serialize};

use super::{
    KataObservationError, KataQemuWorkload, OBSERVATION_BUDGET, host, runtime_identity, timeout,
};
use crate::{
    Reconciler, Scope,
    cri::Cri,
    kata_cni::lease_path,
    reservation::{dns_name, native_id},
};
use uuid::Uuid;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KataVmWitness {
    pub(super) installation_id: Uuid,
    pub(super) namespace_uid: String,
    pub(super) node: String,
    pub(super) pod: String,
    pub(super) pod_uid: Uuid,
    pub(super) runtime_class: String,
    pub(super) runtime_class_uid: String,
    pub(super) runtime_id: String,
    pub(super) sandbox_id: String,
    pub(super) init_container_id: String,
    pub(super) qemu_pid: u32,
    pub(super) qemu_start_ticks: u64,
    pub(super) shim_pid: u32,
    pub(super) shim_start_ticks: u64,
    pub(super) network: CniLease,
}

impl KataVmWitness {
    fn matches(&self, scope: &Scope, workload: &KataQemuWorkload) -> bool {
        self.installation_id == scope.installation_id
            && self.namespace_uid == scope.namespace_uid
            && self.node == workload.node
            && dns_name(&self.node)
            && self.pod == workload.pod
            && dns_name(&self.pod)
            && self.pod_uid == workload.pod_uid
            && !self.pod_uid.is_nil()
            && self.runtime_class == workload.runtime_class
            && scope.runtime_classes.get(&self.runtime_class) == Some(&self.runtime_class_uid)
            && native_id(&self.runtime_id)
            && native_id(&self.sandbox_id)
            && native_id(&self.init_container_id)
            && self.qemu_pid > 1
            && self.shim_pid > 1
            && self.qemu_pid != self.shim_pid
            && self.qemu_start_ticks > 0
            && self.shim_start_ticks > 0
            && self.qemu_start_ticks >= self.shim_start_ticks
            && !self.network.namespace.is_nil()
            && lease_path(self.network.address).is_some()
    }

    fn vm(&self) -> host::VerifiedVm {
        host::VerifiedVm {
            qemu_pid: self.qemu_pid,
            qemu_start_ticks: self.qemu_start_ticks,
            shim_pid: self.shim_pid,
            shim_start_ticks: self.shim_start_ticks,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct CniLease {
    namespace: Uuid,
    address: Ipv4Addr,
}

impl CniLease {
    pub(super) fn capture(
        netns: &str,
        address: Option<Ipv4Addr>,
        sandbox: &str,
    ) -> Result<Self, KataObservationError> {
        let namespace = namespace_id(netns).ok_or(KataObservationError::NetworkNamespace)?;
        let address = address.ok_or(KataObservationError::NetworkLease)?;
        if ipam_owner(address).ok().flatten().as_deref() != Some(sandbox) {
            return Err(KataObservationError::NetworkLease);
        }
        Ok(Self { namespace, address })
    }

    fn released(&self, sandbox: &str) -> bool {
        ["/run/netns", "/var/run/netns"]
            .into_iter()
            .all(|root| host::path_absent(&Path::new(root).join(format!("cni-{}", self.namespace))))
            && ipam_owner(self.address).is_ok_and(|owner| owner.as_deref() != Some(sandbox))
    }
}

pub(super) fn namespace_id(path: &str) -> Option<Uuid> {
    let suffix = path
        .strip_prefix("/run/netns/cni-")
        .or_else(|| path.strip_prefix("/var/run/netns/cni-"))?;
    let uuid = Uuid::parse_str(suffix).ok()?;
    (!uuid.is_nil() && uuid.to_string() == suffix).then_some(uuid)
}

fn ipam_owner(address: Ipv4Addr) -> io::Result<Option<String>> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid Kata IPAM record");
    let path = lease_path(address).ok_or_else(invalid)?;
    let trusted =
        |meta: &std::fs::Metadata| meta.is_file() && meta.uid() == 0 && meta.mode() & 0o022 == 0;
    let expected = match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    if !trusted(&expected) {
        return Err(invalid());
    }
    // Refuse links and verify the inode when opening the observed lease.
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)
    {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    let meta = file.metadata()?;
    if !trusted(&meta) || (meta.dev(), meta.ino()) != (expected.dev(), expected.ino()) {
        return Err(invalid());
    }
    let mut record = String::new();
    file.take(128).read_to_string(&mut record)?;
    let current = std::fs::symlink_metadata(path)?;
    if !trusted(&current) || (current.dev(), current.ino()) != (meta.dev(), meta.ino()) {
        return Err(invalid());
    }
    parse_lease(&record)
        .map(|id| Some(id.to_owned()))
        .ok_or_else(invalid)
}

fn parse_lease(record: &str) -> Option<&str> {
    let id = record.strip_suffix("\r\neth0")?;
    native_id(id).then_some(id)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KataCollectionReceipt {
    pub pod_uid: Uuid,
    pub node: String,
    pub sandbox_id: String,
    pub runtime_id: String,
}

/// Verify teardown using a previously saved witness from this trusted node.
/// This is observation only; a refusal never authorizes recreating the Pod.
pub async fn confirm_kata_collection_on_node(
    reader: &Reconciler,
    socket: &Path,
    workload: KataQemuWorkload,
    original: &KataVmWitness,
) -> Result<KataCollectionReceipt, KataObservationError> {
    if !original.matches(&reader.scope, &workload) {
        return Err(KataObservationError::Witness);
    }
    timeout(OBSERVATION_BUDGET, async {
        ensure_removed(reader, &workload).await?;
        let mut cri = Cri::connect(socket)
            .await
            .map_err(|_| KataObservationError::Runtime)?;
        for _ in 0..2 {
            if runtime_identity(socket).await.ok().as_deref() != Some(&original.runtime_id) {
                return Err(KataObservationError::Runtime);
            }
            let absent = cri
                .kata_objects_absent(original.pod_uid, &original.sandbox_id)
                .await
                .map_err(|_| KataObservationError::Runtime)?;
            if !absent
                || !host::original_gone(&original.sandbox_id, original.vm())
                || !original.network.released(&original.sandbox_id)
            {
                return Err(KataObservationError::CollectionPending);
            }
        }
        ensure_removed(reader, &workload).await?;
        if runtime_identity(socket).await.ok().as_deref() != Some(&original.runtime_id) {
            return Err(KataObservationError::Runtime);
        }
        Ok(KataCollectionReceipt {
            pod_uid: original.pod_uid,
            node: original.node.clone(),
            sandbox_id: original.sandbox_id.clone(),
            runtime_id: original.runtime_id.clone(),
        })
    })
    .await
    .map_err(|_| KataObservationError::Deadline)?
}

async fn ensure_removed(
    reader: &Reconciler,
    workload: &KataQemuWorkload,
) -> Result<(), KataObservationError> {
    reader.bound_namespace().await?;
    let pod = Api::<Pod>::namespaced(reader.client.clone(), &reader.scope.namespace)
        .get_opt(&workload.pod)
        .await?;
    if pod.is_some_and(|pod| {
        !pod.uid()
            .and_then(|uid| Uuid::parse_str(&uid).ok())
            .is_some_and(|uid| !uid.is_nil() && uid != workload.pod_uid)
    }) {
        return Err(KataObservationError::CollectionPending);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cni_witness_only_accepts_the_original_managed_namespace_and_lease_shape() {
        let id = "ab".repeat(32);
        assert_eq!(parse_lease(&format!("{id}\r\neth0")), Some(id.as_str()));
        assert!(parse_lease(&format!("{id}\r\neth1")).is_none());
        assert!(parse_lease(&format!("{id}\r\neth0\n")).is_none());
        let ns = "e2f8d3ad-78a2-4ada-8a3b-0c50e9ad9f65";
        assert!(namespace_id(&format!("/run/netns/cni-{ns}")).is_some());
        assert!(namespace_id(&format!("/run/netns/../../cni-{ns}")).is_none());
        assert!(namespace_id(&format!("/run/netns/cni-{}", ns.to_ascii_uppercase())).is_none());
    }
}
