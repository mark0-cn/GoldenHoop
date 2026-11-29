//! A memory continuation adopts an already captured agent execution, never Start.
use super::*;

pub(super) async fn validate(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    value: &StoredTemplateStartup,
) -> Result<(), ApiError> {
    match (value.source_execution, value.retained.as_ref()) {
        (None, None) if value.target == value.origin_target => Ok(()),
        (Some(source), Some(retained))
            if value.target != value.origin_target
                && retained.target_id == value.target
                && retained.source_execution_id == source
                && source != value.execution
                && value.dispatched =>
        {
            let original = sqlx::query("SELECT origin_target_id,version_id,version_sha256,command_sha256,started_at FROM sandbox_startups WHERE execution_id=?")
                .bind(source.to_string()).fetch_one(&mut **tx).await.map_err(db)?;
            if original
                .try_get::<&str, _>("origin_target_id")
                .map_err(db)?
                != value.origin_target.to_string()
                || original.try_get::<&str, _>("version_id").map_err(db)?
                    != value.version.to_string()
                || original.try_get::<&str, _>("version_sha256").map_err(db)?
                    != value.version_sha256
                || original.try_get::<&str, _>("command_sha256").map_err(db)?
                    != value.command_sha256
                || original
                    .try_get::<Option<&str>, _>("started_at")
                    .map_err(db)?
                    .map(str::parse::<DateTime<Utc>>)
                    .transpose()
                    .map_err(|_| internal())?
                    != value.started_at
            {
                return Err(conflict(
                    "retained startup differs from its original allocation lineage",
                ));
            }
            Ok(())
        }
        _ => Err(conflict(
            "startup has no valid fresh or retained execution binding",
        )),
    }
}

pub(crate) async fn copy_continuation(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    source_sandbox: Uuid,
    source_execution: Uuid,
    execution: &Execution,
) -> Result<(), ApiError> {
    let Some(original) = load(tx, source_sandbox).await? else {
        return Ok(());
    };
    if original.execution != source_execution {
        return Ok(());
    }
    if !original.acknowledged
        || original.started_at.is_none()
        || original.started_at != execution.started_at
        || execution.state != ExecutionState::Unknown
    {
        return Err(conflict(
            "memory startup continuation has no original captured start observation",
        ));
    }
    let row = sqlx::query("SELECT * FROM restored_execution_bindings WHERE execution_id=?")
        .bind(execution.id.to_string())
        .fetch_one(&mut **tx)
        .await
        .map_err(db)?;
    let retained = super::super::super::restorations::binding(&row)?;
    let mut value = StoredTemplateStartup {
        target: execution.sandbox_id,
        origin_target: original.origin_target,
        version: original.version,
        execution: execution.id,
        source_execution: Some(source_execution),
        retained: Some(retained),
        started_at: execution.started_at,
        version_sha256: original.version_sha256,
        command_sha256: original.command_sha256,
        binding_sha256: String::new(),
        dispatched: true,
        acknowledged: false,
    };
    value.binding_sha256 = value.fingerprint()?;
    sqlx::query("INSERT INTO sandbox_startups(target_id,origin_target_id,version_id,execution_id,source_execution_id,version_sha256,command_sha256,binding_sha256,dispatched,started_at,created_at) VALUES(?,?,?,?,?,?,?,?,1,?,?)")
        .bind(value.target.to_string()).bind(value.origin_target.to_string()).bind(value.version.to_string())
        .bind(value.execution.to_string()).bind(source_execution.to_string()).bind(&value.version_sha256)
        .bind(&value.command_sha256).bind(&value.binding_sha256).bind(value.started_at.map(|time| time.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true)))
        .bind(Utc::now().to_rfc3339()).execute(&mut **tx).await.map_err(db)?;
    Ok(())
}
