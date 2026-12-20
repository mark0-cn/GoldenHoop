//! The admission lock serializes quota changes with every reservation.
//! A missing policy is the original installation default. A corrupt one
//! must never silently expand the effective budget.
use super::*;

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Policy {
    pub(super) revision: u64,
    pub(super) limits: InstallationQuota,
}

impl Policy {
    fn valid(&self) -> bool {
        let q = self.limits;
        q.max_sandboxes > 0 && q.cpu_cores > 0 && q.memory_gib > 0 && q.max_pids > 0
    }

    fn report(self, installation_id: Uuid, used: QuotaResources) -> InstallationQuotaStatus {
        let limits = self.limits;
        InstallationQuotaStatus {
            installation_id,
            revision: self.revision,
            limits,
            used,
            available: QuotaResources {
                sandboxes: u64::from(limits.max_sandboxes).saturating_sub(used.sandboxes),
                cpu_millis: (u64::from(limits.cpu_cores) * 1000).saturating_sub(used.cpu_millis),
                memory_bytes: (u64::from(limits.memory_gib) << 30)
                    .saturating_sub(used.memory_bytes),
                pids: u64::from(limits.max_pids).saturating_sub(used.pids),
            },
        }
    }
}

pub(super) async fn policy(tx: &mut MetadataTx<'_>) -> Result<Policy, ApiError> {
    let raw: Option<String> =
        sqlx::query_scalar("SELECT value FROM meta WHERE key='installation_quota_v1'")
            .fetch_optional(&mut **tx)
            .await
            .map_err(db)?;
    decode_policy(raw.as_deref())
}

fn decode_policy(raw: Option<&str>) -> Result<Policy, ApiError> {
    let config: Policy = raw.map(decode).transpose()?.unwrap_or_default();
    if !config.valid() {
        return Err(internal());
    }
    Ok(config)
}

pub(super) async fn usage(tx: &mut MetadataTx<'_>) -> Result<QuotaResources, ApiError> {
    let used = sqlx::query_as(
        "SELECT COUNT(*),CAST(COALESCE(SUM(cpu_millis),0) AS BIGINT),
         CAST(COALESCE(SUM(memory_bytes),0) AS BIGINT),CAST(COALESCE(SUM(pids),0) AS BIGINT)
         FROM sandboxes WHERE cleanup<>'complete'",
    )
    .fetch_one(&mut **tx)
    .await
    .map_err(db)?;
    charges(used)
}

/// Additional speculative allocations that fit while leaving ten percent
/// (at least one template) for foreground work. A negative result asks an
/// adaptive pool to release excess idle slots. Admission still checks the
/// hard limits under the same transaction, including unfinished cleanup.
pub(super) async fn warm_headroom(
    tx: &mut MetadataTx<'_>,
    resources: &ResourceLimits,
) -> Result<i64, ApiError> {
    let limits = policy(tx).await?.limits;
    let used = usage(tx).await?;
    let dimensions = [
        (u64::from(limits.max_sandboxes), used.sandboxes, 1),
        (
            u64::from(limits.cpu_cores) * 1000,
            used.cpu_millis,
            u64::from(resources.cpu_millis),
        ),
        (
            u64::from(limits.memory_gib) << 30,
            used.memory_bytes,
            resources.memory_bytes,
        ),
        (
            u64::from(limits.max_pids),
            used.pids,
            u64::from(resources.pids),
        ),
    ];
    let mut spare = i64::MAX;
    for (limit, used, unit) in dimensions {
        if unit == 0 {
            return Err(internal());
        }
        let reserve = limit.div_ceil(10).max(unit);
        let remaining = i128::from(limit) - i128::from(used) - i128::from(reserve);
        let slots = remaining.div_euclid(i128::from(unit));
        spare = spare.min(i64::try_from(slots).map_err(|_| internal())?);
    }
    Ok(spare)
}

fn charges((live, cpu, memory, pids): (i64, i64, i64, i64)) -> Result<QuotaResources, ApiError> {
    Ok(QuotaResources {
        sandboxes: live.try_into().map_err(|_| internal())?,
        cpu_millis: cpu.try_into().map_err(|_| internal())?,
        memory_bytes: memory.try_into().map_err(|_| internal())?,
        pids: pids.try_into().map_err(|_| internal())?,
    })
}

pub(super) async fn admit(
    tx: &mut MetadataTx<'_>,
    extra: &ResourceLimits,
    replicas: u32,
) -> Result<(), ApiError> {
    if !(1..=MAX_WORKBENCH_BATCH).contains(&replicas) {
        return Err(internal());
    }
    let config = policy(tx).await?;
    let used = usage(tx).await?;
    enforce(config.limits, used, extra, replicas)
}

#[cfg(feature = "postgres")]
pub(super) fn admit_postgres(
    raw: Option<&str>,
    used: (i64, i64, i64, i64),
    extra: &ResourceLimits,
) -> Result<(), ApiError> {
    enforce(decode_policy(raw)?.limits, charges(used)?, extra, 1)
}

fn enforce(
    limits: InstallationQuota,
    used: QuotaResources,
    extra: &ResourceLimits,
    replicas: u32,
) -> Result<(), ApiError> {
    let charges = [
        (
            "sandboxes",
            used.sandboxes,
            1,
            u64::from(limits.max_sandboxes),
        ),
        (
            "cpu_millis",
            used.cpu_millis,
            u64::from(extra.cpu_millis),
            u64::from(limits.cpu_cores) * 1000,
        ),
        (
            "memory_bytes",
            used.memory_bytes,
            extra.memory_bytes,
            u64::from(limits.memory_gib) << 30,
        ),
        (
            "pids",
            used.pids,
            u64::from(extra.pids),
            u64::from(limits.max_pids),
        ),
    ];
    for (dimension, current, unit, limit) in charges {
        let wanted = unit
            .checked_mul(u64::from(replicas))
            .and_then(|cost| current.checked_add(cost));
        if wanted.is_none_or(|total| total > limit) {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                format!(
                    "installation quota exceeded for {dimension} (reserved {current}, limit {limit})"
                ),
            ));
        }
    }
    Ok(())
}

impl Store {
    /// The public v1 projection has integral cores and GiB fields. Keep its
    /// original envelope but never report rounded-up or administratively
    /// disabled capacity in the exact available counters.
    async fn project_quota(
        &self,
        tx: &mut MetadataTx<'_>,
        mut status: InstallationQuotaStatus,
    ) -> Result<InstallationQuotaStatus, ApiError> {
        use goldenhoop_protocol::capacity::{MIB, Metric};
        let b = crate::capacity::budget(tx).await?;
        let c = b.effective(Uuid::nil(), "");
        for (k, used, left, unit) in [
            (
                Metric::CpuMillis,
                status.used.cpu_millis,
                &mut status.available.cpu_millis,
                1,
            ),
            (
                Metric::MemoryMib,
                status.used.memory_bytes,
                &mut status.available.memory_bytes,
                MIB,
            ),
            (
                Metric::Pids,
                status.used.pids,
                &mut status.available.pids,
                1,
            ),
            (
                Metric::Sandboxes,
                status.used.sandboxes,
                &mut status.available.sandboxes,
                1,
            ),
        ] {
            if let Some(&total) = c.get(&k) {
                *left = (*left).min(total.saturating_mul(unit).saturating_sub(used));
            }
        }
        Ok(status)
    }
    /// Read the effective limits and charges from one database snapshot.
    pub async fn installation_quota(&self) -> Result<InstallationQuotaStatus, ApiError> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let status = policy(&mut tx)
            .await?
            .report(self.installation_id, usage(&mut tx).await?);
        let status = self.project_quota(&mut tx, status).await?;
        tx.commit().await.map_err(db)?;
        Ok(status)
    }

    /// Native VM reservations in the shared installation. Include idle warm
    /// slots and pending cleanup, but never count graphical gVisor sessions.
    pub async fn firecracker_reservations(&self) -> Result<QuotaResources, ApiError> {
        let used = sqlx::query_as(
            "SELECT COUNT(*),CAST(COALESCE(SUM(cpu_millis),0) AS BIGINT),
             CAST(COALESCE(SUM(memory_bytes),0) AS BIGINT),CAST(COALESCE(SUM(pids),0) AS BIGINT)
             FROM sandboxes WHERE cleanup<>'complete' AND json_extract(payload,'$.profile')='local-firecracker'",
        )
        .fetch_one(&self.pool)
        .await
        .map_err(db)?;
        charges(used)
    }

    /// Commit all dimensions atomically. Operators can lower a ceiling to the
    /// current reservation but cannot evict existing sandboxes through this API.
    pub async fn update_installation_quota(
        &self,
        request: &UpdateInstallationQuota,
    ) -> Result<InstallationQuotaStatus, ApiError> {
        if request.installation_id != self.installation_id {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "quota belongs to another installation",
            ));
        }
        let mut tx = self.begin_write().await?;
        let mut current = policy(&mut tx).await?;
        let used = usage(&mut tx).await?;
        let retry = current.limits == request.limits
            && request.expected_revision.checked_add(1) == Some(current.revision);
        if request.expected_revision != current.revision && !retry {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "quota revision changed; read the current limits again",
            ));
        }
        if current.limits != request.limits {
            crate::capacity::existing_api_limits(&mut tx, request.limits).await?;
            current.limits = request.limits;
            if !current.valid() {
                return Err(ApiError::new(
                    ErrorCode::InvalidRequest,
                    "all quota dimensions must be positive",
                ));
            }
            enforce(current.limits, used, &ResourceLimits::default(), 0)?;
            current.revision = current.revision.checked_add(1).ok_or_else(internal)?;
            sqlx::query("INSERT INTO meta(key,value) VALUES('installation_quota_v1',$1) ON CONFLICT(key) DO UPDATE SET value=excluded.value")
                .bind(encode(&current)?).execute(&mut *tx).await.map_err(db)?;
        }
        let result = self
            .project_quota(&mut tx, current.report(self.installation_id, used))
            .await?;
        tx.commit().await.map_err(db)?;
        Ok(result)
    }
}
