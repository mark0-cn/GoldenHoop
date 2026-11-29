//! Public catalog resources. Native references and receipts never cross this API.
use crate::{ApiError, CommandSpec, CreateSandbox, Execution, Operation, Sandbox};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateTemplate {
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TemplateSpec {
    pub defaults: CreateSandbox,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup: Option<CommandSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PublishTemplateVersion {
    pub snapshot_id: Uuid,
    pub definition: TemplateSpec,
    /// None means there must be no current version, including on exact retries.
    pub expected_current: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AllocateTemplateVersion {
    /// Always explicit. A moving current pointer cannot redirect an exact retry.
    pub version_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TemplateAllocation {
    pub template_id: Uuid,
    pub version_id: Uuid,
    pub version_sha256: String,
    pub sandbox: Sandbox,
    pub operation: Operation,
    /// Original startup execution, when specified by this immutable version.
    /// Running records a launch observation, not application health.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup: Option<Execution>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TemplateState {
    Active,
    Retiring,
    Retired,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct Template {
    pub id: Uuid,
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub state: TemplateState,
    pub current_version: Option<Uuid>,
    pub create_operation: Uuid,
    pub retire_operation: Option<Uuid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TemplateVersionState {
    Pending,
    Verifying,
    Ready,
    Unknown,
    Retiring,
    Closed,
    /// Earlier private content-only keys have no validated machine defaults.
    LegacyUnverified,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TemplateVersion {
    pub id: Uuid,
    pub template_id: Uuid,
    pub snapshot_id: Uuid,
    pub definition: TemplateSpec,
    pub version_sha256: String,
    pub expected_current: Option<Uuid>,
    pub state: TemplateVersionState,
    pub created_at: DateTime<Utc>,
    pub publication_operation: Uuid,
    pub retire_operation: Option<Uuid>,
    pub error: Option<ApiError>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TemplateCreated {
    pub template: Template,
    pub operation: Operation,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TemplateVersionCreated {
    pub version: TemplateVersion,
    pub operation: Operation,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TemplatePage {
    pub items: Vec<Template>,
    pub next_cursor: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TemplateVersionPage {
    pub items: Vec<TemplateVersion>,
    pub next_cursor: Option<Uuid>,
}
