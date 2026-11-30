use std::{
    io::Read,
    net::IpAddr,
    path::{Path, PathBuf},
    str::FromStr,
};

use kube::{
    Config,
    config::{KubeConfigOptions, Kubeconfig},
};
use serde::Deserialize;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions, PgSslMode};
use zeroize::Zeroizing;

use super::*;
use crate::{ControlReservations, NodeRoute, Reconciler, Scope};

const CONFIG_BYTES: usize = 512 * 1024;
const PRIVATE_KEY_BYTES: usize = 64 * 1024;
const URL_BYTES: usize = 8 * 1024;
const CONNECT: Duration = Duration::from_secs(10);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GatewayConfig {
    scope: PathBuf,
    writer_kubeconfig: PathBuf,
    reader_kubeconfig: PathBuf,
    journal_url_file: PathBuf,
    routes: PathBuf,
    node_ca: PathBuf,
    certificate: PathBuf,
    key: PathBuf,
    pod_pid_limit: u32,
}

impl KubernetesDriver {
    /// Load trusted, explicitly configured service identities. Kubernetes
    /// credentials and the PostgreSQL URL stay in the worker process.
    pub async fn connect(path: &Path, installation: Uuid) -> Result<Self, ApiError> {
        let config: GatewayConfig = json(path)?;
        let scope: Scope = json(&config.scope)?;
        if scope.installation_id != installation {
            return Err(invalid(
                "Kubernetes scope and public worker installation identities differ",
            ));
        }
        if scope.gvisor_loopback.is_none() || scope.agent_image.is_none() {
            return Err(invalid(
                "Kubernetes profile requires a guarded class and pinned agent image",
            ));
        }
        let (writer, reader) = tokio::try_join!(
            kubeconfig(&config.writer_kubeconfig),
            kubeconfig(&config.reader_kubeconfig),
        )?;
        if writer.cluster_url != reader.cluster_url {
            return Err(invalid(
                "Kubernetes writer and node reader must use the same API server",
            ));
        }
        let options = Zeroizing::new(bounded(&config.journal_url_file, URL_BYTES)?);
        let options = std::str::from_utf8(&options)
            .map_err(|_| config_error())?
            .trim();
        if !options.starts_with("postgres://") && !options.starts_with("postgresql://") {
            return Err(config_error());
        }
        let options = PgConnectOptions::from_str(options).map_err(|_| config_error())?;
        let local = options.get_socket().is_some()
            || options
                .get_host()
                .parse::<IpAddr>()
                .is_ok_and(|ip| ip.is_loopback());
        if !local && !matches!(options.get_ssl_mode(), PgSslMode::VerifyFull) {
            return Err(invalid(
                "remote Kubernetes journals require PostgreSQL sslmode=verify-full",
            ));
        }
        let routes: Vec<NodeRoute> = json(&config.routes)?;
        let key = Zeroizing::new(bounded(&config.key, PRIVATE_KEY_BYTES)?);
        let router = NodeRouter::new(
            Reconciler::new(reader, scope.clone()).map_err(|_| config_error())?,
            routes,
            &bounded(&config.node_ca, CONFIG_BYTES)?,
            &bounded(&config.certificate, CONFIG_BYTES)?,
            &key,
        )
        .map_err(|_| config_error())?;
        let pool = timeout(
            CONNECT,
            PgPoolOptions::new()
                .max_connections(8)
                .acquire_timeout(CONNECT)
                .connect_with(options),
        )
        .await
        .map_err(|_| journal_unavailable())?
        .map_err(|_| journal_unavailable())?;
        let control = ControlReservations::new(writer, scope).map_err(|_| config_error())?;
        let journal = DurableReservations::new(pool, control)
            .await
            .map_err(|_| journal_unavailable())?;
        Self::new(journal, router, config.pod_pid_limit)
    }
}

async fn kubeconfig(path: &Path) -> Result<Config, ApiError> {
    if !path.is_absolute()
        || std::fs::metadata(path).map_err(|_| config_error())?.len() > CONFIG_BYTES as u64
    {
        return Err(config_error());
    }
    let config = Kubeconfig::read_from(path).map_err(|_| config_error())?;
    let config = timeout(
        CONNECT,
        Config::from_custom_kubeconfig(config, &KubeConfigOptions::default()),
    )
    .await
    .map_err(|_| config_error())?
    .map_err(|_| config_error())?;
    if config.accept_invalid_certs || config.cluster_url.scheme_str() != Some("https") {
        return Err(invalid("Kubernetes requires verified API server TLS"));
    }
    Ok(config)
}

fn json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, ApiError> {
    serde_json::from_slice(&bounded(path, CONFIG_BYTES)?).map_err(|_| config_error())
}

fn bounded(path: &Path, limit: usize) -> Result<Vec<u8>, ApiError> {
    if !path.is_absolute() {
        return Err(config_error());
    }
    let file = std::fs::File::open(path).map_err(|_| config_error())?;
    if !file.metadata().map_err(|_| config_error())?.is_file() {
        return Err(config_error());
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| config_error())?;
    if bytes.len() > limit {
        return Err(config_error());
    }
    Ok(bytes)
}

fn config_error() -> ApiError {
    invalid("invalid trusted Kubernetes profile file or identity")
}

fn journal_unavailable() -> ApiError {
    ApiError::new(
        ErrorCode::BackendUnavailable,
        "Kubernetes allocation journal could not be verified",
    )
}
