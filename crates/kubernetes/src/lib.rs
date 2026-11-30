//! Internal Kubernetes Pod reservation. No workload execution is registered.

mod admission;
mod operator;
mod rbac;
mod reservation;

pub use admission::operator_admission;
pub use operator::{OperatorError, run_operator};
pub use rbac::{operator_identity, operator_rbac};
pub use reservation::{
    AllocationPhase, AllocationSpec, AllocationStatus, Isolation, Outcome, PodAllocation,
    ReconcileError, Reconciler, Scope, allocation_crd,
};
