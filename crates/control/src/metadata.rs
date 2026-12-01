use std::{
    error::Error,
    fs::{File, OpenOptions},
    path::{Path, PathBuf},
    time::Duration,
};

use goldenhoop_store::Store;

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
            Self::Postgres(path) => connect_postgres(path, false).await,
        }
    }

    pub(crate) async fn open_worker(&self) -> Result<(Store, Option<File>), Box<dyn Error>> {
        match self {
            Self::Sqlite(path) => {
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
            Self::Postgres(path) => Ok((connect_postgres(path, true).await?, None)),
        }
    }
}

#[cfg(feature = "postgres-metadata")]
async fn connect_postgres(path: &Path, worker: bool) -> Result<Store, Box<dyn Error>> {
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
    Ok(if worker {
        Store::open_postgres_worker(url).await?
    } else {
        Store::open_postgres(url).await?
    })
}

#[cfg(not(feature = "postgres-metadata"))]
async fn connect_postgres(_path: &Path, _worker: bool) -> Result<Store, Box<dyn Error>> {
    Err("this binary was built without postgres-metadata".into())
}

pub(crate) async fn wait_for_worker_session_loss(store: &Store) {
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        if !matches!(
            tokio::time::timeout(Duration::from_secs(5), store.check_worker_ownership()).await,
            Ok(Ok(()))
        ) {
            return;
        }
    }
}
