//! Internal Kubernetes Pod reservation. No workload execution is registered.

mod reservation;

pub use reservation::{
    AllocationPhase, AllocationSpec, AllocationStatus, Isolation, Outcome, PodAllocation,
    ReconcileError, Reconciler, Scope, allocation_crd,
};
