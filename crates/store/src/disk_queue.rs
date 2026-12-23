//! A small, durable dispatch index for offline system disks. PVC and Pod
//! receipts are verified by the provider before advancing any task. Public
//! clients never submit Kubernetes identities, mount paths or worker IDs.
use super::*;

const ACTIVE: &str = "disk-active.v1.";
const LAST: &str = "disk-task.v1.";
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
pub struct Dispatch {
    pub id: Uuid,
    pub intent: Uuid,
    pub actor: Uuid,
    pub project: Uuid,
    pub phase: String,
    pub updated: i64,
    pub worker: Option<Uuid>,
    pub observed: Option<i64>,
    pub due: i64,
}
impl Store {
    /// After verified cleanup, release only the unused placeholder reserved
    /// by this disk order. Preserve the idempotency key across deletion and
    /// allow replay after a crash between the SQL and provider commits.
    pub async fn release_cancelled_disk(
        &self,
        actor: Uuid,
        request: Uuid,
        project: Uuid,
        image: Uuid,
    ) -> Result<(), ApiError> {
        // This runs on the elected worker's writer transaction, not an API pool.
        let mut tx = self.begin_write().await?;
        let invalid = || {
            ApiError::new(
                ErrorCode::Conflict,
                "Cancelled disk workspace identity changed",
            )
        };
        let original: Option<String> = sqlx::query_scalar(
            "SELECT resource_id FROM idempotency WHERE scope=$1 AND client_key=$2",
        )
        .bind(format!("launch:{actor}"))
        .bind(format!("disk-{request}"))
        .fetch_optional(&mut *tx)
        .await
        .map_err(db)?;
        if original != Some(project.to_string()) {
            return Err(invalid());
        }
        let removed=sqlx::query(
            "DELETE FROM workspaces w WHERE w.id=$1 AND w.owner=$2 AND w.sandbox IS NULL
             AND w.record::jsonb->>'id'=$1 AND w.record::jsonb->>'owner'=$2
             AND w.record::jsonb->>'generation'='0' AND w.record::jsonb->>'version'='0'
             AND w.record::jsonb->>'sandbox' IS NULL AND w.record::jsonb->>'retiring' IS NULL
             AND w.record::jsonb#>>'{settings,machine}'='true'
             AND w.record::jsonb#>>'{settings,environment}'=$3
             AND (w.record::jsonb->>'pending_disk' IS NULL OR w.record::jsonb#>>'{pending_disk,request}'=$4)
             AND NOT EXISTS(SELECT 1 FROM revisions r WHERE r.id=w.id)")
            .bind(project.to_string()).bind(actor.to_string()).bind(goldenhoop_protocol::qemu::environment(image)).bind(request.to_string())
            .execute(&mut *tx).await.map_err(db)?;
        if removed.rows_affected() == 0
            && sqlx::query_scalar::<_, String>("SELECT id FROM workspaces WHERE id=$1")
                .bind(project.to_string())
                .fetch_optional(&mut *tx)
                .await
                .map_err(db)?
                .is_some()
        {
            return Err(invalid());
        }
        tx.commit().await.map_err(db)
    }

    /// Register or re-enqueue a provider receipt while holding its file lock.
    /// A stale worker cannot acknowledge a replacement command.
    pub async fn record_disk_task(&self, entry: &Dispatch, active: bool) -> Result<(), ApiError> {
        let mut tx = self.begin_write().await?;
        let key = format!("{LAST}{}", entry.id);
        let old = crate::capacity::read::<Dispatch>(&mut tx, &key).await?;
        if let Some(v) = &old
            && (v.project != entry.project
                || v.actor != entry.actor
                || (entry.worker.is_some() && v.intent != entry.intent))
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "Disk task ownership changed",
            ));
        }
        if old.as_ref().is_some_and(|v| {
            v.intent == entry.intent
                && v.phase == entry.phase
                && v.updated == entry.updated
                && entry.worker.is_none()
        }) {
            return Ok(());
        }
        let mut data = entry.clone();
        if data.worker.is_none()
            && let Some(v) = old.filter(|v| v.intent == entry.intent)
        {
            data.worker = v.worker;
            data.observed = v.observed;
        }
        let active_key = format!("{ACTIVE}{}", entry.id);
        if active {
            sqlx::query("INSERT INTO meta(key,value) VALUES($1,$2) ON CONFLICT(key) DO UPDATE SET value=excluded.value")
                .bind(&active_key).bind(entry.due.to_string()).execute(&mut *tx).await.map_err(db)?;
        } else {
            sqlx::query("DELETE FROM meta WHERE key=$1")
                .bind(&active_key)
                .execute(&mut *tx)
                .await
                .map_err(db)?;
        }
        sqlx::query("INSERT INTO meta(key,value) VALUES($1,$2) ON CONFLICT(key) DO UPDATE SET value=excluded.value")
            .bind(key).bind(encode(&data)?).execute(&mut *tx).await.map_err(db)?;
        tx.commit().await.map_err(db)
    }

    /// A due time is a fair queue cursor, not authorization to access a volume.
    pub async fn due_disks(&self, now: i64, per_pass: u32) -> Result<Vec<Dispatch>, ApiError> {
        let rows:Vec<String>=sqlx::query_scalar(
            "SELECT job.value FROM meta schedule JOIN meta job ON job.key=$1 || substr(schedule.key,$2)
             WHERE schedule.key LIKE 'disk-active.v1.%' AND CASE WHEN schedule.key LIKE 'disk-active.v1.%' THEN CAST(schedule.value AS BIGINT) END<=$3
             ORDER BY CAST(schedule.value AS BIGINT),schedule.key LIMIT $4")
            .bind(LAST).bind(i32::try_from(ACTIVE.len()+1).map_err(|_|internal())?).bind(now)
            .bind(i64::from(per_pass)).fetch_all(&self.pool).await.map_err(db)?;
        rows.into_iter().map(|s| decode(&s)).collect()
    }
    /// Used for displaying progress without exposing other account records.
    pub async fn disk_observations(
        &self,
        owner: Uuid,
        ids: &[Uuid],
    ) -> Result<Vec<Dispatch>, ApiError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let pool = self.development_catalog()?;
        let raw = serde_json::to_string(ids).map_err(|_| internal())?;
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT m.value FROM jsonb_array_elements_text($1::text::jsonb) x(id)
             JOIN meta m ON m.key='disk-task.v1.'||x.id",
        )
        .bind(raw)
        .fetch_all(&pool)
        .await
        .map_err(db)?;
        // meta also holds bare installation UUIDs. Do not rely on SQL
        // predicate order to parse JSON only after filtering the key.
        let mut seen = Vec::with_capacity(rows.len());
        let ids: std::collections::BTreeSet<Uuid> = ids.iter().copied().collect();
        for row in rows {
            let d: Dispatch = decode(&row)?;
            if !ids.contains(&d.id) {
                return Err(internal());
            }
            if d.actor == owner {
                seen.push(d)
            }
        }
        Ok(seen)
    }
}
