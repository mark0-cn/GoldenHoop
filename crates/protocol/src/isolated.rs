use crate::{Capability, NetworkPolicy, Operation, ResourceLimits, Sandbox};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use utoipa::ToSchema;
use uuid::Uuid;

/// Allocate a separate child sandbox using its parent's profile and reserved resources.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateIsolatedSession {
    /// Child image reference. If omitted, the child uses the parent's image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Workload limits drawn from the parent's child budget. Defaults to
    /// [`ResourceLimits::default`].
    #[serde(default)]
    pub resources: ResourceLimits,
    /// Requested lifetime in seconds. The child's expiry cannot exceed the parent's absolute
    /// deadline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl_seconds: Option<u64>,
    /// Features that must be available within the child's effective ceiling.
    #[serde(default)]
    pub required_capabilities: BTreeSet<Capability>,
    /// Extra resources this child reserves for its own children.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_budget: Option<ResourceLimits>,
    /// Optional subset of the parent's callable features. The effective ceiling is fixed at
    /// creation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature_limit: Option<BTreeSet<Capability>>,
    /// Child network policy. When omitted, the parent's creation policy supplies the default;
    /// ancestor constraints still apply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<NetworkPolicy>,
    #[serde(default)]
    pub metadata: BTreeMap<String, String>,
}

/// Use the envelope and child reservations to account for a subtree. A child continues to
/// consume its reservation until collection is confirmed.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SandboxScope {
    pub sandbox_id: Uuid,
    /// Direct parent; absent for the root.
    pub parent_id: Option<Uuid>,
    pub root_id: Uuid,
    /// Number of parent edges to the root, starting at zero for the root.
    pub depth: u8,
    /// Extra capacity reserved for direct children and their own reservations.
    pub child_budget: Option<ResourceLimits>,
    /// Immutable workload resources plus additional child reservation.
    pub envelope: ResourceLimits,
    /// Logical allocations held by uncollected children, not measured runtime use.
    pub allocated_to_children: ResourceLimits,
    /// Fixed at child creation, even if additional features later become available on its
    /// profile.
    pub feature_limit: Option<BTreeSet<Capability>>,
    pub observed_at: DateTime<Utc>,
}

/// Use `sandbox.id` with the regular sandbox APIs to operate on the child; `scope` records its
/// parent and resource reservation.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct IsolatedSessionCreated {
    pub sandbox: Sandbox,
    pub scope: SandboxScope,
    pub operation: Operation,
}
