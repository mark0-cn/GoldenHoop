//! Local proof of the original rootful Kata runtime-rs QEMU VM and its
//! separately authorized startup guard.
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use k8s_openapi::api::{core::v1::Pod, node::v1::RuntimeClass};
use kube::{Api, ResourceExt};
use serde::Serialize;
use thiserror::Error;
use tokio::time::timeout;
use uuid::Uuid;

use crate::{
    KataVmWitness, ReconcileError, Reconciler,
    cri::Cri,
    kata_receipt::CniLease,
    node_route::KataStep,
    node_route::runtime_identity,
    reservation::{CONTAINER, KATA_QEMU_HANDLER, KataNodeKey, digest_pinned, dns_name, native_id},
};

mod collection;
mod host;
mod startup;
pub use collection::{KataCollectionReceipt, confirm_kata_collection_on_node};

const OBSERVATION_BUDGET: Duration = Duration::from_secs(24);

/// The node administrator pins the two original executables. No file path
/// or process ID is taken from a Pod, annotation, or runtime response.
pub struct KataQemuWorkload {
    pub node: String,
    pub pod: String,
    pub pod_uid: Uuid,
    pub runtime_class: String,
    pub qemu_binary: PathBuf,
    pub shim_binary: PathBuf,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KataQemuObservation {
    pub pod_uid: Uuid,
    pub node: String,
    pub runtime_class_uid: String,
    pub runtime_handler: &'static str,
    pub container_id: String,
    pub sandbox_id: String,
    pub runtime_id: String,
    pub qemu_pid: u32,
    pub qemu_start_ticks: u64,
    pub shim_pid: u32,
    pub shim_start_ticks: u64,
    pub kvm_vm_open: bool,
    pub startup_guard_authorized: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub witness: Option<KataVmWitness>,
}

#[derive(Debug, Error)]
pub enum KataObservationError {
    #[error("invalid Kata node observation intent")]
    Intent,
    #[error("the original Kata Pod or pinned RuntimeClass is unconfirmed")]
    Placement,
    #[error("the original Kata containerd sandbox is unconfirmed")]
    Runtime,
    #[error("the original Kata QEMU process or its KVM VM descriptor is unconfirmed")]
    VirtualMachine,
    #[error("the original Kata CNI namespace does not contain only loopback and a dummy link")]
    Network,
    #[error("the original Kata network namespace is unconfirmed")]
    NetworkNamespace,
    #[error("the original Kata QEMU device and storage arguments are unconfirmed")]
    NetworkOptions,
    #[error("the original Kata network namespace could not be inspected")]
    NetworkInspection,
    #[error("the original Kata CNI IPAM lease is unconfirmed")]
    NetworkLease,
    #[error("the original Kata startup witness does not match")]
    Witness,
    #[error("the original Kata Pod and its native resources have not been collected")]
    CollectionPending,
    #[error(
        "the original Kata init did not acknowledge authorization; observe Pod startup before any further action"
    )]
    Authorization,
    #[error("Kata node observation exceeded its deadline")]
    Deadline,
    #[error(transparent)]
    Api(#[from] kube::Error),
    #[error(transparent)]
    Scope(#[from] ReconcileError),
}

/// Inspect an existing Pod from a trusted Linux node. Kubernetes supplies
/// its exact container ID, CRI supplies the original sandbox, and host
/// process observation requires the sandbox's shim and a real KVM VM.
pub async fn observe_kata_on_node(
    reader: &Reconciler,
    socket: &Path,
    workload: KataQemuWorkload,
) -> Result<KataQemuObservation, KataObservationError> {
    observe_bounded(reader, socket, workload, None).await
}

#[derive(Clone, Copy)]
struct Startup<'a> {
    guard_image: &'a str,
    guest_image: &'a Path,
    authorize: Option<&'a KataVmWitness>,
    fence: Option<&'a KataNodeKey>,
}

/// Read the paused guard and persist its original VM and resource evidence
/// before any request can authorize the guard.
pub async fn prepare_kata_start_on_node(
    reader: &Reconciler,
    socket: &Path,
    workload: KataQemuWorkload,
    guard_image: &str,
    guest_image: &Path,
) -> Result<KataQemuObservation, KataObservationError> {
    observe_bounded(
        reader,
        socket,
        workload,
        Some(Startup {
            guard_image,
            guest_image,
            authorize: None,
            fence: None,
        }),
    )
    .await
}

/// Authorize only the original waiting init on a trusted Linux node. The
/// image digest comes from trusted installation configuration, never from
/// a workload. This acknowledges the init, not application startup.
pub async fn authorize_kata_start_on_node(
    reader: &Reconciler,
    socket: &Path,
    workload: KataQemuWorkload,
    guard_image: &str,
    guest_image: &Path,
    original: &KataVmWitness,
) -> Result<KataQemuObservation, KataObservationError> {
    observe_bounded(
        reader,
        socket,
        workload,
        Some(Startup {
            guard_image,
            guest_image,
            authorize: Some(original),
            fence: None,
        }),
    )
    .await
}

pub(crate) async fn authorize_kata_start_routed(
    reader: &Reconciler,
    socket: &Path,
    workload: KataQemuWorkload,
    guard_image: &str,
    guest_image: &Path,
    original: &KataVmWitness,
    key: &KataNodeKey,
) -> Result<KataQemuObservation, KataObservationError> {
    observe_bounded(
        reader,
        socket,
        workload,
        Some(Startup {
            guard_image,
            guest_image,
            authorize: Some(original),
            fence: Some(key),
        }),
    )
    .await
}

pub(crate) async fn confirm_kata_started(
    reader: &Reconciler,
    socket: &Path,
    workload: KataQemuWorkload,
    original: &KataVmWitness,
) -> Result<String, KataObservationError> {
    if !original.matches(&reader.scope, &workload) {
        return Err(KataObservationError::Witness);
    }
    timeout(OBSERVATION_BUDGET, async {
        let pod = Api::<Pod>::namespaced(reader.client.clone(), &reader.scope.namespace);
        let before = startup::started_workload(&pod.get(&original.pod).await?, original)
            .ok_or(KataObservationError::Placement)?;
        let current = observe(reader, socket, workload, None).await?;
        if current.pod_uid != original.pod_uid
            || current.container_id != before
            || current.sandbox_id != original.sandbox_id
            || current.runtime_id != original.runtime_id
            || current.qemu_pid != original.qemu_pid
            || current.qemu_start_ticks != original.qemu_start_ticks
            || current.shim_pid != original.shim_pid
            || current.shim_start_ticks != original.shim_start_ticks
        {
            return Err(KataObservationError::Witness);
        }
        if startup::started_workload(&pod.get(&original.pod).await?, original).as_deref()
            != Some(&before)
        {
            return Err(KataObservationError::Placement);
        }
        Ok(before)
    })
    .await
    .map_err(|_| KataObservationError::Deadline)?
}

async fn observe_bounded(
    reader: &Reconciler,
    socket: &Path,
    workload: KataQemuWorkload,
    startup: Option<Startup<'_>>,
) -> Result<KataQemuObservation, KataObservationError> {
    if workload.pod_uid.is_nil()
        || !dns_name(&workload.node)
        || !dns_name(&workload.pod)
        || !dns_name(&workload.runtime_class)
        || workload.qemu_binary.file_name().and_then(|v| v.to_str()) != Some("qemu-system-x86_64")
        || workload.shim_binary.file_name().and_then(|v| v.to_str())
            != Some("containerd-shim-kata-v2")
        || !workload.qemu_binary.is_absolute()
        || !workload.shim_binary.is_absolute()
        || startup.is_some_and(|s| !digest_pinned(s.guard_image) || !s.guest_image.is_absolute())
    {
        return Err(KataObservationError::Intent);
    }
    timeout(
        OBSERVATION_BUDGET,
        observe(reader, socket, workload, startup),
    )
    .await
    .map_err(|_| KataObservationError::Deadline)?
}

async fn observe(
    reader: &Reconciler,
    socket: &Path,
    workload: KataQemuWorkload,
    startup_request: Option<Startup<'_>>,
) -> Result<KataQemuObservation, KataObservationError> {
    let guard_image = startup_request.map(|startup| startup.guard_image);
    let expected_class = reader
        .scope
        .runtime_classes
        .get(&workload.runtime_class)
        .ok_or(KataObservationError::Placement)?;
    let container_id = read_placement(reader, &workload, expected_class, guard_image).await?;
    let uid = workload.pod_uid.to_string();
    let runtime = runtime_identity(socket)
        .await
        .map_err(|_| KataObservationError::Runtime)?;
    let mut cri = Cri::connect(socket)
        .await
        .map_err(|_| KataObservationError::Runtime)?;
    let namespace = &reader.scope.namespace;
    let sandbox = cri
        .running_kata_sandbox(
            namespace,
            &workload.pod,
            &uid,
            &container_id,
            guard_image.is_some(),
        )
        .await
        .map_err(|_| KataObservationError::Runtime)?;
    let host_sandbox = sandbox.id.clone();
    let qemu = workload.qemu_binary.clone();
    let shim = workload.shim_binary.clone();
    let original = tokio::task::spawn_blocking(move || host::attest(&host_sandbox, &qemu, &shim))
        .await
        .ok()
        .flatten()
        .ok_or(KataObservationError::VirtualMachine)?;

    let network = if let Some(check) = startup_request {
        let netns = sandbox
            .netns
            .as_deref()
            .ok_or(KataObservationError::NetworkNamespace)?;
        startup::detached(original, &sandbox.id, netns, check.guest_image).await?;
        Some(CniLease::capture(netns, sandbox.ipv4, &sandbox.id)?)
    } else {
        None
    };
    if read_placement(reader, &workload, expected_class, guard_image).await? != container_id {
        return Err(KataObservationError::Placement);
    }
    if cri
        .running_kata_sandbox(
            namespace,
            &workload.pod,
            &uid,
            &container_id,
            guard_image.is_some(),
        )
        .await
        .map_err(|_| KataObservationError::Runtime)?
        != sandbox
        || runtime_identity(socket)
            .await
            .map_err(|_| KataObservationError::Runtime)?
            != runtime
    {
        return Err(KataObservationError::Runtime);
    }
    // The process may exit while the API and CRI observations are in flight.
    let final_sample = tokio::task::spawn_blocking({
        let sandbox = sandbox.id.clone();
        let qemu = workload.qemu_binary.clone();
        let shim = workload.shim_binary.clone();
        move || host::attest(&sandbox, &qemu, &shim)
    })
    .await
    .ok()
    .flatten();
    if final_sample != Some(original) {
        return Err(KataObservationError::VirtualMachine);
    }
    let witness = if let Some(check) = startup_request {
        let netns = sandbox
            .netns
            .as_deref()
            .ok_or(KataObservationError::NetworkNamespace)?;
        startup::detached(original, &sandbox.id, netns, check.guest_image).await?;
        let current_network = CniLease::capture(netns, sandbox.ipv4, &sandbox.id)?;
        if network.as_ref() != Some(&current_network) {
            return Err(KataObservationError::NetworkLease);
        }
        let witness = KataVmWitness {
            installation_id: reader.scope.installation_id,
            namespace_uid: reader.scope.namespace_uid.clone(),
            node: workload.node.clone(),
            pod: workload.pod.clone(),
            pod_uid: workload.pod_uid,
            runtime_class: workload.runtime_class.clone(),
            runtime_class_uid: expected_class.to_owned(),
            runtime_id: runtime.clone(),
            sandbox_id: sandbox.id.clone(),
            init_container_id: container_id.clone(),
            qemu_pid: original.qemu_pid,
            qemu_start_ticks: original.qemu_start_ticks,
            shim_pid: original.shim_pid,
            shim_start_ticks: original.shim_start_ticks,
            network: current_network,
        };
        if read_placement(reader, &workload, expected_class, Some(check.guard_image)).await?
            != container_id
        {
            return Err(KataObservationError::Placement);
        }
        if let Some(recorded) = check.authorize {
            if &witness != recorded {
                return Err(KataObservationError::Witness);
            }
            if let Some(key) = check.fence {
                let fenced = reader.kata_node_target(key, KataStep::Authorize).await?;
                if !fenced
                    .status
                    .as_ref()
                    .and_then(|status| status.kata_binding.as_ref())
                    .is_some_and(|binding| &binding.vm == recorded)
                    || runtime_identity(socket).await.ok().as_deref() != Some(&runtime)
                    || chrono::Utc::now() + chrono::TimeDelta::seconds(8) >= fenced.spec.expires_at
                {
                    return Err(KataObservationError::Witness);
                }
            }
            cri.authorize_kata_guard(container_id.clone())
                .await
                .map_err(|_| KataObservationError::Authorization)?;
        } else {
            cri.check_kata_guard_ready(container_id.clone())
                .await
                .map_err(|_| KataObservationError::Placement)?;
        }
        Some(witness)
    } else {
        None
    };
    Ok(KataQemuObservation {
        pod_uid: workload.pod_uid,
        node: workload.node,
        runtime_class_uid: expected_class.to_owned(),
        runtime_handler: KATA_QEMU_HANDLER,
        container_id,
        sandbox_id: sandbox.id,
        runtime_id: runtime,
        qemu_pid: original.qemu_pid,
        qemu_start_ticks: original.qemu_start_ticks,
        shim_pid: original.shim_pid,
        shim_start_ticks: original.shim_start_ticks,
        kvm_vm_open: true,
        startup_guard_authorized: startup_request
            .is_some_and(|startup| startup.authorize.is_some()),
        witness,
    })
}

async fn read_placement(
    reader: &Reconciler,
    workload: &KataQemuWorkload,
    expected_class: &str,
    guard_image: Option<&str>,
) -> Result<String, KataObservationError> {
    let namespace = reader.bound_namespace().await?;
    if namespace.metadata.deletion_timestamp.is_some() {
        return Err(KataObservationError::Placement);
    }
    let class = Api::<RuntimeClass>::all(reader.client.clone())
        .get_opt(&workload.runtime_class)
        .await?
        .ok_or(KataObservationError::Placement)?;
    if class.uid().as_deref() != Some(expected_class)
        || class.handler != KATA_QEMU_HANDLER
        || class.metadata.deletion_timestamp.is_some()
    {
        return Err(KataObservationError::Placement);
    }
    let pod = Api::<Pod>::namespaced(reader.client.clone(), &reader.scope.namespace)
        .get_opt(&workload.pod)
        .await?
        .ok_or(KataObservationError::Placement)?;
    let uid = workload.pod_uid.to_string();
    if pod.uid().as_deref() != Some(uid.as_str())
        || pod.metadata.deletion_timestamp.is_some()
        || !pod.spec.as_ref().is_some_and(|spec| {
            spec.runtime_class_name.as_deref() == Some(&workload.runtime_class)
                && spec.node_name.as_deref() == Some(&workload.node)
        })
    {
        return Err(KataObservationError::Placement);
    }
    let original = if let Some(image) = guard_image {
        startup::held_init(&pod, image).ok_or(KataObservationError::Placement)?
    } else {
        let status = pod
            .status
            .as_ref()
            .filter(|s| s.phase.as_deref() == Some("Running"))
            .ok_or(KataObservationError::Placement)?;
        let [original] = status.container_statuses.as_deref().unwrap_or_default() else {
            return Err(KataObservationError::Placement);
        };
        if original.name != CONTAINER {
            return Err(KataObservationError::Placement);
        }
        original
    };
    if original.restart_count != 0
        || original
            .state
            .as_ref()
            .and_then(|s| s.running.as_ref())
            .is_none()
    {
        return Err(KataObservationError::Placement);
    }
    original
        .container_id
        .as_deref()
        .and_then(|id| id.strip_prefix("containerd://"))
        .filter(|id| native_id(id))
        .map(str::to_owned)
        .ok_or(KataObservationError::Placement)
}
