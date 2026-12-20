use super::*;

/// Execution ownership inside one installation. Exclusive is the original
/// single-writer deployment. Split roles may coexist, but never overlap.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WorkerRole {
    #[default]
    Exclusive,
    Kubernetes,
    DesktopNode,
}

impl WorkerRole {
    #[cfg(feature = "postgres")]
    pub(crate) fn lock_id(self) -> i32 {
        match self {
            Self::Exclusive => 1,
            Self::Kubernetes => 2,
            Self::DesktopNode => 3,
        }
    }
    pub(super) fn key(self) -> &'static str {
        if self == Self::DesktopNode {
            "worker.desktop"
        } else {
            "worker"
        }
    }
    pub fn accepts(self, profile: &str) -> bool {
        match self {
            Self::Exclusive => true,
            Self::Kubernetes => profile.starts_with("kubernetes-"),
            Self::DesktopNode => profile == "local-firecracker",
        }
    }
}

impl Store {
    pub fn worker_role(&self) -> WorkerRole {
        match &self.backend {
            #[cfg(feature = "postgres")]
            MetadataBackend::PostgresWorker(owner) => owner.role,
            _ => WorkerRole::Exclusive,
        }
    }

    /// Return a typed target only after its original heartbeat and profile
    /// have been verified. Never redirect a desktop call to a command worker.
    pub async fn worker_for_profile(&self, profile: &str) -> Result<WorkerRegistration, ApiError> {
        let entries = self.registered_workers().await?;
        entries
            .into_iter()
            .find(|w| w.profiles.iter().any(|p| p.id == profile))
            .ok_or_else(|| {
                ApiError::new(
                    ErrorCode::BackendUnavailable,
                    "no live worker owns this runtime profile",
                )
            })
    }

    pub async fn worker_for_sandbox(&self, id: Uuid) -> Result<WorkerRegistration, ApiError> {
        let profile: String = sqlx::query_scalar(
            "SELECT json_extract(payload,'$.profile') FROM sandboxes WHERE id=$1",
        )
        .bind(id.to_string())
        .fetch_optional(&self.pool)
        .await
        .map_err(db)?
        .ok_or_else(|| not_found("sandbox"))?;
        self.worker_for_profile(&profile).await
    }

    pub async fn registered_workers(&self) -> Result<Vec<WorkerRegistration>, ApiError> {
        let values: Vec<String> = sqlx::query_scalar(
            "SELECT value FROM meta WHERE key IN ('worker','worker.desktop') ORDER BY key",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(db)?;
        let now = Utc::now();
        let mut entries = Vec::new();
        for value in values {
            let worker: WorkerRegistration = decode(&value)?;
            if Self::is_worker_heartbeat_current(worker.heartbeat, now) {
                entries.push(worker);
            }
        }
        if entries.is_empty() {
            return Err(ApiError::new(
                ErrorCode::BackendUnavailable,
                "no current worker heartbeat",
            ));
        }
        Ok(entries)
    }

    pub async fn runtime_profiles(&self) -> Result<Vec<RuntimeProfile>, ApiError> {
        Ok(self
            .registered_workers()
            .await?
            .into_iter()
            .flat_map(|w| w.profiles)
            .collect())
    }
}

#[cfg(feature = "postgres")]
impl Store {
    /// First split writer performs the transition under the global write
    /// lock. An exclusive worker must not silently inherit a partition.
    pub(super) async fn claim_worker_mode(&self, tx: &mut MetadataTx<'_>) -> Result<(), ApiError> {
        if !matches!(self.backend, MetadataBackend::PostgresWorker(_)) {
            return Ok(());
        }
        let mode: Option<String> =
            sqlx::query_scalar("SELECT value FROM meta WHERE key='worker_mode'")
                .fetch_optional(&mut **tx)
                .await
                .map_err(db)?;
        match (self.worker_role(), mode.as_deref()) {
            (WorkerRole::Exclusive, None) => Ok(()),
            (WorkerRole::Exclusive, _) => Err(ApiError::new(
                ErrorCode::Conflict,
                "partitioned installation requires a scoped worker",
            )),
            (_, Some("split-v1")) => Ok(()),
            (_, Some(_)) => Err(internal()),
            (_, None) => {
                let foreign:i64=sqlx::query_scalar("SELECT COUNT(*) FROM sandboxes WHERE cleanup <> 'complete' AND json_extract(payload,'$.profile') NOT LIKE 'kubernetes-%'").fetch_one(&mut **tx).await.map_err(db)?;
                if foreign != 0 {
                    return Err(ApiError::new(
                        ErrorCode::Conflict,
                        "collect incompatible workloads before enabling workers",
                    ));
                }
                sqlx::query("INSERT INTO meta(key,value) VALUES('worker_mode','split-v1')")
                    .execute(&mut **tx)
                    .await
                    .map_err(db)?;
                sqlx::query("DELETE FROM meta WHERE key='worker'")
                    .execute(&mut **tx)
                    .await
                    .map_err(db)?;
                Ok(())
            }
        }
    }
}

impl Store {
    /// The in-process development catalog must use the API's pinned database,
    /// never an unverified URL or the session holding a worker lease.
    pub fn development_catalog(&self) -> Result<sqlx::AnyPool, ApiError> {
        #[cfg(feature = "postgres")]
        if matches!(self.backend, MetadataBackend::Postgres) {
            return Ok(self.pool.clone());
        }
        Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "the shared control plane requires a PostgreSQL API store",
        ))
    }

    pub async fn access_keys(&self) -> Result<Vec<ApiKey>, ApiError> {
        let payloads: Vec<String> = sqlx::query_scalar("SELECT payload FROM api_keys WHERE NOT EXISTS (SELECT 1 FROM meta m WHERE m.key='browser-session-v1.' || api_keys.id) ORDER BY id")
            .fetch_all(&self.pool)
            .await
            .map_err(db)?;
        payloads.iter().map(|raw| decode(raw)).collect()
    }
}
