//! Inventory checks run within the writer transaction. A shared preset is
//! charged to the team, a private preset to its account. Service connections
//! belong to an account and can be reused across environments.
use super::*;
use goldenhoop_protocol::capacity::limit;

pub(super) async fn infer(
    tx: &mut MetadataTx<'_>,
    spec: &CreateSandbox,
) -> Result<Option<String>, ApiError> {
    if qemu::profile(&spec.profile) {
        return Ok(spec
            .image
            .split_once('@')
            .and_then(|(name, _)| qemu::version(name).map(|_| name.to_string())));
    }
    let catalog: Vec<CatalogItem> = read(tx, IMAGES).await?.unwrap_or_default();
    Ok(catalog
        .into_iter()
        .find(|t| t.profile == spec.profile && t.image == spec.image)
        .map(|t| t.name))
}

pub(crate) async fn check_batch(
    tx: &mut MetadataTx<'_>,
    req: &CreateSandboxBatch,
) -> Result<(), ApiError> {
    let b = budget(tx).await?;
    if b.inactive() {
        return Ok(());
    }
    b.require_fresh()?;
    let name = infer(tx, &req.template).await?.unwrap_or_default();
    check(
        "effective",
        &b.effective(Uuid::nil(), &name),
        Metric::Batch,
        0,
        req.replicas.into(),
    )
}

/// A pool belongs to its installation. Count all active pools for the
/// installation, and count only matching profiles + images for the template.
pub(crate) async fn pool_ceiling(
    tx: &mut MetadataTx<'_>,
    spec: &CreateSandboxPool,
    create: bool,
) -> Result<i64, ApiError> {
    let b = budget(tx).await?;
    let name = infer(tx, &spec.template).await?.unwrap_or_default();
    let ceiling = limit(
        &b.effective(Uuid::nil(), &name),
        Metric::WarmIdle,
        u64::from(MAX_WORKBENCH_IDLE),
    );
    if create {
        b.require_fresh()?;
        if u64::from(spec.idle_replicas) > ceiling {
            return Err(exceeded(
                "effective",
                Metric::WarmIdle,
                0,
                spec.idle_replicas.into(),
                ceiling,
            ));
        }
        let rows: Vec<String> =
            sqlx::query_scalar("SELECT spec FROM sandbox_pools WHERE retired_at IS NULL")
                .fetch_all(&mut **tx)
                .await
                .map_err(db)?;
        let mut global = b.document.policy.global.clone();
        goldenhoop_protocol::capacity::tighten(&mut global, &b.automatic);
        if b.observation.is_none() {
            global.entry(Metric::WarmPools).or_insert(16);
        }
        check("global", &global, Metric::WarmPools, rows.len() as u64, 1)?;
        if let Some(c) = b.document.policy.templates.get(&name) {
            let mut matching = 0;
            for record in rows {
                let r: CreateSandboxPool = decode(&record)?;
                if (r.template.profile, r.template.image)
                    == (spec.template.profile.clone(), spec.template.image.clone())
                {
                    matching += 1
                }
            }
            check("template", c, Metric::WarmPools, matching, 1)?;
        }
    }
    Ok(ceiling as i64)
}

pub(crate) async fn check_connection(tx: &mut MetadataTx<'_>, owner: Uuid) -> Result<(), ApiError> {
    let b = budget(tx).await?;
    b.require_fresh()?;
    let (count, mine): (i64, i64) =
        sqlx::query_as("SELECT COUNT(*),COUNT(*) FILTER (WHERE owner=$1) FROM sandbox_connections")
            .bind(owner.to_string())
            .fetch_one(&mut **tx)
            .await
            .map_err(db)?;
    check(
        "global",
        &b.effective(Uuid::nil(), ""),
        Metric::Connections,
        count as u64,
        1,
    )?;
    let mut personal = b
        .document
        .policy
        .users
        .get(&owner)
        .cloned()
        .unwrap_or_default();
    if b.observation.is_none() {
        personal.entry(Metric::Connections).or_insert(32);
    }
    check("user", &personal, Metric::Connections, mine as u64, 1)
}

pub(crate) async fn check_preset(
    tx: &mut MetadataTx<'_>,
    owner: Uuid,
    namespace: &str,
    preset: &SandboxPreset,
) -> Result<i64, ApiError> {
    let b = budget(tx).await?;
    let uid = if preset.team { Uuid::nil() } else { owner };
    let env = super::template_scope(
        &preset.definition.environment,
        preset.definition.persistence == SandboxPersistence::Memory,
    );
    let max = limit(&b.effective(uid, env), Metric::Versions, 10);
    if max == 0 {
        return Err(exceeded("effective", Metric::Versions, 0, 1, 0));
    }
    b.require_fresh()?;
    let (count,mine,similar,old):(i64,i64,i64,i64)=sqlx::query_as(
       "WITH templates AS (SELECT id,owner,CASE WHEN payload::jsonb->'definition'->>'persistence'='memory' AND payload::jsonb->'definition'->>'environment'='base' THEN 'desktop' ELSE payload::jsonb->'definition'->>'environment' END AS env FROM sandbox_presets)
        SELECT COUNT(*),COUNT(*) FILTER (WHERE owner=$1),COUNT(*) FILTER (WHERE env=$2),COUNT(*) FILTER (WHERE env=$2 AND id=$3) FROM templates")
        .bind(namespace).bind(env).bind(preset.id.to_string()).fetch_one(&mut **tx).await.map_err(db)?;
    if preset.version == 1 {
        check(
            "global",
            &b.effective(Uuid::nil(), ""),
            Metric::Presets,
            count as u64,
            1,
        )?;
        let mut personal = b
            .document
            .policy
            .users
            .get(&uid)
            .cloned()
            .unwrap_or_default();
        if b.observation.is_none() {
            personal.entry(Metric::Presets).or_insert(64);
        }
        check("user", &personal, Metric::Presets, mine as u64, 1)?;
    }
    if old == 0
        && let Some(c) = b.document.policy.templates.get(env)
    {
        check("template", c, Metric::Presets, similar as u64, 1)?;
    }
    Ok(max as i64)
}
