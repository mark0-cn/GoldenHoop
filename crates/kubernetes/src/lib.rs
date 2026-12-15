//! Internal Kubernetes allocation, guarded activation, and node execution.

mod admission;
mod control;
mod control_admission;
#[cfg(target_os = "linux")]
mod cri;
#[cfg(feature = "postgres")]
mod durable;
#[cfg(all(target_os = "linux", feature = "runtime"))]
mod gateway;
mod gpu;
mod guard;
mod install;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod kata;
mod kata_cni;
mod kata_receipt;
mod network;
#[cfg(target_os = "linux")]
mod node_exec;
#[cfg(target_os = "linux")]
mod node_route;
mod node_vm;
mod operator;
mod rbac;
mod reservation;
mod scheduling;
mod supervisor;
mod volume;

pub use admission::operator_admission;
pub use control::{
    AllocationIntent, AllocationObservation, AllocationReceipt, ControlError, ControlReservations,
    ReservationRequest,
};
pub use control_admission::control_admission;
#[cfg(feature = "postgres")]
pub use durable::{
    ALLOCATION_JOURNAL_SCHEMA, DurablePhase, DurableReservation, DurableReservations, JournalError,
    ReservationKey,
};
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    feature = "runtime",
    feature = "node-firecracker"
))]
pub use gateway::{KUBERNETES_FIRECRACKER, KubernetesFirecrackerDriver};
#[cfg(all(target_os = "linux", feature = "runtime"))]
pub use gateway::{
    KUBERNETES_GVISOR, KUBERNETES_KATA, KubernetesDriver, kubernetes_config_uses_firecracker,
};
#[cfg(all(target_os = "linux", target_arch = "x86_64", feature = "runtime"))]
pub use gateway::{NvidiaCheckReport, NvidiaPublicSandbox};
pub use gpu::GvisorNvidia;
pub use guard::{GvisorLoopback, KataAgent, KataDetached};
pub use install::{InstallError, firecracker_installation_manifests, pod_installation_manifests};
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub use kata::{
    KataCollectionReceipt, KataObservationError, KataQemuObservation, KataQemuWorkload,
    authorize_kata_start_on_node, confirm_kata_collection_on_node, observe_kata_on_node,
    prepare_kata_start_on_node,
};
pub use kata_cni::{KATA_DETACHED_CNI_DIR, KataDetachedSubnet, kata_detached_cni};
pub use kata_receipt::{KataCollection, KataVmBinding, KataVmWitness};
pub use network::operator_network_policy;
#[cfg(target_os = "linux")]
pub use node_exec::{NodeCommand, NodeExecError, NodeExit, execute_on_node};
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub use node_route::KataNodeConfiguration;
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    feature = "node-firecracker"
))]
pub use node_route::{FirecrackerNodeRouter, FirecrackerNodeServer};
#[cfg(target_os = "linux")]
pub use node_route::{NodeInventory, NodeRoute, NodeRouter, NodeWorker, RouteError};
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    feature = "runtime",
    feature = "node-firecracker"
))]
pub use node_vm::native::desktop::DesktopPlacement;
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    feature = "node-firecracker"
))]
pub use node_vm::native::{
    NODE_VM_JOURNAL_SCHEMA, NodeVmBoot, NodeVmController, NodeVmJournal, NodeVmLaunchRequest,
    NodeVmPhase, NodeVmProgress, NodeVmRecord, NodeVmReservation, NodeVmReservationPhase,
    NodeVmWorker, NodeVmWorkerError,
};
pub use node_vm::{NodeVmIntent, NodeVmPlacement, NodeVmPlacementError, NodeVmScope};
#[cfg(target_os = "linux")]
pub use operator::run_operator_with_node_router;
pub use operator::{OperatorError, run_operator};
pub use rbac::{
    control_identity, control_rbac, node_reader_identity, node_reader_rbac, operator_identity,
    operator_rbac,
};
pub use reservation::nvidia_admission::{
    NvidiaAdmissionError, NvidiaAdmissionReceipt, verify_nvidia_admission,
};
pub use reservation::{
    AllocationPhase, AllocationSpec, AllocationStatus, InitCancellation, Isolation,
    NativePodBinding, NativePodExit, Outcome, PodAllocation, PodTerminationReceipt, ReconcileError,
    Reconciler, Scope, allocation_crd,
};
#[cfg(feature = "postgres")]
pub use volume::{
    DurableKubeVolumes, KUBERNETES_VOLUME_ATTACHMENT_SCHEMA, KUBERNETES_VOLUME_JOURNAL_SCHEMA,
    KubernetesVolumeBacking, KubernetesVolumePhase, KubernetesVolumeRecord,
};
pub use volume::{
    KubernetesVolumeIntent, KubernetesVolumeMount, KubernetesVolumeScope, VolumeError,
    volume_admission, volume_writer_identity, volume_writer_rbac,
};
