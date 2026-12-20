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

/// A pod may only serve requests through its own elected Kubernetes worker.
/// The desktop worker stays on the KVM node. Both ends of the authenticated
/// relay use the same fixed port on their respective loopback interfaces.
#[derive(Clone)]
pub(crate) struct LocalWorker {
    store: Store,
    marker: PathBuf,
    desktop_port: Option<u16>,
}

fn permits_relay(profile: &str, endpoint: &str, port: u16) -> bool {
    profile != "local-firecracker" || endpoint == format!("http://127.0.0.1:{port}")
}

impl LocalWorker {
    pub(crate) fn new(store: Store, directory: PathBuf, desktop_port: Option<u16>) -> Self {
        Self {
            store,
            marker: directory.join("active-worker"),
            desktop_port,
        }
    }

    async fn is_owner(&self) -> bool {
        let active = async {
            let id = tokio::fs::read_to_string(&self.marker).await.ok()?;
            if let Some(port) = self.desktop_port {
                let workers = self.store.registered_workers().await.ok()?;
                let local = workers.iter().any(|w| {
                    w.id.to_string() == id
                        && w.profiles.iter().any(|p| p.id == "kubernetes-gvisor")
                        && w.profiles
                            .iter()
                            .all(|p| WorkerRole::Kubernetes.accepts(&p.id))
                });
                // A missing desktop heartbeat makes only that runtime unavailable.
                // A mismatched endpoint indicates a misconfigured trusted relay.
                let routes = workers.iter().all(|w| {
                    w.profiles
                        .iter()
                        .all(|p| permits_relay(&p.id, &w.endpoint, port))
                });
                return (local && routes).then_some(());
            }
            let worker = self.store.worker().await.ok()?;
            (id == worker.id.to_string()).then_some(())
        };
        matches!(
            tokio::time::timeout(Duration::from_secs(2), active).await,
            Ok(Some(()))
        )
    }

    #[cfg(target_os = "linux")]
    pub(crate) async fn wait_for_shared_owner(&self) -> Result<(), Box<dyn Error>> {
        tokio::time::timeout(Duration::from_secs(360), async {
            while !self.is_owner().await {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        })
        .await
        .map_err(|_| "no elected Kubernetes worker with matching desktop relay in this pod")?;
        Ok(())
    }
}

pub(crate) async fn require_local_worker(
    axum::extract::State(owner): axum::extract::State<LocalWorker>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if request.uri().path() != "/livez" && !owner.is_owner().await {
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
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
    async fn shared_api_fences_missing_and_replaced_pod_markers() {
        use goldenhoop_protocol::{
            Availability, Isolation, Placement, ResourceLimits, RuntimeProfile,
        };
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("pod.db")).await.unwrap();
        let owner = LocalWorker::new(store.clone(), dir.path().to_path_buf(), Some(17894));
        let mut registration = goldenhoop_store::WorkerRegistration {
            id: uuid::Uuid::new_v4(),
            endpoint: "http://127.0.0.1:23352".into(),
            token: uuid::Uuid::new_v4().to_string(),
            heartbeat: chrono::Utc::now(),
            profiles: vec![RuntimeProfile {
                id: "kubernetes-gvisor".into(),
                isolation: Isolation::Gvisor,
                placement: Placement::Kubernetes,
                availability: Availability::Available,
                capabilities: Default::default(),
                code_languages: Default::default(),
                max_resources: ResourceLimits {
                    cpu_millis: 1000,
                    memory_bytes: 1 << 30,
                    pids: 256,
                },
                max_ttl_seconds: 3600,
                reason: None,
            }],
        };
        store.register_worker(&registration).await.unwrap();
        assert!(!owner.is_owner().await);
        std::fs::write(&owner.marker, registration.id.to_string()).unwrap();
        assert!(owner.is_owner().await);
        registration.id = uuid::Uuid::new_v4();
        store.register_worker(&registration).await.unwrap();
        assert!(!owner.is_owner().await);
        registration.profiles[0].id = "local-firecracker".into();
        std::fs::write(&owner.marker, registration.id.to_string()).unwrap();
        store.register_worker(&registration).await.unwrap();
        assert!(!owner.is_owner().await);
        store.close().await;
    }

    #[test]
    fn desktop_relay_is_bound_to_its_configured_loopback_port() {
        let profile = "local-firecracker";
        assert!(permits_relay(profile, "http://127.0.0.1:17894", 17894));
        for endpoint in [
            "http://localhost:17894",
            "https://127.0.0.1:17894",
            "http://127.0.0.1:17893",
            "http://10.0.0.1:17894",
            "http://127.0.0.1:17894/other",
        ] {
            assert!(!permits_relay(profile, endpoint, 17894));
        }
        assert!(permits_relay(
            "kubernetes-qemu",
            "http://127.0.0.1:41250",
            17894
        ));
    }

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
