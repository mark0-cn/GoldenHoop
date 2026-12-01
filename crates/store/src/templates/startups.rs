//! Private original execution admission. No live profile advertises startup
//! until scheduling, recovery, memory continuation and actual tests are complete.
use super::*;
mod continuation;
mod dispatch;
pub(crate) use continuation::copy_continuation;

#[derive(Debug, Clone)]
pub struct StoredTemplateStartup {
    pub target: Uuid,
    pub origin_target: Uuid,
    pub version: Uuid,
    pub execution: Uuid,
    pub source_execution: Option<Uuid>,
    pub retained: Option<super::super::RestoredExecutionBinding>,
    pub started_at: Option<DateTime<Utc>>,
    pub version_sha256: String,
    pub command_sha256: String,
    pub binding_sha256: String,
    pub dispatched: bool,
    pub acknowledged: bool,
}

impl StoredTemplateStartup {
    fn fingerprint(&self) -> Result<String, ApiError> {
        let mut digest = Sha256::new();
        digest.update(if self.source_execution.is_some() {
            b"goldenhoop.template-startup.binding.v2\0"
        } else {
            b"goldenhoop.template-startup.binding.v1\0"
        });
        digest.update(encode(&(
            self.target,
            self.origin_target,
            self.version,
            self.execution,
            &self.version_sha256,
            &self.command_sha256,
        ))?);
        if let Some(source) = self.source_execution {
            let retained = self
                .retained
                .as_ref()
                .ok_or_else(|| conflict("retained startup has no original agent binding"))?;
            digest.update(encode(&(
                source,
                retained.target_id,
                retained.source_execution_id,
                retained.agent_id,
                retained.agent_sandbox_id,
                retained.event_offset,
                self.started_at
                    .ok_or_else(|| conflict("retained startup has no original start time"))?,
            ))?);
        }
        Ok(format!("{:x}", digest.finalize()))
    }
}

pub(super) async fn load(
    tx: &mut crate::MetadataTx<'_>,
    target: Uuid,
) -> Result<Option<StoredTemplateStartup>, ApiError> {
    let Some(row) = sqlx::query("SELECT * FROM sandbox_startups WHERE target_id=$1")
        .bind(target.to_string())
        .fetch_optional(&mut **tx)
        .await
        .map_err(db)?
    else {
        return Ok(None);
    };
    let value = StoredTemplateStartup {
        target,
        origin_target: Uuid::parse_str(row.try_get("origin_target_id").map_err(db)?)
            .map_err(|_| internal())?,
        version: Uuid::parse_str(row.try_get("version_id").map_err(db)?).map_err(|_| internal())?,
        execution: Uuid::parse_str(row.try_get("execution_id").map_err(db)?)
            .map_err(|_| internal())?,
        source_execution: row
            .try_get::<Option<&str>, _>("source_execution_id")
            .map_err(db)?
            .map(Uuid::parse_str)
            .transpose()
            .map_err(|_| internal())?,
        retained: sqlx::query("SELECT * FROM restored_execution_bindings WHERE execution_id=$1")
            .bind(row.try_get::<&str, _>("execution_id").map_err(db)?)
            .fetch_optional(&mut **tx)
            .await
            .map_err(db)?
            .as_ref()
            .map(super::super::restorations::binding)
            .transpose()?,
        started_at: row
            .try_get::<Option<&str>, _>("started_at")
            .map_err(db)?
            .map(str::parse)
            .transpose()
            .map_err(|_| internal())?,
        version_sha256: row.try_get("version_sha256").map_err(db)?,
        command_sha256: row.try_get("command_sha256").map_err(db)?,
        binding_sha256: row.try_get("binding_sha256").map_err(db)?,
        dispatched: row.try_get::<crate::DbFlag, _>("dispatched").map_err(db)?.0,
        acknowledged: row
            .try_get::<crate::DbFlag, _>("acknowledged")
            .map_err(db)?
            .0,
    };
    let version = load_version(tx, value.version).await?;
    let command = version
        .definition
        .definition
        .startup
        .as_ref()
        .ok_or_else(|| conflict("startup binding has no original frozen startup command"))?;
    let allocation = sqlx::query(
        "SELECT version_id,version_sha256 FROM template_allocations WHERE target_id=$1",
    )
    .bind(value.origin_target.to_string())
    .fetch_one(&mut **tx)
    .await
    .map_err(db)?;
    let execution = sqlx::query("SELECT sandbox_id,spec,payload,state FROM executions WHERE id=$1")
        .bind(value.execution.to_string())
        .fetch_one(&mut **tx)
        .await
        .map_err(db)?;
    let payload: Execution = decode(execution.try_get("payload").map_err(db)?)?;
    if value.version != version.pin.version
        || value.version_sha256 != version.pin.version_sha256
        || allocation.try_get::<&str, _>("version_id").map_err(db)? != value.version.to_string()
        || allocation
            .try_get::<&str, _>("version_sha256")
            .map_err(db)?
            != value.version_sha256
        || execution.try_get::<&str, _>("sandbox_id").map_err(db)? != target.to_string()
        || execution.try_get::<&str, _>("spec").map_err(db)? != encode(command)?
        || value.command_sha256 != fingerprint(command)?
        || value.binding_sha256 != value.fingerprint()?
        || value.acknowledged && !value.dispatched
        || value.acknowledged && value.started_at.is_none()
        || payload.id != value.execution
        || payload.sandbox_id != value.target
        || execution.try_get::<&str, _>("state").map_err(db)? != tag(&payload.state)?
        || value
            .started_at
            .is_some_and(|expected| payload.started_at != Some(expected))
    {
        return Err(conflict(
            "startup differs from its original immutable allocation",
        ));
    }
    continuation::validate(tx, &value).await?;
    Ok(Some(value))
}

pub(super) async fn admit(
    tx: &mut crate::MetadataTx<'_>,
    target: Uuid,
    original: &StoredTemplateVersion,
) -> Result<(), ApiError> {
    let Some(command) = &original.definition.definition.startup else {
        return Ok(());
    };
    let execution = Uuid::new_v4();
    super::super::executions::insert_pending(tx, target, execution, command).await?;
    let mut binding = StoredTemplateStartup {
        target,
        origin_target: target,
        version: original.pin.version,
        execution,
        source_execution: None,
        retained: None,
        started_at: None,
        version_sha256: original.pin.version_sha256.clone(),
        command_sha256: fingerprint(command)?,
        binding_sha256: String::new(),
        dispatched: false,
        acknowledged: false,
    };
    binding.binding_sha256 = binding.fingerprint()?;
    sqlx::query("INSERT INTO sandbox_startups(target_id,origin_target_id,version_id,execution_id,version_sha256,command_sha256,binding_sha256,created_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8)")
        .bind(target.to_string()).bind(target.to_string()).bind(binding.version.to_string())
        .bind(execution.to_string()).bind(&binding.version_sha256).bind(&binding.command_sha256)
        .bind(&binding.binding_sha256).bind(Utc::now().to_rfc3339())
        .execute(&mut **tx).await.map_err(db)?;
    Ok(())
}

/// A startup-bearing target cannot silently take the no-startup activation path.
pub(crate) async fn require_activation(
    tx: &mut crate::MetadataTx<'_>,
    target: Uuid,
) -> Result<(), ApiError> {
    let Some(value) = load(tx, target).await? else {
        let crate::DbFlag(expected) = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM template_allocations a JOIN template_versions v ON v.id=a.version_id WHERE a.target_id=$1 AND json_type(v.definition,'$.definition.startup')='object')")
            .bind(target.to_string()).fetch_one(&mut **tx).await.map_err(db)?;
        return if expected {
            Err(conflict("original startup execution binding is missing"))
        } else {
            Ok(())
        };
    };
    let row = sqlx::query("SELECT payload,cancel_requested FROM executions WHERE id=$1")
        .bind(value.execution.to_string())
        .fetch_one(&mut **tx)
        .await
        .map_err(db)?;
    let execution: Execution = decode(row.try_get("payload").map_err(db)?)?;
    let observed = execution.started_at.is_some()
        && execution.started_at == value.started_at
        && match execution.state {
            ExecutionState::Running => execution.cleanup == CleanupState::Pending,
            ExecutionState::Succeeded => {
                execution.exit_code == Some(0) && execution.cleanup == CleanupState::Complete
            }
            _ => false,
        };
    if execution.id != value.execution
        || execution.sandbox_id != target
        || !value.acknowledged
        || row
            .try_get::<crate::DbFlag, _>("cancel_requested")
            .map_err(db)?
            .0
        || !observed
    {
        return Err(conflict(
            "startup target requires its original acknowledged execution observation",
        ));
    }
    Ok(())
}

impl Store {
    pub async fn template_startup(
        &self,
        target: Uuid,
    ) -> Result<Option<StoredTemplateStartup>, ApiError> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let value = load(&mut tx, target).await?;
        tx.commit().await.map_err(db)?;
        Ok(value)
    }
}
