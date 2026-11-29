//! Private atomic admission. No public allocation authority is granted here.
use super::*;
use goldenhoop_runtime::RootfsRestoreRequest;

#[derive(Debug, Clone)]
pub struct StoredTemplateAllocation {
    pub template: Uuid,
    pub version: Uuid,
    pub version_sha256: String,
    pub pin_request_sha256: String,
    pub request_sha256: String,
    pub restoration: StoredRootfsRestoration,
    pub startup: Option<StoredTemplateStartup>,
}

fn require_original(
    value: &StoredTemplateVersion,
    request: &RootfsRestoreRequest,
) -> Result<(), ApiError> {
    if value.pin.defaults.is_none()
        || request.snapshot_id != value.pin.snapshot_id
        || request.source != value.pin.source
        || encode(&request.manifest)? != encode(&value.pin.manifest)?
        || request.reference != value.pin.reference
        || encode(&request.request)? != encode(&value.definition.definition.defaults)?
    {
        return Err(conflict(
            "template allocation differs from its original frozen version",
        ));
    }
    request.validate_identity()
}

pub(super) async fn load(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    target: Uuid,
) -> Result<StoredTemplateAllocation, ApiError> {
    let row = sqlx::query("SELECT * FROM template_allocations WHERE target_id=?")
        .bind(target.to_string())
        .fetch_optional(&mut **tx)
        .await
        .map_err(db)?
        .ok_or_else(|| not_found("template allocation"))?;
    let version =
        Uuid::parse_str(row.try_get("version_id").map_err(db)?).map_err(|_| internal())?;
    let original = load_version(tx, version).await?;
    let restoration = super::super::rootfs_restorations::load(tx, target).await?;
    require_original(&original, &restoration.request)?;
    let value = StoredTemplateAllocation {
        template: original.pin.template,
        version,
        version_sha256: row.try_get("version_sha256").map_err(db)?,
        pin_request_sha256: row.try_get("pin_request_sha256").map_err(db)?,
        request_sha256: row.try_get("request_sha256").map_err(db)?,
        restoration,
        startup: super::startups::load(tx, target).await?,
    };
    if value.version_sha256 != original.pin.version_sha256
        || value.pin_request_sha256 != original.pin.fingerprint()?
        || value.request_sha256 != value.restoration.request.fingerprint()?
    {
        return Err(conflict(
            "template target reference differs from its immutable original intent",
        ));
    }
    if value.startup.is_some() != original.definition.definition.startup.is_some() {
        return Err(conflict(
            "template allocation lost its original startup execution binding",
        ));
    }
    Ok(value)
}

pub(super) async fn pending(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    version: Uuid,
) -> Result<bool, ApiError> {
    let targets: Vec<String> = sqlx::query_scalar(
        "SELECT target_id FROM template_allocations WHERE version_id=? ORDER BY target_id",
    )
    .bind(version.to_string())
    .fetch_all(&mut **tx)
    .await
    .map_err(db)?;
    let mut retained = false;
    for target in targets {
        let target = Uuid::parse_str(&target).map_err(|_| internal())?;
        // Validate the original binding and copy receipt before releasing a hold.
        let value = load(tx, target).await?;
        retained |= !value.restoration.materialized && !value.restoration.collected;
    }
    Ok(retained)
}

impl Store {
    pub async fn template_allocation(
        &self,
        target: Uuid,
    ) -> Result<StoredTemplateAllocation, ApiError> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let value = load(&mut tx, target).await?;
        tx.commit().await.map_err(db)?;
        Ok(value)
    }

    /// Explicit immutable version, exact defaults, original target and operation.
    /// A retry resolves before live availability or retirement checks, even when
    /// the accepted target has since been collected. This performs no native IO.
    pub async fn create_template_allocation(
        &self,
        template: Uuid,
        version: Uuid,
        profile: &RuntimeProfile,
        key: &str,
    ) -> Result<StoredTemplateAllocation, ApiError> {
        if template.is_nil() || version.is_nil() {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "template and version must be nonnil",
            ));
        }
        let target = Uuid::new_v4();
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        if let Some(previous) = reserve(
            &mut tx,
            &format!("templates:{template}:allocate"),
            key,
            &fingerprint(&(template, version))?,
            target,
        )
        .await?
        {
            let value = load(&mut tx, previous).await?;
            if value.template != template || value.version != version {
                return Err(conflict(
                    "allocation retry differs from its original version",
                ));
            }
            tx.commit().await.map_err(db)?;
            return Ok(value);
        }
        let original = load_version(&mut tx, version).await?;
        if original.pin.template != template {
            return Err(not_found("template version"));
        }
        let catalog = load_template(&mut tx, template).await?;
        if original.pin.defaults.is_none() {
            return Err(ApiError::new(
                ErrorCode::UnsupportedCapability,
                "legacy content-only versions cannot allocate targets",
            ));
        }
        if catalog.retired
            || original.phase != TemplateVersionPhase::Ready
            || !original.source_reserved
        {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "allocation requires an active Ready template version",
            ));
        }
        original.definition.validate()?;
        if original.definition.definition.startup.is_some() {
            goldenhoop_core::require_capability(profile, Capability::TemplateStartup)?;
            goldenhoop_core::require_capability(profile, Capability::Commands)?;
        }
        let request = RestoreSnapshot {
            target: original.definition.definition.defaults.clone(),
        };
        super::super::rootfs_restorations::admit(
            &mut tx,
            profile,
            original.pin.snapshot_id,
            &request,
            target,
        )
        .await?;
        let restoration = super::super::rootfs_restorations::load(&mut tx, target).await?;
        require_original(&original, &restoration.request)?;
        sqlx::query("INSERT INTO template_allocations(target_id,version_id,version_sha256,pin_request_sha256,request_sha256,created_at) VALUES(?,?,?,?,?,?)")
            .bind(target.to_string()).bind(version.to_string()).bind(&original.pin.version_sha256)
            .bind(original.pin.fingerprint()?).bind(restoration.request.fingerprint()?)
            .bind(Utc::now().to_rfc3339()).execute(&mut *tx).await.map_err(db)?;
        super::startups::admit(&mut tx, target, &original).await?;
        let value = load(&mut tx, target).await?;
        tx.commit().await.map_err(db)?;
        Ok(value)
    }

    /// Retirement is irreversible, so after this gate no new copy can enter.
    /// Check before native close as well as when recording its acknowledgement.
    pub async fn template_version_can_close(&self, version: Uuid) -> Result<bool, ApiError> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let value = load_version(&mut tx, version).await?;
        let ready = match value.phase {
            TemplateVersionPhase::Closed => false,
            TemplateVersionPhase::Retiring => !pending(&mut tx, version).await?,
            _ => {
                return Err(ApiError::new(
                    ErrorCode::InvalidState,
                    "template version has no retirement intent",
                ));
            }
        };
        tx.commit().await.map_err(db)?;
        Ok(ready)
    }
}
