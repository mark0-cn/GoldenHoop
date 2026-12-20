//! Public security metadata. Verification digests and provider secrets are private.
use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Operation classes granted to a scoped API key. Resource scope and route-specific checks also apply.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum KeyPermission {
    Read,
    Write,
    Execute,
    /// Update the network policy of a permitted sandbox.
    Network,
    /// Explicit catalog management authority; public routes also require All
    /// resources and ordinary Read/Write. Does not grant sandbox allocation.
    Templates,
    /// Global template-to-sandbox allocation; separate from catalog management.
    TemplateUse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum KeyResources {
    All,
    Sandboxes(BTreeSet<Uuid>),
}

impl KeyResources {
    /// Return whether the sandbox is in scope. Callers must also check the required permission and key validity.
    pub fn permits(&self, sandbox: Uuid) -> bool {
        match self {
            Self::All => true,
            Self::Sandboxes(ids) => ids.contains(&sandbox),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateApiKey {
    pub permissions: BTreeSet<KeyPermission>,
    pub resources: KeyResources,
    /// UTC instant at which the key must stop authorizing requests.
    pub expires_at: DateTime<Utc>,
}

/// Inspectable grant metadata. The bearer token is returned separately at issuance.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ApiKey {
    pub id: Uuid,
    /// Operation classes granted to the key.
    pub permissions: BTreeSet<KeyPermission>,
    pub resources: KeyResources,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
}

/// The bearer token is returned once. No Debug implementation may print it.
#[derive(Serialize, Deserialize, utoipa::ToSchema)]
pub struct ApiKeyIssued {
    pub key: ApiKey,
    /// Secret bearer token for authentication. Store it securely at issuance.
    pub token: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AuditActor {
    Bootstrap,
    ApiKey,
    Anonymous,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AuditAction {
    Read,
    Write,
    Execute,
    Network,
    KeyCreate,
    KeyRevoke,
    AuditRead,
    Unknown,
    Sandbox,
    Operation,
    Execution,
    Context,
    CodeRun,
    Artifact,
    Credential,
    Template,
    TemplateAllocate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AuditPhase {
    RequestStarted,
    AuthorizationDenied,
    /// An HTTP response was returned; the resource may still be changing.
    HttpReturned,
    Observed,
    Created,
    Revoked,
    /// An existing stream lost authorization.
    StreamRevoked,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AuditEvent {
    pub actor: AuditActor,
    pub key_id: Option<Uuid>,
    pub request_id: Option<Uuid>,
    pub target_id: Option<Uuid>,
    pub sandbox_id: Option<Uuid>,
    pub action: AuditAction,
    pub phase: AuditPhase,
    pub http_status: Option<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AuditRecord {
    pub sequence: u64,
    pub timestamp: DateTime<Utc>,
    #[serde(flatten)]
    pub event: AuditEvent,
    /// Only trusted lifecycle enums and revision numbers, never error text.
    pub observation: Option<serde_json::Value>,
}

/// A page of the audit log with a fixed upper sequence bound.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AuditPage {
    pub items: Vec<AuditRecord>,
    /// Exclusive lower cursor for the next page, or `None` at the end.
    pub next_after: Option<u64>,
    /// Freeze this bound on subsequent pages, including audit-read events.
    pub through_sequence: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRole {
    Viewer,
    Developer,
    Maintainer,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AgentPolicy {
    pub role: AgentRole,
    #[serde(default)]
    pub save: bool,
    #[serde(default)]
    pub auto_save: bool,
    #[serde(default)]
    pub wake: bool,
    /// Release or restart only the original QEMU project. Legacy grants have
    /// no power-management permission, even if they already allow wake.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub power: bool,
    #[serde(default)]
    pub network: bool,
    #[serde(default)]
    pub delete: bool,
    /// Maximum distinct command or session submissions in this grant. Zero means unrestricted.
    #[serde(default)]
    pub max_runs: u32,
}
impl AgentPolicy {
    pub fn valid(&self) -> bool {
        (!self.auto_save || self.save)
            && (!self.power || (self.role != AgentRole::Viewer && self.wake))
            && (self.role == AgentRole::Maintainer || !(self.network || self.delete))
            && (self.role != AgentRole::Viewer || !(self.save || self.wake || self.max_runs > 0))
            && self.max_runs <= 10000
    }
    pub fn permissions(&self, online: bool) -> BTreeSet<KeyPermission> {
        use KeyPermission::*;
        let mut p = BTreeSet::from([Read]);
        if self.role != AgentRole::Viewer {
            p.extend([Write, Execute]);
            if online {
                p.insert(Network);
            }
        }
        p
    }
}
