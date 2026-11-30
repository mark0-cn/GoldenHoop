//! Internal Kubernetes Pod reservation. No workload execution is registered.

mod admission;
mod network;
mod operator;
mod rbac;
mod reservation;

pub use admission::operator_admission;
pub use network::operator_network_policy;
pub use operator::{OperatorError, run_operator};
pub use rbac::{operator_identity, operator_rbac};
pub use reservation::{
    AllocationPhase, AllocationSpec, AllocationStatus, Isolation, Outcome, PodAllocation,
    ReconcileError, Reconciler, Scope, allocation_crd,
};
