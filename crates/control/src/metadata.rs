use std::{
    error::Error,
    fs::{File, OpenOptions},
    path::{Path, PathBuf},
    time::Duration,
};

use goldenhoop_protocol::{ApiError, ErrorCode};
use goldenhoop_store::{Store, WorkerRole};

#[derive(clap::Args)]
pub(crate) struct MetadataOptions {
    /// SQLite metadata path (default: state/goldenhoop.db).
    #[arg(
        long,
        global = true,
        env = "GOLDENHOOP_DATABASE",
        conflicts_with = "postgres_url_file"
    )]
    database: Option<PathBuf>,
    /// Private file containing the PostgreSQL URL; requires the postgres-metadata build feature.
    #[arg(long, global = true, env = "GOLDENHOOP_POSTGRES_URL_FILE")]
    postgres_url_file: Option<PathBuf>,
}

pub(crate) enum Metadata {
    Sqlite(PathBuf),
    Postgres(PathBuf),
}

impl MetadataOptions {
    pub(crate) fn select(self) -> Metadata {
        match self.postgres_url_file {
            Some(path) => Metadata::Postgres(path),
            None => Metadata::Sqlite(
                self.database
                    .unwrap_or_else(|| "state/goldenhoop.db".into()),
            ),
        }
    }
}

impl Metadata {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Sqlite(_) => "sqlite",
            Self::Postgres(_) => "postgres",
        }
    }

    pub(crate) fn is_postgres(&self) -> bool {
        matches!(self, Self::Postgres(_))
    }

    pub(crate) fn sqlite_path(&self) -> Option<&Path> {
        match self {
            Self::Sqlite(path) => Some(path),
            Self::Postgres(_) => None,
        }
    }

    pub(crate) async fn open_api(&self) -> Result<Store, Box<dyn Error>> {
        match self {
            Self::Sqlite(path) => Ok(Store::open(path).await?),
            Self::Postgres(path) => connect_postgres(path, None).await,
        }
    }

    pub(crate) async fn open_worker_when_available(
        &self,
        standby: bool,
        role: WorkerRole,
        directory: Option<&Path>,
    ) -> Result<(Store, Option<File>), Box<dyn Error>> {
        loop {
            match self.open_worker(role).await {
                Err(error)
                    if standby
                        && error
                            .downcast_ref::<ApiError>()
                            .is_some_and(|e| e.code == ErrorCode::Conflict && e.retryable) =>
                {
                    if let Some(dir) = directory {
                        std::fs::write(dir.join("standby-verified"), "waiting")?;
                    }
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(3)) => {}
                        _ = tokio::signal::ctrl_c() => return Err("standby stopped".into()),
                    }
                }
                result => {
                    if let Some(dir) = directory
                        && let Err(error) = std::fs::remove_file(dir.join("standby-verified"))
                        && error.kind() != std::io::ErrorKind::NotFound
                    {
                        return Err(error.into());
                    }
                    return result;
                }
            }
        }
    }

    pub(crate) async fn open_worker(
        &self,
        role: WorkerRole,
    ) -> Result<(Store, Option<File>), Box<dyn Error>> {
        match self {
            Self::Sqlite(path) => {
                if role != WorkerRole::Exclusive {
                    return Err("shared workers require PostgreSQL".into());
                }
                let store = Store::open(path).await?;
                let mut options = OpenOptions::new();
                options.read(true).write(true).create(true).truncate(false);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600);
                }
                // Retain the stable lock inode when the process exits.
                let lock = options.open(path.with_extension("worker.lock"))?;
                fs2::FileExt::try_lock_exclusive(&lock)
                    .map_err(|_| "another worker already owns this local database")?;
                Ok((store, Some(lock)))
            }
            Self::Postgres(path) => Ok((connect_postgres(path, Some(role)).await?, None)),
        }
    }
}

/// A standby API shares metadata with the active pod but cannot reach that
/// pod's loopback RPC listener. Never forward work across that boundary.
pub(crate) async fn require_local_worker(
    axum::extract::State((store, path)): axum::extract::State<(Store, PathBuf)>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if request.uri().path() != "/livez" {
        let active = async {
            let id = tokio::fs::read_to_string(path).await.ok()?;
            let worker = store.worker().await.ok()?;
            (id == worker.id.to_string()).then_some(())
        };
        if !matches!(
            tokio::time::timeout(Duration::from_secs(2), active).await,
            Ok(Some(()))
        ) {
            return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
    }
    next.run(request).await
}

#[cfg(feature = "postgres-metadata")]
async fn connect_postgres(
    path: &Path,
    worker: Option<WorkerRole>,
) -> Result<Store, Box<dyn Error>> {
    let bytes = goldenhoop_credentials::read_private_config(path)?;
    if bytes.len() > 8192 {
        return Err("PostgreSQL URL file exceeds 8 KiB".into());
    }
    let url = std::str::from_utf8(&bytes)
        .map_err(|_| "invalid PostgreSQL URL file")?
        .trim();
    if url.is_empty() || url.contains(['\r', '\n', '\0']) {
        return Err("invalid PostgreSQL URL file".into());
    }
    Ok(if let Some(role) = worker {
        Store::open_postgres_worker_for(url, role).await?
    } else {
        Store::open_postgres(url).await?
    })
}

#[cfg(not(feature = "postgres-metadata"))]
async fn connect_postgres(
    _path: &Path,
    _worker: Option<WorkerRole>,
) -> Result<Store, Box<dyn Error>> {
    Err("this binary was built without postgres-metadata".into())
}

pub(crate) async fn wait_for_worker_session_loss(store: &Store) -> ApiError {
    monitor_ownership(
        || store.check_worker_ownership(),
        Duration::from_secs(1),
        Duration::from_secs(5),
    )
    .await
}

async fn monitor_ownership<F: Future<Output = Result<(), ApiError>>>(
    mut probe: impl FnMut() -> F,
    interval: Duration,
    grace: Duration,
) -> ApiError {
    // A negative proof fences immediately. A failed catalog read denies new
    // work but can recover; bound how long in-flight work may keep running.
    let mut deadline = tokio::time::Instant::now() + grace;
    loop {
        let next_check = async {
            tokio::time::sleep(interval).await;
            probe().await
        };
        match tokio::time::timeout_at(deadline, next_check).await {
            Ok(Ok(())) => deadline = tokio::time::Instant::now() + grace,
            Ok(Err(error)) if error.code == ErrorCode::Conflict => return error,
            Ok(Err(_)) if tokio::time::Instant::now() < deadline => {}
            _ => {
                return ApiError::new(
                    ErrorCode::BackendUnavailable,
                    "worker ownership could not be verified before its deadline",
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_probe_can_recover_before_confirmed_loss_fences_the_worker() {
        let mut observations = [
            Err(ApiError::new(ErrorCode::BackendUnavailable, "catalog busy")),
            Ok(()),
            Err(ApiError::new(ErrorCode::Conflict, "lock absent")),
        ]
        .into_iter();
        let result = monitor_ownership(
            || std::future::ready(observations.next().unwrap()),
            Duration::ZERO,
            Duration::from_secs(5),
        )
        .await;
        assert_eq!(result.code, ErrorCode::Conflict);
        assert_eq!(observations.len(), 0);
    }

    #[tokio::test]
    async fn a_probe_that_never_answers_fences_with_unverified_ownership() {
        let result = monitor_ownership(
            std::future::pending,
            Duration::ZERO,
            Duration::from_millis(20),
        )
        .await;
        assert_eq!(result.code, ErrorCode::BackendUnavailable);
    }
}
