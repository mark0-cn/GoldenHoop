//! Idle sandboxes have their original lifecycle and key, but are private
//! until a single transaction assigns them to a public claim.
use goldenhoop_core::{require_capability, validate_create};

use super::*;
use lifecycle::{check_quota, insert_sandbox};

pub const POOL_CREATE_SCOPE: &str = "sandbox-pools:create";
const READY_WINDOW_MS: i64 = 5_000;
const REFILL_INTERVAL_MS: i64 = 3_000;
const MAX_PAGE: u32 = 50;
type Tx<'a> = crate::MetadataTx<'a>;

#[cfg(test)]
mod tests;

struct PoolRecord {
    spec: CreateSandboxPool,
    created_at: DateTime<Utc>,
    retired_at: Option<DateTime<Utc>>,
    next_refill_ms: i64,
    refill_error: Option<ApiError>,
}

impl Store {
    pub async fn create_sandbox_pool(
        &self,
        profile: &RuntimeProfile,
        spec: &CreateSandboxPool,
        key: &str,
    ) -> Result<SandboxPool, ApiError> {
        let id = Uuid::new_v4();
        let mut tx = self.begin_write().await?;
        let now = Utc::now();
        if let Some(original) =
            reserve(&mut tx, POOL_CREATE_SCOPE, key, &fingerprint(spec)?, id).await?
        {
            let result = pool_status(&mut tx, original, now).await?;
            tx.commit().await.map_err(db)?;
            return Ok(result);
        }
        validate_pool(profile, spec)?;
        crate::capacity::pool_ceiling(&mut tx, spec, true).await?;
        sqlx::query("INSERT INTO sandbox_pools(id,profile,spec,created_at) VALUES($1,$2,$3,$4)")
            .bind(id.to_string())
            .bind(&spec.template.profile)
            .bind(encode(spec)?)
            .bind(encode(&now)?)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        let result = pool_status(&mut tx, id, now).await?;
        tx.commit().await.map_err(db)?;
        Ok(result)
    }

    pub async fn sandbox_pool(&self, id: Uuid) -> Result<SandboxPool, ApiError> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let pool = pool_status(&mut tx, id, Utc::now()).await?;
        tx.commit().await.map_err(db)?;
        Ok(pool)
    }

    pub async fn sandbox_pools(
        &self,
        after: Option<Uuid>,
        limit: u32,
    ) -> Result<SandboxPoolPage, ApiError> {
        if !(1..=MAX_PAGE).contains(&limit) {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                format!("pool page limit must be 1..={MAX_PAGE}"),
            ));
        }
        let mut tx = self.pool.begin().await.map_err(db)?;
        let rows=sqlx::query("SELECT id,spec,created_at,retired_at,next_refill_ms,refill_error FROM sandbox_pools WHERE id>$1 ORDER BY id LIMIT $2")
            .bind(after.map(|id| id.to_string()).unwrap_or_default())
            .bind(i64::from(limit) + 1)
            .fetch_all(&mut *tx).await.map_err(db)?;
        let records = rows
            .iter()
            .take(limit as usize)
            .map(|row| Ok((uuid(row.try_get("id").map_err(db)?)?, pool_record(row)?)))
            .collect::<Result<Vec<_>, ApiError>>()?;
        let items = pool_statuses(&mut tx, records, Utc::now()).await?;
        let next_cursor = if rows.len() > limit as usize {
            items.last().map(|pool| pool.id)
        } else {
            None
        };
        tx.commit().await.map_err(db)?;
        Ok(SandboxPoolPage { items, next_cursor })
    }

    pub async fn claim_sandbox_pool(
        &self,
        id: Uuid,
        key: &str,
    ) -> Result<SandboxPoolClaim, ApiError> {
        self.claim_scoped_pool(id, key, None).await
    }
    /// Transfer a prewarmed allocation without charging the installation twice.
    pub async fn claim_scoped_pool(
        &self,
        id: Uuid,
        key: &str,
        account: Option<&crate::capacity::Scope>,
    ) -> Result<SandboxPoolClaim, ApiError> {
        let mut tx = self.begin_write().await?;
        let pool = read(&mut tx, id).await?;
        let scope = format!("sandbox-pools:{id}:claim");
        if let Some(original) =
            reserve(&mut tx, &scope, key, &fingerprint(&id)?, Uuid::nil()).await?
        {
            let result = claim_record(&mut tx, id, original).await?;
            tx.commit().await.map_err(db)?;
            return Ok(result);
        }
        if pool.retired_at.is_some() {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "sandbox pool is retired",
            ));
        }
        let now = Utc::now();
        let worker = worker(&mut tx, now, &pool.spec.template.profile).await?;
        let profile = worker
            .profiles
            .iter()
            .find(|profile| profile.id == pool.spec.template.profile)
            .ok_or_else(|| {
                ApiError::new(ErrorCode::BackendUnavailable, "pool profile is absent")
            })?;
        validate_pool(profile, &pool.spec)?;
        let slot: String = sqlx::query_scalar(
            "SELECT p.sandbox_id FROM sandbox_pool_slots p
             JOIN sandboxes s ON s.id=p.sandbox_id
             JOIN operations o ON o.id=s.create_operation
             WHERE p.pool_id=$1 AND p.claimed_at IS NULL AND p.worker_id=$2 AND p.ready_at_ms BETWEEN $3 AND $5
               AND p.expires_at_ms>=$4 AND s.state='running' AND s.desired='running'
               AND s.handle IS NOT NULL AND s.cleanup='pending' AND o.state='succeeded'
             ORDER BY p.expires_at_ms,p.sandbox_id LIMIT 1",
        )
        .bind(id.to_string())
        .bind(worker.id.to_string())
        .bind(now.timestamp_millis() - READY_WINDOW_MS)
        .bind(claim_deadline(now, &pool.spec))
        .bind(now.timestamp_millis())
        .fetch_optional(&mut *tx)
        .await
        .map_err(db)?
        .ok_or_else(|| {
            ApiError::new(
                ErrorCode::QuotaExceeded,
                "sandbox pool has no ready capacity",
            )
        })?;
        if let Some(account) = account {
            let sid = slot.parse().map_err(|_| internal())?;
            crate::capacity::charge(
                &mut tx,
                sid,
                Some(account),
                &pool.spec.template,
                &pool.spec.template.resources,
                true,
            )
            .await?;
        }
        let updated = sqlx::query(
            "UPDATE sandbox_pool_slots SET claimed_at=$1 WHERE sandbox_id=$2 AND claimed_at IS NULL",
        )
        .bind(encode(&now)?)
        .bind(&slot)
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        if updated.rows_affected() != 1 {
            return Err(internal());
        }
        let updated =
            sqlx::query("UPDATE idempotency SET resource_id=$1 WHERE scope=$2 AND client_key=$3")
                .bind(&slot)
                .bind(scope)
                .bind(key)
                .execute(&mut *tx)
                .await
                .map_err(db)?;
        if updated.rows_affected() != 1 {
            return Err(internal());
        }
        let result = claim_record(&mut tx, id, uuid(&slot)?).await?;
        tx.commit().await.map_err(db)?;
        Ok(result)
    }

    pub async fn retire_sandbox_pool(&self, id: Uuid) -> Result<SandboxPool, ApiError> {
        let mut tx = self.begin_write().await?;
        let record = read(&mut tx, id).await?;
        let now = Utc::now();
        if record.retired_at.is_none() {
            sqlx::query("UPDATE sandbox_pools SET retired_at=$1,refill_error=NULL WHERE id=$2")
                .bind(encode(&now)?)
                .bind(id.to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            stop_idle(&mut tx, id, None).await?;
        }
        let result = pool_status(&mut tx, id, now).await?;
        tx.commit().await.map_err(db)?;
        Ok(result)
    }

    pub async fn sandbox_pool_work(&self) -> Result<Vec<(Uuid, CreateSandbox)>, ApiError> {
        let rows =
            sqlx::query("SELECT id,spec FROM sandbox_pools WHERE retired_at IS NULL AND next_refill_ms<=$1 ORDER BY next_refill_ms,id")
                .bind(Utc::now().timestamp_millis())
                .fetch_all(&self.pool)
                .await
                .map_err(db)?;
        rows.iter()
            .map(|row| {
                let spec: CreateSandboxPool = decode(row.try_get("spec").map_err(db)?)?;
                Ok((uuid(row.try_get("id").map_err(db)?)?, spec.template))
            }).filter(|entry: &Result<(Uuid,CreateSandbox),ApiError>|!matches!(entry,Ok((_,s)) if !self.worker_role().accepts(&s.profile)))
            .collect()
    }

    /// A scan may authorize one standby, always subject to the same
    /// installation quota and original lifecycle as a public sandbox.
    /// Unconfirmed collection continues to occupy inventory and quota.
    pub async fn refill_sandbox_pool(
        &self,
        id: Uuid,
        worker_id: Uuid,
        native_validation: Result<(), ApiError>,
    ) -> Result<(), ApiError> {
        self.refill_sandbox_pool_with_capacity(id, worker_id, native_validation, None)
            .await
    }

    /// Cap demand-based burst inventory at the worker's most recent
    /// schedulable-node estimate. Fixed pools retain their original target.
    pub async fn refill_sandbox_pool_with_capacity(
        &self,
        id: Uuid,
        worker_id: Uuid,
        native_validation: Result<(), ApiError>,
        burst_slots: Option<u32>,
    ) -> Result<(), ApiError> {
        let mut tx = self.begin_write().await?;
        let pool = read(&mut tx, id).await?;
        let now = Utc::now();
        if pool.retired_at.is_some() || pool.next_refill_ms > now.timestamp_millis() {
            tx.commit().await.map_err(db)?;
            return Ok(());
        }
        let registered = worker(&mut tx, now, &pool.spec.template.profile).await?;
        if registered.id != worker_id {
            tx.commit().await.map_err(db)?;
            return Ok(());
        }
        stop_idle(&mut tx, id, Some(claim_deadline(now, &pool.spec))).await?;
        let live: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sandbox_pool_slots p JOIN sandboxes s ON s.id=p.sandbox_id
             WHERE p.pool_id=$1 AND p.claimed_at IS NULL AND s.cleanup<>'complete'",
        )
        .bind(id.to_string())
        .fetch_one(&mut *tx)
        .await
        .map_err(db)?;
        let target = target_inventory(&mut tx, id, &pool.spec, now, live, burst_slots)
            .await?
            .min(crate::capacity::pool_ceiling(&mut tx, &pool.spec, false).await?);
        let mut error = native_validation
            .and_then(|()| {
                let profile = registered
                    .profiles
                    .iter()
                    .find(|profile| profile.id == pool.spec.template.profile)
                    .ok_or_else(|| {
                        ApiError::new(ErrorCode::BackendUnavailable, "pool profile is absent")
                    })?;
                validate_pool(profile, &pool.spec)
            })
            .err();
        if error.is_none() && live < target {
            let request = &pool.spec.template;
            match check_quota(&mut tx, &request.resources).await {
                Ok(()) => {
                    let sandbox = Uuid::new_v4();
                    let deadline = now + chrono::Duration::seconds(request.ttl_seconds as i64);
                    insert_sandbox(&mut tx, sandbox, request, now, deadline, &request.resources)
                        .await?;
                    isolated::insert_scope(&mut tx, sandbox, None, request).await?;
                    sqlx::query(
                        "INSERT INTO sandbox_pool_slots(sandbox_id,pool_id,expires_at_ms)
                         VALUES($1,$2,$3)",
                    )
                    .bind(sandbox.to_string())
                    .bind(id.to_string())
                    .bind(deadline.timestamp_millis())
                    .execute(&mut *tx)
                    .await
                    .map_err(db)?;
                }
                Err(reason) if reason.code == ErrorCode::QuotaExceeded => error = Some(reason),
                Err(reason) => return Err(reason),
            }
        }
        sqlx::query("UPDATE sandbox_pools SET next_refill_ms=$1,refill_error=$2 WHERE id=$3")
            .bind(now.timestamp_millis() + REFILL_INTERVAL_MS)
            .bind(error.as_ref().map(encode).transpose()?)
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        tx.commit().await.map_err(db)?;
        Ok(())
    }

    /// Only call this after the registered worker observed the original
    /// native workload Running. Re-registration fences earlier observations.
    pub async fn mark_warm_sandbox_ready(
        &self,
        id: Uuid,
        worker_id: Uuid,
        observed_at: DateTime<Utc>,
    ) -> Result<(), ApiError> {
        let mut tx = self.begin_resource_write(id).await?;
        let now = Utc::now();
        let age = now.timestamp_millis() - observed_at.timestamp_millis();
        let profile: Option<String> = sqlx::query_scalar(
            "SELECT json_extract(payload,'$.profile') FROM sandboxes WHERE id=$1",
        )
        .bind(id.to_string())
        .fetch_optional(&mut *tx)
        .await
        .map_err(db)?;
        if !(-READY_WINDOW_MS..=READY_WINDOW_MS).contains(&age)
            || !workers(&mut tx, now).await?.iter().any(|w| {
                w.id == worker_id
                    && w.profiles.iter().any(|p| {
                        Some(&p.id) == profile.as_ref() && self.worker_role().accepts(&p.id)
                    })
            })
        {
            tx.commit().await.map_err(db)?;
            return Ok(());
        }
        sqlx::query(
            "UPDATE sandbox_pool_slots SET worker_id=$1,ready_at_ms=$2
             WHERE sandbox_id=$3 AND claimed_at IS NULL
               AND (worker_id IS NULL OR worker_id<>$1 OR ready_at_ms<=$4 OR ready_at_ms>$5)
               AND EXISTS (SELECT 1 FROM sandboxes WHERE id=$3 AND state='running'
                           AND desired='running' AND cleanup='pending' AND handle IS NOT NULL)",
        )
        .bind(worker_id.to_string())
        .bind(observed_at.min(now).timestamp_millis())
        .bind(id.to_string())
        .bind(observed_at.min(now).timestamp_millis() - 1000)
        .bind(now.timestamp_millis())
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        tx.commit().await.map_err(db)?;
        Ok(())
    }

    pub async fn require_public_sandbox(&self, id: Uuid) -> Result<(), ApiError> {
        let crate::DbFlag(hidden) = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM sandbox_pool_slots WHERE sandbox_id=$1 AND claimed_at IS NULL)",
        )
        .bind(id.to_string())
        .fetch_one(&self.pool)
        .await
        .map_err(db)?;
        if hidden {
            return Err(not_found("sandbox"));
        }
        Ok(())
    }

    pub async fn require_public_pool_operation(&self, id: Uuid) -> Result<(), ApiError> {
        let crate::DbFlag(hidden) = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM operations o JOIN sandbox_pool_slots p
             ON p.sandbox_id=o.resource_id WHERE o.id=$1 AND p.claimed_at IS NULL)",
        )
        .bind(id.to_string())
        .fetch_one(&self.pool)
        .await
        .map_err(db)?;
        if hidden {
            return Err(not_found("operation"));
        }
        Ok(())
    }
}

fn minimum_idle(spec: &CreateSandboxPool) -> Result<u32, ApiError> {
    match spec.template.metadata.get("goldenhoop.pool.min_idle") {
        None => Ok(spec.idle_replicas),
        Some(value) => value
            .parse::<u32>()
            .ok()
            .filter(|v| (1..=spec.idle_replicas).contains(v))
            .ok_or_else(|| {
                ApiError::new(
                    ErrorCode::InvalidRequest,
                    "min_idle must be between 1 and idle_replicas",
                )
            }),
    }
}

/// Use the larger of the last minute and the optional five-minute average.
/// Scale down only unclaimed slots. Pending cleanup continues to occupy quota.
async fn target_inventory(
    tx: &mut Tx<'_>,
    id: Uuid,
    spec: &CreateSandboxPool,
    now: DateTime<Utc>,
    live_count: i64,
    burst_slots: Option<u32>,
) -> Result<i64, ApiError> {
    let ceiling = i64::from(spec.idle_replicas);
    let minimum = i64::from(minimum_idle(spec)?);
    if minimum == ceiling {
        return Ok(ceiling);
    }
    let claims: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sandbox_pool_slots WHERE pool_id=$1 AND claimed_at >= $2",
    )
    .bind(id.to_string())
    .bind(encode(&(now - chrono::Duration::seconds(60)))?)
    .fetch_one(&mut **tx)
    .await
    .map_err(db)?;
    let recent = if spec
        .template
        .metadata
        .get("goldenhoop.pool.forecast")
        .is_some_and(|s| s == "5m")
    {
        let history: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sandbox_pool_slots WHERE pool_id=$1 AND claimed_at >= $2",
        )
        .bind(id.to_string())
        .bind(encode(&(now - chrono::Duration::minutes(5)))?)
        .fetch_one(&mut **tx)
        .await
        .map_err(db)?;
        claims.max((history + 4) / 5)
    } else {
        claims
    };
    let headroom = quota::warm_headroom(tx, &spec.template.resources).await?;
    let target = (minimum + recent)
        .min(ceiling)
        .min(live_count.saturating_add(headroom))
        .min(minimum + i64::from(burst_slots.unwrap_or(spec.idle_replicas)))
        .max(minimum);
    if live_count <= target {
        return Ok(target);
    }
    let live: Vec<String> = sqlx::query_scalar(
        "SELECT p.sandbox_id FROM sandbox_pool_slots p JOIN sandboxes s ON s.id=p.sandbox_id
         WHERE p.pool_id=$1 AND p.claimed_at IS NULL AND s.desired='running'
           AND s.cleanup='pending' ORDER BY p.expires_at_ms DESC, p.sandbox_id",
    )
    .bind(id.to_string())
    .fetch_all(&mut **tx)
    .await
    .map_err(db)?;
    for sandbox in live.into_iter().skip(target as usize) {
        Store::set_desired_tx(
            tx,
            uuid(&sandbox)?,
            DesiredState::Terminated,
            "warm-slot-retirement",
            None,
        )
        .await?;
    }
    Ok(target)
}

fn validate_pool(profile: &RuntimeProfile, spec: &CreateSandboxPool) -> Result<(), ApiError> {
    if profile.placement == Placement::Local {
        let digest = spec.template.image.strip_prefix("sha256:");
        if !digest.is_some_and(|hex| {
            hex.len() == 64
                && hex
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        }) {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "a local warm pool requires a pinned sha256 image ID",
            ));
        }
        validate_desktop_policy(&spec.template)?;
        if profile.isolation == Isolation::Firecracker {
            let base = &spec.template;
            let display = ResourceLimits {
                cpu_millis: 1000,
                memory_bytes: 512 * 1024 * 1024,
                pids: 256,
            };
            if base.resources != display
                || base.ttl_seconds != DESKTOP_TTL_SECONDS
                || spec.min_remaining_seconds < 2 * DESKTOP_SNAPSHOT_RESERVE_SECONDS as u32
                || !base
                    .required_capabilities
                    .contains(&Capability::MemorySnapshot)
                || base
                    .metadata
                    .keys()
                    .any(|key| !key.starts_with("goldenhoop.pool."))
            {
                return Err(ApiError::new(
                    ErrorCode::InvalidRequest,
                    "desktop standby needs default resources, 1200s TTL, memory snapshots, at least 120s remaining, and no workspace metadata",
                ));
            }
        }
    }
    if spec
        .template
        .metadata
        .get("goldenhoop.pool.forecast")
        .is_some_and(|v| v != "5m")
    {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "unsupported pool forecast window",
        ));
    }
    minimum_idle(spec)?;
    require_capability(profile, Capability::WarmPool)?;
    if spec.template.gpu_count.is_some() {
        return Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "prewarmed reservations do not hold GPU devices",
        ));
    }
    validate_create(profile, &spec.template)?;
    if !(1..=MAX_WORKBENCH_IDLE).contains(&spec.idle_replicas)
        || spec.min_remaining_seconds < 15
        || spec.template.ttl_seconds < u64::from(spec.min_remaining_seconds) + 15
        || spec.template.ttl_seconds > 86_400
        || spec.template.child_budget.is_some()
        || spec.template.feature_limit.is_some()
        || !spec.template.volumes.is_empty()
        || spec.template.network != NetworkPolicy::default()
    {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "pool needs a supported idle target, sufficient remaining TTL, and a plain default-network template",
        ));
    }
    Ok(())
}

fn claim_deadline(now: DateTime<Utc>, spec: &CreateSandboxPool) -> i64 {
    now.timestamp_millis() + i64::from(spec.min_remaining_seconds) * 1_000
}

fn uuid(value: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(value).map_err(|_| internal())
}

async fn workers(tx: &mut Tx<'_>, now: DateTime<Utc>) -> Result<Vec<WorkerRegistration>, ApiError> {
    let values: Vec<String> =
        sqlx::query_scalar("SELECT value FROM meta WHERE key IN ('worker','worker.desktop')")
            .fetch_all(&mut **tx)
            .await
            .map_err(db)?;
    let mut workers = Vec::new();
    for value in values {
        let w: WorkerRegistration = decode(&value)?;
        if Store::is_worker_heartbeat_current(w.heartbeat, now) {
            workers.push(w);
        }
    }
    Ok(workers)
}

async fn worker(
    tx: &mut Tx<'_>,
    now: DateTime<Utc>,
    profile: &str,
) -> Result<WorkerRegistration, ApiError> {
    workers(tx, now)
        .await?
        .into_iter()
        .find(|w| w.profiles.iter().any(|p| p.id == profile))
        .ok_or_else(|| ApiError::new(ErrorCode::BackendUnavailable, "pool worker is unavailable"))
}

async fn read(tx: &mut Tx<'_>, id: Uuid) -> Result<PoolRecord, ApiError> {
    let row = sqlx::query(
        "SELECT spec,created_at,retired_at,next_refill_ms,refill_error FROM sandbox_pools WHERE id=$1",
    )
    .bind(id.to_string())
    .fetch_optional(&mut **tx)
    .await
    .map_err(db)?
    .ok_or_else(|| not_found("sandbox pool"))?;
    pool_record(&row)
}

fn pool_record(row: &crate::MetadataRow) -> Result<PoolRecord, ApiError> {
    Ok(PoolRecord {
        spec: decode(row.try_get("spec").map_err(db)?)?,
        created_at: decode(row.try_get("created_at").map_err(db)?)?,
        retired_at: row
            .try_get::<Option<&str>, _>("retired_at")
            .map_err(db)?
            .map(decode)
            .transpose()?,
        next_refill_ms: row.try_get("next_refill_ms").map_err(db)?,
        refill_error: row
            .try_get::<Option<&str>, _>("refill_error")
            .map_err(db)?
            .map(decode)
            .transpose()?,
    })
}

async fn stop_idle(tx: &mut Tx<'_>, pool: Uuid, before: Option<i64>) -> Result<(), ApiError> {
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT p.sandbox_id FROM sandbox_pool_slots p JOIN sandboxes s ON s.id=p.sandbox_id
         WHERE p.pool_id=$1 AND p.claimed_at IS NULL AND s.desired!='terminated'
           AND s.cleanup!='complete' AND (CAST($2 AS BIGINT) IS NULL OR p.expires_at_ms<$3)",
    )
    .bind(pool.to_string())
    .bind(before)
    .bind(before)
    .fetch_all(&mut **tx)
    .await
    .map_err(db)?;
    for row in rows {
        Store::set_desired_tx(
            tx,
            uuid(&row)?,
            DesiredState::Terminated,
            "warm-slot-retirement",
            None,
        )
        .await?;
    }
    Ok(())
}

async fn pool_status(
    tx: &mut Tx<'_>,
    id: Uuid,
    now: DateTime<Utc>,
) -> Result<SandboxPool, ApiError> {
    let record = read(tx, id).await?;
    pool_statuses(tx, vec![(id, record)], now)
        .await?
        .pop()
        .ok_or_else(internal)
}

// Fetch the worker registration once, then aggregate every pool in the page together.
// All SQL placeholders are generated locally. Each pool retains its own expiry threshold.
async fn pool_statuses(
    tx: &mut Tx<'_>,
    records: Vec<(Uuid, PoolRecord)>,
    now: DateTime<Utc>,
) -> Result<Vec<SandboxPool>, ApiError> {
    if records.is_empty() {
        return Ok(Vec::new());
    }
    let registrations = workers(tx, now).await?;
    let tuples = (0..records.len())
        .map(|i| {
            let k = 3 + i * 3;
            format!(
                "(CAST(${k} AS TEXT),CAST(${} AS BIGINT),CAST(${} AS TEXT))",
                k + 1,
                k + 2
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let statement=format!("WITH batch(id,deadline,owner) AS (VALUES {tuples})
        SELECT b.id,
          COUNT(*) FILTER (WHERE p.claimed_at IS NOT NULL) AS claimed,
          COUNT(*) FILTER (WHERE p.claimed_at IS NULL AND s.cleanup!='complete') AS idle,
          COUNT(*) FILTER (WHERE p.claimed_at IS NULL AND s.cleanup!='complete'
             AND (s.desired='terminated' OR s.state IN ('failed','stopping','terminated')
                  OR p.expires_at_ms<b.deadline)) AS collecting,
          COUNT(*) FILTER (WHERE p.claimed_at IS NULL AND p.worker_id=b.owner AND p.ready_at_ms BETWEEN $1 AND $2
             AND p.expires_at_ms>=b.deadline AND s.state='running' AND s.desired='running'
             AND s.handle IS NOT NULL AND s.cleanup='pending' AND o.state='succeeded') AS ready
        FROM batch b LEFT JOIN sandbox_pool_slots p ON p.pool_id=b.id
          LEFT JOIN sandboxes s ON s.id=p.sandbox_id LEFT JOIN operations o ON o.id=s.create_operation
        GROUP BY b.id ORDER BY b.id");
    let mut query = sqlx::query(sqlx::AssertSqlSafe(statement))
        .bind(now.timestamp_millis() - READY_WINDOW_MS)
        .bind(now.timestamp_millis());
    for (id, record) in &records {
        let owner = registrations
            .iter()
            .find(|w| {
                record.retired_at.is_none()
                    && w.profiles.iter().any(|profile| {
                        profile.id == record.spec.template.profile
                            && profile.availability == Availability::Available
                            && require_capability(profile, Capability::WarmPool).is_ok()
                    })
            })
            .map(|w| w.id.to_string());
        query = query
            .bind(id.to_string())
            .bind(claim_deadline(now, &record.spec))
            .bind(owner);
    }
    let rows = query.fetch_all(&mut **tx).await.map_err(db)?;
    if rows.len() != records.len() {
        return Err(internal());
    }
    rows.into_iter()
        .zip(records)
        .map(|(row, (id, record))| {
            if uuid(row.try_get("id").map_err(db)?)? != id {
                return Err(internal());
            }
            let count = |name| -> Result<u32, ApiError> {
                row.try_get::<i64, _>(name)
                    .map_err(db)?
                    .try_into()
                    .map_err(|_| internal())
            };
            let idle = count("idle")?;
            let ready = count("ready")?;
            let collecting = count("collecting")?;
            Ok(SandboxPool {
                id,
                spec: record.spec,
                created_at: record.created_at,
                retired_at: record.retired_at,
                ready,
                starting: idle.checked_sub(collecting + ready).ok_or_else(internal)?,
                collecting,
                claimed: row
                    .try_get::<i64, _>("claimed")
                    .map_err(db)?
                    .try_into()
                    .map_err(|_| internal())?,
                refill_error: record.refill_error,
            })
        })
        .collect()
}

async fn claim_record(
    tx: &mut Tx<'_>,
    pool_id: Uuid,
    sandbox: Uuid,
) -> Result<SandboxPoolClaim, ApiError> {
    let row = sqlx::query(
        "SELECT p.claimed_at,s.payload AS sandbox,o.payload AS operation
         FROM sandbox_pool_slots p JOIN sandboxes s ON s.id=p.sandbox_id
         JOIN operations o ON o.id=s.create_operation
         WHERE p.pool_id=$1 AND p.sandbox_id=$2 AND p.claimed_at IS NOT NULL",
    )
    .bind(pool_id.to_string())
    .bind(sandbox.to_string())
    .fetch_optional(&mut **tx)
    .await
    .map_err(db)?
    .ok_or_else(internal)?;
    Ok(SandboxPoolClaim {
        pool_id,
        claimed_at: decode(row.try_get("claimed_at").map_err(db)?)?,
        allocation: SandboxCreated {
            sandbox: decode(row.try_get("sandbox").map_err(db)?)?,
            operation: decode(row.try_get("operation").map_err(db)?)?,
        },
    })
}
