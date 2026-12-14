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
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions, PgSslMode},
};
use zeroize::Zeroizing;

use super::*;
use crate::{ControlReservations, NodeRoute, Reconciler, Scope};

pub(super) const CONFIG_BYTES: usize = 512 * 1024;
pub(super) const PRIVATE_KEY_BYTES: usize = 64 * 1024;
const URL_BYTES: usize = 8 * 1024;
const CONNECT: Duration = Duration::from_secs(10);

/// Select the disjoint Firecracker schema before opening any backend.
pub fn kubernetes_config_uses_firecracker(path: &Path) -> Result<bool, ApiError> {
    #[derive(Deserialize)]
    struct Selection {
        isolation: Option<String>,
    }
    Ok(json::<Selection>(path)?.isolation.as_deref() == Some("firecracker"))
}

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
    #[serde(default = "default_isolation")]
    isolation: AllocationIsolation,
    pod_pid_limit: Option<u32>,
    nvidia_acceptance_node: Option<String>,
    #[serde(default)]
    managed_volumes: Option<ManagedVolumesConfig>,
}

fn default_isolation() -> AllocationIsolation {
    AllocationIsolation::Gvisor
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ManagedVolumesConfig {
    writer_kubeconfig: PathBuf,
    limits: ManagedVolumeLimits,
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
        validate_nvidia_acceptance_node(
            &scope,
            config.isolation,
            config.nvidia_acceptance_node.as_deref(),
        )?;
        let (image, pid_limit) = match config.isolation {
            AllocationIsolation::Gvisor => match (
                scope.gvisor_loopback.as_ref(),
                scope.agent_image.as_ref(),
                config.pod_pid_limit,
            ) {
                (Some(_), Some(image), Some(limit)) => (image.clone(), limit),
                _ => {
                    return Err(invalid(
                        "Kubernetes gVisor requires a guarded class, pinned agent and podPidLimit",
                    ));
                }
            },
            AllocationIsolation::Kata => {
                if !cfg!(target_arch = "x86_64")
                    || config.pod_pid_limit.is_some()
                    || config.managed_volumes.is_some()
                {
                    return Err(invalid(
                        "Kubernetes Kata requires Linux x86-64 and its guest task configuration",
                    ));
                }
                let agent = scope
                    .kata_detached
                    .as_ref()
                    .and_then(|kata| kata.agent.as_ref())
                    .ok_or_else(|| {
                        invalid("Kubernetes Kata requires the guarded class and pinned supervisor")
                    })?;
                (agent.image.clone(), agent.guest_task_limit)
            }
        };
        let (writer, reader) = tokio::try_join!(
            kubeconfig(&config.writer_kubeconfig),
            kubeconfig(&config.reader_kubeconfig),
        )?;
        if writer.cluster_url != reader.cluster_url {
            return Err(invalid(
                "Kubernetes writer and node reader must use the same API server",
            ));
        }
        let routes: Vec<NodeRoute> = json(&config.routes)?;
        if config
            .nvidia_acceptance_node
            .as_ref()
            .is_some_and(|node| !routes.iter().any(|route| &route.node == node))
        {
            return Err(invalid(
                "NVIDIA acceptance node requires a configured authenticated node route",
            ));
        }
        let key = Zeroizing::new(bounded(&config.key, PRIVATE_KEY_BYTES)?);
        let router = NodeRouter::new(
            Reconciler::new(reader, scope.clone()).map_err(|_| config_error())?,
            routes,
            &bounded(&config.node_ca, CONFIG_BYTES)?,
            &bounded(&config.certificate, CONFIG_BYTES)?,
            &key,
        )
        .map_err(|_| config_error())?;
        let pool = connect_journal(&config.journal_url_file).await?;
        let volumes = if let Some(storage) = config.managed_volumes {
            let storage_scope = scope.managed_volumes.clone().ok_or_else(|| {
                invalid("Kubernetes volume writer requires a pinned volume scope")
            })?;
            if storage.writer_kubeconfig == config.writer_kubeconfig
                || storage.writer_kubeconfig == config.reader_kubeconfig
            {
                return Err(invalid(
                    "Kubernetes volume writer requires a dedicated kubeconfig",
                ));
            }
            let volume_writer = kubeconfig(&storage.writer_kubeconfig).await?;
            if volume_writer.cluster_url != writer.cluster_url {
                return Err(invalid(
                    "Kubernetes volume writer must use the original API server",
                ));
            }
            let provider =
                crate::DurableKubeVolumes::new(pool.clone(), volume_writer, storage_scope)
                    .await
                    .map_err(|_| {
                        ApiError::new(
                            ErrorCode::BackendUnavailable,
                            "Kubernetes managed volume journal or scope could not be verified",
                        )
                    })?;
            Some(volumes::VolumeAccess::new(provider, storage.limits)?)
        } else {
            None
        };
        let control = ControlReservations::new(writer, scope).map_err(|_| config_error())?;
        let journal = DurableReservations::new(pool, control)
            .await
            .map_err(|_| journal_unavailable())?;
        let other = match config.isolation {
            AllocationIsolation::Gvisor => AllocationIsolation::Kata,
            AllocationIsolation::Kata => AllocationIsolation::Gvisor,
        };
        for generation in [PUBLIC_GENERATION, PROBE_GENERATION] {
            if !journal
                .pending_supervised(generation, false, other)
                .await
                .map_err(journal_error)?
                .is_empty()
            {
                return Err(invalid(
                    "Kubernetes journal still owns allocations for a different isolation profile",
                ));
            }
        }
        Self::new(
            journal,
            router,
            config.isolation,
            image,
            pid_limit,
            volumes,
            config.nvidia_acceptance_node,
        )
    }
}

fn validate_nvidia_acceptance_node(
    scope: &Scope,
    isolation: AllocationIsolation,
    node: Option<&str>,
) -> Result<(), ApiError> {
    if node.is_some_and(|node| {
        !cfg!(target_arch = "x86_64")
            || isolation != AllocationIsolation::Gvisor
            || scope.gvisor_nvidia.is_none()
            || !crate::reservation::dns_name(node)
    }) {
        return Err(invalid(
            "NVIDIA acceptance requires an exact Linux x86-64 node and its guarded gVisor scope",
        ));
    }
    Ok(())
}

#[cfg(all(test, target_arch = "x86_64"))]
mod nvidia_tests {
    use super::*;

    #[test]
    fn opt_in_requires_a_scoped_gvisor_node() {
        let mut scope = Scope {
            namespace: "gpu-test".into(),
            namespace_uid: Uuid::new_v4().to_string(),
            installation_id: Uuid::new_v4(),
            runtime_classes: [("gvisor".into(), Uuid::new_v4().to_string())].into(),
            gvisor_loopback: None,
            gvisor_nvidia: None,
            kata_detached: None,
            environments: Default::default(),
            agent_image: None,
            managed_volumes: None,
        };
        assert!(validate_nvidia_acceptance_node(&scope, AllocationIsolation::Gvisor, None).is_ok());
        assert!(
            validate_nvidia_acceptance_node(&scope, AllocationIsolation::Gvisor, Some("gpu-1"))
                .is_err()
        );
        scope.gvisor_nvidia = Some(crate::GvisorNvidia { max_devices: 2 });
        assert!(
            validate_nvidia_acceptance_node(&scope, AllocationIsolation::Gvisor, Some("gpu-1"))
                .is_ok()
        );
        assert!(
            validate_nvidia_acceptance_node(&scope, AllocationIsolation::Gvisor, Some("*"))
                .is_err()
        );
        assert!(
            validate_nvidia_acceptance_node(&scope, AllocationIsolation::Kata, Some("gpu-1"))
                .is_err()
        );
    }
}

pub(super) async fn connect_journal(path: &Path) -> Result<PgPool, ApiError> {
    let options = Zeroizing::new(bounded(path, URL_BYTES)?);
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
    timeout(
        CONNECT,
        PgPoolOptions::new()
            .max_connections(8)
            .acquire_timeout(CONNECT)
            .connect_with(options),
    )
    .await
    .map_err(|_| journal_unavailable())?
    .map_err(|_| journal_unavailable())
}

pub(crate) async fn kubeconfig(path: &Path) -> Result<Config, ApiError> {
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

pub(crate) fn json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, ApiError> {
    serde_json::from_slice(&bounded(path, CONFIG_BYTES)?).map_err(|_| config_error())
}

pub(super) fn bounded(path: &Path, limit: usize) -> Result<Vec<u8>, ApiError> {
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

pub(super) fn config_error() -> ApiError {
    invalid("invalid trusted Kubernetes profile file or identity")
}

pub(super) fn journal_unavailable() -> ApiError {
    ApiError::new(
        ErrorCode::BackendUnavailable,
        "Kubernetes allocation journal could not be verified",
    )
}
