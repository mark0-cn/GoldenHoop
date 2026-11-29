//! Private catalog state. Never return the frozen source handle/reference through
//! a public API. A future public projection must use explicit resource DTOs.
use super::*;
use goldenhoop_runtime::RootfsPinRequest;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemplateDefinition {
    pub defaults: CreateSandbox,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup: Option<CommandSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrozenTemplateDefinition {
    pub format: u16,
    pub definition: TemplateDefinition,
    /// A fixed admission ceiling, not a live availability claim.
    pub profile_ceiling: RuntimeProfile,
    pub source_manifest: SnapshotManifest,
    pub source_handle: RuntimeHandle,
    pub source_reference: serde_json::Value,
}
impl FrozenTemplateDefinition {
    pub(super) fn normalize(
        profile: &RuntimeProfile,
        source: &StoredSnapshot,
        original: &StoredSandbox,
        definition: &TemplateDefinition,
    ) -> Result<Self, ApiError> {
        if source.snapshot.kind != SnapshotKind::Rootfs
            || source.snapshot.state != SnapshotState::Ready
            || source.source_fenced
            || source.snapshot.cleanup != CleanupState::Pending
            || source.snapshot.source_sandbox_id != original.sandbox.id
        {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "template publication requires Ready released rootfs source",
            ));
        }
        goldenhoop_core::require_capability(profile, Capability::RootfsSnapshot)?;
        let mut ceiling = profile.clone();
        ceiling.reason = None;
        let value = Self {
            format: 1,
            definition: definition.clone(),
            profile_ceiling: ceiling,
            source_manifest: source.snapshot.manifest.clone().ok_or_else(internal)?,
            source_handle: source.source_handle.clone(),
            source_reference: source.runtime_reference.clone().ok_or_else(internal)?,
        };
        value.validate()?;
        if value.definition.defaults.profile != original.request.profile
            || value.definition.defaults.image != original.request.image
            || value.definition.defaults.feature_limit != original.request.feature_limit
        {
            return Err(conflict(
                "template defaults differ from the original source ceiling",
            ));
        }
        Ok(value)
    }
    pub fn validate(&self) -> Result<(), ApiError> {
        goldenhoop_core::validate_create(&self.profile_ceiling, &self.definition.defaults)?;
        goldenhoop_core::require_capability(&self.profile_ceiling, Capability::RootfsSnapshot)?;
        if let Some(startup) = &self.definition.startup {
            goldenhoop_core::require_capability(
                &self.profile_ceiling,
                Capability::TemplateStartup,
            )?;
            goldenhoop_core::require_capability(&self.profile_ceiling, Capability::Commands)?;
            goldenhoop_core::validate_command(startup)?;
        }
        if self.definition.defaults.child_budget.is_some()
            || self.definition.defaults.feature_limit.is_some()
            || self.definition.defaults.network != NetworkPolicy::default()
        {
            return Err(ApiError::new(
                ErrorCode::UnsupportedCapability,
                "template content publication currently requires the isolated native feature set",
            ));
        }
        if self.format != 1
            || self.profile_ceiling.reason.is_some()
            || self.source_handle.profile != self.definition.defaults.profile
            || self.source_manifest.image_digest != self.definition.defaults.image
            || encode(self)?.len() > 131_072
            || encode(&self.source_reference)?.len() > 65_536
        {
            return Err(conflict(
                "normalized template definition differs from its source",
            ));
        }
        // Reuse the generic source/manifest contract without assigning a real
        // publication identity. These fixed nonnil values grant no backend call.
        self.pin(
            Uuid::from_u128(1),
            Uuid::from_u128(2),
            Uuid::from_u128(3),
            "0".repeat(64),
        )
        .validate_identity()
    }
    pub fn fingerprint(&self) -> Result<String, ApiError> {
        self.validate()?;
        let mut digest = Sha256::new();
        digest.update(b"goldenhoop.template-version.definition.v1\0");
        digest.update(encode(self)?);
        Ok(format!("{:x}", digest.finalize()))
    }
    pub(super) fn pin(
        &self,
        template: Uuid,
        version: Uuid,
        publication: Uuid,
        version_sha256: String,
    ) -> RootfsPinRequest {
        RootfsPinRequest {
            snapshot_id: self.source_manifest.id,
            template,
            version,
            publication,
            version_sha256,
            source: self.source_handle.clone(),
            manifest: self.source_manifest.clone(),
            reference: self.source_reference.clone(),
            defaults: Some(Box::new(self.definition.defaults.clone())),
        }
    }
}

#[derive(Debug, Clone)]
pub struct StoredTemplate {
    pub id: Uuid,
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub create_operation: Uuid,
    pub current_version: Option<Uuid>,
    pub retired: bool,
    pub retire_operation: Option<Uuid>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TemplateVersionPhase {
    Pending,
    Verifying,
    Ready,
    Unknown,
    Retiring,
    Closed,
}
#[derive(Debug, Clone)]
pub struct StoredTemplateVersion {
    pub definition: FrozenTemplateDefinition,
    pub pin: RootfsPinRequest,
    pub expected_current: Option<Uuid>,
    pub phase: TemplateVersionPhase,
    pub dispatched: bool,
    pub source_reserved: bool,
    pub created_at: DateTime<Utc>,
    pub retire_operation: Option<Uuid>,
    pub error: Option<ApiError>,
    pub close_receipt: Option<serde_json::Value>,
}
