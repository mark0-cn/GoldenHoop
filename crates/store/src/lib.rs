//! Durable control state. Runtime access belongs exclusively to the worker.
mod artifacts;
mod batches;
pub use batches::BATCH_CREATE_SCOPE;
mod contexts;
pub use contexts::ContextEventError;
mod controllers;
pub use controllers::{ControllerAbsence, ControllerPhase, NetworkController};
mod desktop;
pub use desktop::lifecycle::{DesktopHibernatePlan, DesktopResumePlan};
pub use desktop::policy::DesktopPolicy;
mod executions;
pub use executions::ExecutionOutputAck;
mod fleet;
pub use fleet::FleetResource;
mod image_jobs;
mod isolated;
mod jobs;
pub use image_jobs::ImageJob;
mod lifecycle;
mod operational_metrics;
mod overview;
mod projects;
pub use lifecycle::{PendingLifecycleOperations, WorkClass};
pub use operational_metrics::{LATENCY_MILLIS, LifecycleBucket, OperationalMetrics};
pub mod capacity;
pub mod disk_queue;
mod network_dispatch;
mod network_policy;
mod network_policy_public;
mod pools;
#[cfg(feature = "postgres")]
pub mod postgres;
mod quota;
pub use network_dispatch::{NetworkCreateDispatch, NetworkCreateKind};
pub use network_policy_public::{NetworkOperatorPolicy, NetworkPolicyInputs, NetworkPolicySource};
pub use pools::POOL_CREATE_SCOPE;
mod networks;
pub use network_policy::{NetworkPolicyControl, NetworkPolicyOwner, NetworkPolicyPhase};
mod credentials;
#[cfg(test)]
mod pool_tests;
mod restorations;
mod rootfs_restorations;
mod volume_restorations;
pub use rootfs_restorations::StoredRootfsRestoration;
pub use volume_restorations::{StoredVolumeRestoration, VolumeRestorationPhase};
mod disk_access;
mod security;
pub mod team;
pub use disk_access::{DiskAccess, DiskGrant};
pub use security::AgentGrant;
mod sessions;
mod snapshots;
pub use networks::{
    NetworkAbsence, NetworkAllocation, NetworkBinding, NetworkNativeBinding, NetworkPhase,
};
pub use restorations::{RestoredExecutionBinding, StoredRestoration};
pub use snapshots::{SnapshotCaptureDispatch, SnapshotExecutionCandidate, StoredSnapshot};
mod templates;
pub use templates::{
    FrozenTemplateDefinition, StoredTemplate, StoredTemplateAllocation, StoredTemplateStartup,
    StoredTemplateVersion, TemplateDefinition, TemplateVersionPhase, template_public_error,
};
mod volumes;
pub use volumes::{
    ManagedVolumePhase, ManagedVolumeQuota, StoredManagedVolume, StoredVolumeAttachment,
};

use std::path::Path;
#[cfg(any(test, feature = "postgres"))]
use std::time::Duration;

use chrono::{DateTime, Utc};
use goldenhoop_protocol::*;
use goldenhoop_runtime::RuntimeHandle;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
#[cfg(test)]
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{
    Row,
    any::{AnyConnectOptions, AnyPoolOptions},
};
use uuid::Uuid;

// API-facing store methods share this database boundary. SQLite connection
// configuration and migrations remain specific to the local backend.
type MetadataDb = sqlx::Any;
type MetadataPool = sqlx::Pool<MetadataDb>;
type MetadataRow = sqlx::any::AnyRow;
type MetadataTx<'c> = sqlx::Transaction<'c, MetadataDb>;

#[derive(Clone)]
enum MetadataBackend {
    Sqlite,
    #[cfg(feature = "postgres")]
    Postgres,
    #[cfg(feature = "postgres")]
    PostgresWorker(postgres::WorkerObserver),
}

#[derive(Clone)]
pub struct Store {
    pub(crate) pool: MetadataPool,
    installation_id: Uuid,
    backend: MetadataBackend,
}

#[derive(Debug, Clone)]
pub struct StoredSandbox {
    pub sandbox: Sandbox,
    pub request: CreateSandbox,
    pub handle: Option<RuntimeHandle>,
    pub ever_running: bool,
    pub create_operation: Uuid,
}

#[derive(Debug, Clone)]
pub struct StoredExecution {
    pub execution: Execution,
    pub spec: CommandSpec,
    pub cancel_requested: bool,
    pub cursor: u64,
}

#[derive(Debug, Clone)]
pub struct StoredArtifact {
    pub artifact: Artifact,
    pub request: CreateArtifact,
    pub create_operation: Uuid,
}

#[derive(Debug, Clone)]
pub struct StoredSessionControl {
    pub request: SessionControl,
    pub receipt: SessionControlReceipt,
}

#[derive(Debug, Clone)]
pub struct StoredCodeContext {
    pub context: CodeContext,
    /// Set before any create RPC. A missing previously dispatched ID is not replayable.
    pub dispatched: bool,
    pub ever_ready: bool,
    /// Agent acknowledgement cursor, distinct from the public event cursor.
    pub cursor: u64,
    pub events_cursor: u64,
}

#[derive(Debug, Clone)]
pub struct StoredCodeRun {
    pub run: CodeRun,
    pub spec: CodeRunSpec,
    pub dispatched: bool,
    pub cancel_requested: bool,
}

mod workbench;
/// Aggregate compressed project history limit for an installation, in bytes.
pub const WORKSPACE_ARCHIVE_BUDGET: i64 = 8 * 1024 * 1024 * 1024;
mod worker_registry;
pub use worker_registry::WorkerRole;

/// Private host metadata. Never serialize this structure through the public API.
#[derive(Clone, Serialize, Deserialize)]
pub struct WorkerRegistration {
    pub id: Uuid,
    pub endpoint: String,
    pub token: String,
    pub heartbeat: DateTime<Utc>,
    pub profiles: Vec<RuntimeProfile>,
}

/// Aggregate observations only; this contains no sandbox or workload identity.
pub struct CleanupSummary {
    pub unknown: i64,
    pub pending_termination: i64,
    pub stale_termination: i64,
    pub unobserved_termination: i64,
}

fn internal() -> ApiError {
    ApiError::new(ErrorCode::Internal, "persistent state is invalid")
}
fn db(_error: sqlx::Error) -> ApiError {
    ApiError::new(
        ErrorCode::BackendUnavailable,
        "persistent store operation failed",
    )
}

/// Relational flags are integer bits in both schemas. A server expression
/// such as EXISTS can also return a native PostgreSQL boolean.
struct DbFlag(bool);

impl sqlx::Type<MetadataDb> for DbFlag {
    fn type_info() -> sqlx::any::AnyTypeInfo {
        <i64 as sqlx::Type<MetadataDb>>::type_info()
    }

    fn compatible(ty: &sqlx::any::AnyTypeInfo) -> bool {
        <i64 as sqlx::Type<MetadataDb>>::compatible(ty)
            || <bool as sqlx::Type<MetadataDb>>::compatible(ty)
    }
}

impl<'r> sqlx::Decode<'r, MetadataDb> for DbFlag {
    fn decode(value: sqlx::any::AnyValueRef<'r>) -> Result<Self, sqlx::error::BoxDynError> {
        use sqlx::ValueRef;
        if <bool as sqlx::Type<MetadataDb>>::compatible(&value.type_info()) {
            return <bool as sqlx::Decode<MetadataDb>>::decode(value).map(Self);
        }
        match <i64 as sqlx::Decode<MetadataDb>>::decode(value)? {
            0 => Ok(Self(false)),
            1 => Ok(Self(true)),
            _ => Err("relational flag is not a bit".into()),
        }
    }
}
fn encode(value: &impl Serialize) -> Result<String, ApiError> {
    serde_json::to_string(value).map_err(|_| internal())
}
fn decode<T: DeserializeOwned>(value: &str) -> Result<T, ApiError> {
    serde_json::from_str(value).map_err(|_| internal())
}
fn tag(value: &impl Serialize) -> Result<String, ApiError> {
    serde_json::to_value(value)
        .map_err(|_| internal())?
        .as_str()
        .map(str::to_owned)
        .ok_or_else(internal)
}
pub fn fingerprint(value: &impl Serialize) -> Result<String, ApiError> {
    Ok(format!("{:x}", Sha256::digest(encode(value)?)))
}
fn not_found(what: &str) -> ApiError {
    ApiError::new(ErrorCode::NotFound, format!("{what} not found"))
}
fn sandbox_row(row: &crate::MetadataRow) -> Result<StoredSandbox, ApiError> {
    let mut sandbox: Sandbox = decode(row.try_get("payload").map_err(db)?)?;
    let request: CreateSandbox = decode(row.try_get("request").map_err(db)?)?;
    if sandbox.gpu_count != request.gpu_count {
        return Err(internal());
    }
    sandbox.desired_state = decode(&format!(
        "\"{}\"",
        row.try_get::<&str, _>("desired").map_err(db)?
    ))?;
    Ok(StoredSandbox {
        sandbox,
        request,
        handle: row
            .try_get::<Option<&str>, _>("handle")
            .map_err(db)?
            .map(decode)
            .transpose()?,
        ever_running: row
            .try_get::<crate::DbFlag, _>("ever_running")
            .map_err(db)?
            .0,
        create_operation: Uuid::parse_str(row.try_get("create_operation").map_err(db)?)
            .map_err(|_| internal())?,
    })
}

async fn reserve(
    tx: &mut crate::MetadataTx<'_>,
    scope: &str,
    key: &str,
    fingerprint: &str,
    id: Uuid,
) -> Result<Option<Uuid>, ApiError> {
    goldenhoop_core::validate_idempotency_key(key)?;
    let inserted = sqlx::query("INSERT INTO idempotency(scope,client_key,fingerprint,resource_id) VALUES($1,$2,$3,$4) ON CONFLICT(scope,client_key) DO NOTHING")
        .bind(scope).bind(key).bind(fingerprint).bind(id.to_string()).execute(&mut **tx).await.map_err(db)?;
    if inserted.rows_affected() == 1 {
        return Ok(None);
    }
    let row = sqlx::query(
        "SELECT fingerprint,resource_id FROM idempotency WHERE scope=$1 AND client_key=$2",
    )
    .bind(scope)
    .bind(key)
    .fetch_one(&mut **tx)
    .await
    .map_err(db)?;
    if row.try_get::<&str, _>("fingerprint").map_err(db)? != fingerprint {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "idempotency key has different request content",
        ));
    }
    Ok(Some(
        Uuid::parse_str(row.try_get("resource_id").map_err(db)?).map_err(|_| internal())?,
    ))
}

/// Latest SQLite metadata format written by this build.
pub const SQLITE_SCHEMA_VERSION: u32 = 35;

impl Store {
    pub async fn open(path: &Path) -> Result<Self, ApiError> {
        if let Some(parent) = path.parent().filter(|path| !path.as_os_str().is_empty()) {
            let mut directories = std::fs::DirBuilder::new();
            directories.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                directories.mode(0o700);
            }
            directories.create(parent).map_err(|_| internal())?;
        }
        let mut file = std::fs::OpenOptions::new();
        file.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            file.mode(0o600);
        }
        match file.open(path) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err(internal()),
        }
        let metadata = std::fs::symlink_metadata(path).map_err(|_| internal())?;
        if !metadata.is_file() {
            return Err(ApiError::new(
                ErrorCode::Forbidden,
                "database must be a regular private file",
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o077 != 0 {
                return Err(ApiError::new(
                    ErrorCode::Forbidden,
                    "database file permissions must exclude group and other users",
                ));
            }
        }
        let path = std::path::absolute(path).map_err(|_| internal())?;
        let escaped = percent_encoding::utf8_percent_encode(
            path.to_str().ok_or_else(internal)?,
            percent_encoding::NON_ALPHANUMERIC,
        );
        // A path containing %, ?, #, or a Windows drive separator is data.
        // An opaque URL avoids interpreting any part of it as the authority.
        let url = format!("sqlite:{escaped}?mode=rw&cache=private");
        Self::connect_sqlite(&url, false).await
    }

    pub async fn memory() -> Result<Self, ApiError> {
        Self::connect_sqlite("sqlite::memory:?cache=private", true).await
    }

    async fn connect_sqlite(url: &str, in_memory: bool) -> Result<Self, ApiError> {
        sqlx::any::install_default_drivers();
        // One connection per process keeps transactions predictable. SQLite WAL permits
        // the separate API and worker processes to read while the other writes.
        let mut pool =
            AnyPoolOptions::new()
                .max_connections(1)
                .after_connect(move |connection, _| {
                    Box::pin(async move {
                        sqlx::query("PRAGMA foreign_keys=ON")
                            .execute(&mut *connection)
                            .await?;
                        sqlx::query("PRAGMA busy_timeout=5000")
                            .execute(&mut *connection)
                            .await?;
                        if !in_memory {
                            let journal: String = sqlx::query_scalar("PRAGMA journal_mode=WAL")
                                .fetch_one(&mut *connection)
                                .await?;
                            if journal.as_str() != "wal" {
                                return Err(sqlx::Error::Protocol(
                                    "SQLite did not enable WAL".into(),
                                ));
                            }
                            sqlx::query("PRAGMA synchronous=FULL")
                                .execute(&mut *connection)
                                .await?;
                        }
                        Ok(())
                    })
                });
        if in_memory {
            // Cancelling an acquire during its health-check await can drop
            // the sole connection and destroy an in-memory database. SQLx
            // documents this configuration for cancellation-safe acquisition.
            // This ephemeral database must also live for the Store lifetime.
            pool = pool
                .test_before_acquire(false)
                .idle_timeout(None)
                .max_lifetime(None);
        }
        let options: AnyConnectOptions = url.parse().map_err(db)?;
        let pool = pool.connect_with(options).await.map_err(db)?;
        let installation_id = match Self::initialize(&pool).await {
            Ok(id) => id,
            Err(error) => {
                // A failed transaction can still be returning its connection.
                // Wait for rollback and closure before returning a failed open;
                // callers must be able to preserve/move their database at once.
                pool.close().await;
                return Err(error);
            }
        };
        Ok(Self {
            pool,
            installation_id,
            backend: MetadataBackend::Sqlite,
        })
    }

    /// Open the shared metadata store on an explicitly selected PostgreSQL
    /// database. No SQLite connection is attempted if setup or migration fails.
    #[cfg(feature = "postgres")]
    pub async fn open_postgres(url: &str) -> Result<Self, ApiError> {
        Self::open_postgres_as(url, None).await
    }

    /// Open the sole worker for this PostgreSQL installation. The pool keeps
    /// its original locked server session and cannot replace it after loss.
    #[cfg(feature = "postgres")]
    pub async fn open_postgres_worker(url: &str) -> Result<Self, ApiError> {
        Self::open_postgres_worker_for(url, WorkerRole::Exclusive).await
    }

    #[cfg(feature = "postgres")]
    pub async fn open_postgres_worker_for(url: &str, role: WorkerRole) -> Result<Self, ApiError> {
        Self::open_postgres_as(url, Some(role)).await
    }

    #[cfg(feature = "postgres")]
    async fn open_postgres_as(url: &str, worker: Option<WorkerRole>) -> Result<Self, ApiError> {
        let installation_id = postgres::prepare_shared(url).await?;
        sqlx::any::install_default_drivers();
        let backend = if let Some(role) = worker {
            let owner = Self::postgres_pool(url, installation_id, Some(role)).await?;
            MetadataBackend::PostgresWorker(postgres::WorkerObserver::open(owner, url, role).await?)
        } else {
            MetadataBackend::Postgres
        };
        // Reads and disjoint event writes can overlap. Only the pinned owner
        // may register this worker or change installation-wide state.
        let store = Self {
            pool: Self::postgres_pool(url, installation_id, None).await?,
            installation_id,
            backend,
        };
        if let Err(error) = store.claim_shared_postgres().await {
            store.close().await;
            return Err(error);
        }
        Ok(store)
    }

    #[cfg(feature = "postgres")]
    async fn postgres_pool(
        url: &str,
        installation_id: Uuid,
        role: Option<WorkerRole>,
    ) -> Result<MetadataPool, ApiError> {
        use std::sync::{Arc, OnceLock};

        let worker = role.is_some();
        let original = Arc::new(OnceLock::new());
        let attempt = original.clone();
        let mut options = AnyPoolOptions::new()
            .max_connections(if worker { 1 } else { 8 })
            .acquire_timeout(Duration::from_secs(10))
            .after_connect(move |connection, _| {
                let attempt = attempt.clone();
                Box::pin(async move {
                    if worker && attempt.get().is_some() {
                        return Err(sqlx::Error::Protocol(
                            "PostgreSQL worker session cannot be replaced".into(),
                        ));
                    }
                    for statement in [
                        "SET search_path TO pg_catalog, goldenhoop_control, pg_temp",
                        "SET lock_timeout TO '10s'",
                        "SET default_transaction_isolation TO 'repeatable read'",
                    ] {
                        sqlx::query(statement).execute(&mut *connection).await?;
                    }
                    let id: String = sqlx::query_scalar(
                        "SELECT value FROM goldenhoop_control.meta WHERE key='installation_id'",
                    )
                    .fetch_one(&mut *connection)
                    .await?;
                    if id != installation_id.to_string() {
                        return Err(sqlx::Error::Protocol(
                            "metadata connection belongs to another installation".into(),
                        ));
                    }
                    if let Some(role) = role {
                        let locked = postgres::acquire_worker_session(connection, role).await?;
                        attempt.set(locked).map_err(|_| {
                            sqlx::Error::Protocol(
                                "PostgreSQL worker tried to open a second session".into(),
                            )
                        })?;
                    }
                    Ok(())
                })
            });
        if worker {
            options = options
                .acquire_timeout(Duration::from_secs(3))
                .test_before_acquire(false)
                .idle_timeout(None)
                .max_lifetime(None);
        }
        let pool = options.connect(url).await.map_err(db)?;
        if worker && original.get() != Some(&true) {
            pool.close().await;
            let mut busy = ApiError::new(
                ErrorCode::Conflict,
                "another worker already owns this PostgreSQL installation",
            );
            busy.retryable = true;
            return Err(busy);
        }
        Ok(pool)
    }

    /// Check the original worker's session lock independently of its writer
    /// connection. A conflict means the lock is absent; a backend error means
    /// ownership could not be verified. SQLite uses a process-lifetime file lock.
    pub async fn check_worker_ownership(&self) -> Result<(), ApiError> {
        match &self.backend {
            MetadataBackend::Sqlite => Ok(()),
            #[cfg(feature = "postgres")]
            MetadataBackend::Postgres => Err(ApiError::new(
                ErrorCode::Conflict,
                "PostgreSQL worker ownership is required",
            )),
            #[cfg(feature = "postgres")]
            MetadataBackend::PostgresWorker(observer) => observer.check().await,
        }
    }

    #[cfg(feature = "postgres")]
    async fn claim_shared_postgres(&self) -> Result<(), ApiError> {
        let mut tx = self.begin_write().await?;
        let mode: Option<String> = sqlx::query_scalar(
            "SELECT value FROM goldenhoop_control.meta WHERE key='store_protocol'",
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(db)?;
        match mode.as_deref() {
            Some(postgres::SHARED_MODE) => {}
            Some(_) => return Err(internal()),
            None => {
                let open_native_boot: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM goldenhoop_control.sandboxes
                     WHERE start_dispatch_id IS NOT NULL AND cleanup <> 'complete'",
                )
                .fetch_one(&mut *tx)
                .await
                .map_err(db)?;
                if open_native_boot != 0 {
                    return Err(ApiError::new(
                        ErrorCode::Conflict,
                        "an original native startup must be collected before switching writers",
                    ));
                }
                sqlx::query(
                    "INSERT INTO goldenhoop_control.meta(key,value) VALUES('store_protocol',$1)",
                )
                .bind(postgres::SHARED_MODE)
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            }
        }
        self.claim_worker_mode(&mut tx).await?;
        // Startup of the worker and API can overlap. Keep the one-time
        // import under the same control writer lock as schema preparation.
        disk_access::migrate(self, &mut tx).await?;
        tx.commit().await.map_err(db)
    }

    async fn initialize(pool: &MetadataPool) -> Result<Uuid, ApiError> {
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        sqlx::raw_sql(include_str!("schema.sql"))
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        sqlx::query(
            "INSERT INTO meta(key,value) VALUES('schema_version','1') ON CONFLICT(key) DO NOTHING",
        )
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        let version: String =
            sqlx::query_scalar("SELECT value FROM meta WHERE key='schema_version'")
                .fetch_one(&mut *tx)
                .await
                .map_err(db)?;
        let version: u32 = version.parse().map_err(|_| internal())?;
        if !(1..=SQLITE_SCHEMA_VERSION).contains(&version) {
            return Err(ApiError::new(
                ErrorCode::UnsupportedCapability,
                "database schema version is unsupported",
            ));
        }
        let migrations = [
            (2, include_str!("schema-v2.sql")),
            (3, include_str!("schema-v3.sql")),
            (4, include_str!("schema-v4.sql")),
            (5, include_str!("schema-v5.sql")),
            (6, include_str!("schema-v6.sql")),
            (7, include_str!("schema-v7.sql")),
            (8, include_str!("schema-v8.sql")),
            (9, include_str!("schema-v9.sql")),
            (10, include_str!("schema-v10.sql")),
            (11, include_str!("schema-v11.sql")),
            (12, include_str!("schema-v12.sql")),
            (13, include_str!("schema-v13.sql")),
            (14, include_str!("schema-v14.sql")),
            (15, include_str!("schema-v15.sql")),
            (16, include_str!("schema-v16.sql")),
            (17, include_str!("schema-v17.sql")),
            (18, include_str!("schema-v18.sql")),
            (19, include_str!("schema-v19.sql")),
            (20, include_str!("schema-v20.sql")),
            (21, include_str!("schema-v21.sql")),
            (22, include_str!("schema-v22.sql")),
            (23, include_str!("schema-v23.sql")),
            (24, include_str!("schema-v24.sql")),
            (25, include_str!("schema-v25.sql")),
            (26, include_str!("schema-v26.sql")),
            (27, include_str!("schema-v27.sql")),
            (28, include_str!("schema-v28.sql")),
            (29, include_str!("schema-v29.sql")),
            (30, include_str!("schema-v30.sql")),
            (31, include_str!("schema-v31.sql")),
            (32, include_str!("schema-v32.sql")),
            (33, include_str!("schema-v33.sql")),
            (34, include_str!("schema-v34.sql")),
            (35, include_str!("schema-v35.sql")),
        ];
        for (target, migration) in migrations {
            if version < target {
                sqlx::raw_sql(migration)
                    .execute(&mut *tx)
                    .await
                    .map_err(db)?;
            }
        }
        sqlx::raw_sql(include_str!("scheduler-indexes.sql"))
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        sqlx::query(
            "CREATE INDEX IF NOT EXISTS desktop_policy_running ON sandboxes(id)
                     WHERE state='running' AND desired='running' AND cleanup='pending'",
        )
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        sqlx::query(
            "INSERT INTO meta(key,value) VALUES('installation_id',$1) ON CONFLICT(key) DO NOTHING",
        )
        .bind(Uuid::new_v4().to_string())
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        let value: String =
            sqlx::query_scalar("SELECT value FROM meta WHERE key='installation_id'")
                .fetch_one(&mut *tx)
                .await
                .map_err(db)?;
        let installation_id = Uuid::parse_str(&value).map_err(|_| internal())?;
        tx.commit().await.map_err(db)?;
        Ok(installation_id)
    }

    pub fn installation_id(&self) -> Uuid {
        self.installation_id
    }

    /// Best effort post-commit wake. The database still holds every pending
    /// action, and no resource identifier or credential is sent to listeners.
    pub async fn signal_worker(&self) -> Result<bool, ApiError> {
        #[cfg(feature = "postgres")]
        if matches!(self.backend, MetadataBackend::Postgres) {
            sqlx::query("SELECT pg_catalog.pg_notify($1,'') IS NULL")
                .bind(self.work_channel())
                .execute(&self.pool)
                .await
                .map_err(db)?;
            return Ok(true);
        }
        Ok(false)
    }

    #[cfg(feature = "postgres")]
    fn work_channel(&self) -> String {
        format!("goldenhoop_{}", self.installation_id.simple())
    }

    /// Coalesce PostgreSQL notifications into the local scheduler. The caller
    /// cancels this future when the worker shuts down. SQLite uses local RPC.
    #[cfg(feature = "postgres")]
    pub async fn watch_work(&self, wake: &tokio::sync::Notify) {
        if let MetadataBackend::PostgresWorker(owner) = &self.backend {
            let channel = self.work_channel();
            let mut disconnected = false;
            loop {
                if let Ok(mut listener) = owner.listen(&channel).await {
                    if disconnected {
                        eprintln!("{{\"event\":\"worker_queue_listener_restored\"}}");
                        disconnected = false;
                    }
                    // Cover commits that raced initial subscription or reconnect.
                    wake.notify_one();
                    while let Ok(Some(_)) = listener.try_recv().await {
                        wake.notify_one();
                    }
                }
                if !disconnected {
                    // DB errors may contain the connection URL. Log only transitions.
                    eprintln!(
                        "{{\"event\":\"worker_queue_listener_unavailable\",\"fallback\":\"polling\"}}"
                    );
                    disconnected = true;
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }

    pub async fn close(&self) {
        #[cfg(feature = "postgres")]
        if let MetadataBackend::PostgresWorker(observer) = &self.backend {
            observer.close().await;
        }
        self.pool.close().await;
    }

    async fn begin_write(&self) -> Result<crate::MetadataTx<'_>, ApiError> {
        match &self.backend {
            MetadataBackend::Sqlite => self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db),
            #[cfg(feature = "postgres")]
            MetadataBackend::Postgres | MetadataBackend::PostgresWorker(_) => {
                let pool = match &self.backend {
                    MetadataBackend::PostgresWorker(observer) => observer.owner(),
                    _ => &self.pool,
                };
                let mut tx = pool
                    .begin_with("BEGIN ISOLATION LEVEL READ COMMITTED")
                    .await
                    .map_err(db)?;
                if matches!(self.backend, MetadataBackend::PostgresWorker(_)) {
                    postgres::verify_worker_session(&mut tx, self.worker_role()).await?;
                }
                sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock($1) IS NULL")
                    .bind(postgres::CONTROL_WRITE_LOCK)
                    .execute(&mut *tx)
                    .await
                    .map_err(db)?;
                Ok(tx)
            }
        }
    }

    /// Use only when all writes are confined to a single resource and its
    /// dependent rows. Admission, ownership changes and cleanup take the
    /// exclusive lock, so they cannot race or miss an in-flight event batch.
    async fn begin_resource_write(&self, id: Uuid) -> Result<MetadataTx<'_>, ApiError> {
        #[cfg(feature = "postgres")]
        if let MetadataBackend::PostgresWorker(observer) = &self.backend {
            let mut tx = self
                .pool
                .begin_with("BEGIN ISOLATION LEVEL READ COMMITTED")
                .await
                .map_err(db)?;
            observer.lock_resource(&mut tx, id).await?;
            return Ok(tx);
        }
        #[cfg(not(feature = "postgres"))]
        let _ = id;
        self.begin_write().await
    }

    pub async fn register_worker(&self, worker: &WorkerRegistration) -> Result<(), ApiError> {
        #[cfg(feature = "postgres")]
        if matches!(self.backend, MetadataBackend::Postgres) {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "PostgreSQL worker ownership is required",
            ));
        }
        let role = self.worker_role();
        if worker
            .profiles
            .iter()
            .any(|profile| !role.accepts(&profile.id))
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "registration does not belong to this worker role",
            ));
        }
        let mut tx = self.begin_write().await?;
        let previous: Option<String> = sqlx::query_scalar("SELECT value FROM meta WHERE key=$1")
            .bind(role.key())
            .fetch_optional(&mut *tx)
            .await
            .map_err(db)?;
        let previous = previous
            .as_deref()
            .map(decode::<WorkerRegistration>)
            .transpose()?;
        if role != WorkerRole::DesktopNode
            && previous.as_ref().is_none_or(|old| old.id != worker.id)
        {
            network_policy::fence_other_workers(&mut tx, worker.id, self.installation_id).await?;
        }
        sqlx::query("INSERT INTO meta(key,value) VALUES($1,$2) ON CONFLICT(key) DO UPDATE SET value=excluded.value")
            .bind(role.key()).bind(encode(worker)?).execute(&mut *tx).await.map_err(db)?;
        tx.commit().await.map_err(db)?;
        Ok(())
    }

    async fn worker_payload(&self) -> Result<Option<String>, ApiError> {
        sqlx::query_scalar("SELECT value FROM meta WHERE key=$1")
            .bind(self.worker_role().key())
            .fetch_optional(&self.pool)
            .await
            .map_err(db)
    }

    pub async fn worker(&self) -> Result<WorkerRegistration, ApiError> {
        current_worker(self.worker_payload().await?, Utc::now())
    }

    /// Last recorded heartbeat, including a stale one, without private transport data.
    pub async fn worker_heartbeat(&self) -> Result<Option<DateTime<Utc>>, ApiError> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT key,value FROM meta WHERE key IN ('worker','worker.desktop','worker_mode')",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(db)?;
        let expected = if rows.iter().any(|(key, _)| key == "worker_mode") {
            2
        } else {
            1
        };
        let mut heartbeats = Vec::new();
        for (key, value) in rows {
            if key != "worker_mode" {
                heartbeats.push(decode::<WorkerRegistration>(&value)?.heartbeat);
            }
        }
        if heartbeats.len() != expected {
            return Ok(None);
        }
        Ok(heartbeats.into_iter().min())
    }

    pub fn is_worker_heartbeat_current(heartbeat: DateTime<Utc>, now: DateTime<Utc>) -> bool {
        now.signed_duration_since(heartbeat).num_seconds() <= 10
            && heartbeat <= now + chrono::Duration::seconds(5)
    }

    pub async fn cleanup_summary(
        &self,
        stale_before: DateTime<Utc>,
    ) -> Result<CleanupSummary, ApiError> {
        let query = match self.backend {
            MetadataBackend::Sqlite => "SELECT COUNT(CASE WHEN cleanup='unknown' THEN 1 END),
                 COUNT(CASE WHEN desired='terminated' THEN 1 END),
                 COUNT(CASE WHEN desired='terminated' AND
                       julianday(json_extract(payload, '$.observed_at')) < julianday($1) THEN 1 END),
                 COUNT(CASE WHEN desired='terminated' AND
                       json_extract(payload, '$.observed_at') IS NULL THEN 1 END)
                 FROM sandboxes WHERE cleanup IN ('pending','unknown')",
            #[cfg(feature = "postgres")]
            MetadataBackend::Postgres | MetadataBackend::PostgresWorker(_) => {
                "SELECT COUNT(CASE WHEN cleanup='unknown' THEN 1 END),
                 COUNT(CASE WHEN desired='terminated' THEN 1 END),
                 COUNT(CASE WHEN desired='terminated' AND
                       CAST(payload::jsonb->>'observed_at' AS timestamptz) <
                       CAST(CAST($1 AS text) AS timestamptz) THEN 1 END),
                 COUNT(CASE WHEN desired='terminated' AND
                       (payload::jsonb->>'observed_at') IS NULL THEN 1 END)
                 FROM sandboxes WHERE cleanup IN ('pending','unknown')"
            }
        };
        let (unknown, pending_termination, stale_termination, unobserved_termination) =
            sqlx::query_as::<_, (i64, i64, i64, i64)>(query)
                .bind(stale_before.to_rfc3339())
                .fetch_one(&self.pool)
                .await
                .map_err(db)?;
        Ok(CleanupSummary {
            unknown,
            pending_termination,
            stale_termination,
            unobserved_termination,
        })
    }
}

fn current_worker(
    value: Option<String>,
    now: DateTime<Utc>,
) -> Result<WorkerRegistration, ApiError> {
    let worker: WorkerRegistration = decode(&value.ok_or_else(|| {
        ApiError::new(ErrorCode::BackendUnavailable, "worker has not registered")
    })?)?;
    if !Store::is_worker_heartbeat_current(worker.heartbeat, now) {
        return Err(ApiError::new(
            ErrorCode::BackendUnavailable,
            "worker heartbeat is stale",
        ));
    }
    Ok(worker)
}

impl Store {
    pub async fn idempotent_resource(
        &self,
        scope: &str,
        key: &str,
        fingerprint: &str,
    ) -> Result<Option<Uuid>, ApiError> {
        goldenhoop_core::validate_idempotency_key(key)?;
        let row = sqlx::query(
            "SELECT fingerprint,resource_id FROM idempotency WHERE scope=$1 AND client_key=$2",
        )
        .bind(scope)
        .bind(key)
        .fetch_optional(&self.pool)
        .await
        .map_err(db)?;
        row.map(|row| {
            if row.try_get::<&str, _>("fingerprint").map_err(db)? != fingerprint {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "idempotency key has different request content",
                ));
            }
            Uuid::parse_str(row.try_get("resource_id").map_err(db)?).map_err(|_| internal())
        })
        .transpose()
    }
}
