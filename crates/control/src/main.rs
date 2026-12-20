use std::{net::SocketAddr, path::PathBuf};

use clap::{Parser, Subcommand};
use goldenhoop_artifacts::{BlobStore, S3Config};
use goldenhoop_control::{
    api,
    http::BearerAuth,
    worker::{CredentialSetup, NetworkOptions, NetworkSetup, RuntimeSetup, Worker},
};
use std::io::Read;

#[cfg(target_os = "linux")]
mod disk_copy;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod gateway;
mod metadata;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod plane;
mod service;
#[cfg(target_os = "linux")]
mod upgrade;
use metadata::{Metadata, MetadataOptions};

#[derive(Clone, clap::ValueEnum)]
enum RuntimeSelection {
    Docker,
    Firecracker,
    Both,
    Kubernetes,
}

#[derive(Clone, clap::ValueEnum)]
enum ArtifactBackend {
    Local,
    S3,
}
#[derive(Clone, clap::Args)]
struct ArtifactOptions {
    #[arg(
        long,
        env = "GOLDENHOOP_ARTIFACT_BACKEND",
        value_enum,
        default_value = "local"
    )]
    artifact_backend: ArtifactBackend,
    #[arg(long, env = "GOLDENHOOP_ARTIFACT_ROOT")]
    artifact_root: Option<PathBuf>,
    #[arg(long, env = "GOLDENHOOP_ARTIFACT_ENDPOINT")]
    artifact_endpoint: Option<String>,
    #[arg(long, env = "GOLDENHOOP_ARTIFACT_BUCKET")]
    artifact_bucket: Option<String>,
    #[arg(long, env = "GOLDENHOOP_ARTIFACT_REGION", default_value = "us-east-1")]
    artifact_region: String,
}
impl ArtifactOptions {
    fn connect(
        self,
        metadata: &Metadata,
        installation: uuid::Uuid,
    ) -> Result<BlobStore, Box<dyn std::error::Error>> {
        Ok(match self.artifact_backend {
            ArtifactBackend::Local => {
                let database = metadata
                    .sqlite_path()
                    .ok_or("PostgreSQL workers require --artifact-backend s3")?;
                if self.artifact_endpoint.is_some() || self.artifact_bucket.is_some() {
                    return Err("S3 options require --artifact-backend s3".into());
                }
                let root = self.artifact_root.unwrap_or_else(|| {
                    database
                        .parent()
                        .unwrap_or_else(|| std::path::Path::new("."))
                        .join("artifacts")
                });
                BlobStore::local(&root, installation)?
            }
            ArtifactBackend::S3 => {
                if self.artifact_root.is_some() {
                    return Err("--artifact-root cannot be used with S3".into());
                }
                BlobStore::s3(
                    S3Config {
                        endpoint: self
                            .artifact_endpoint
                            .ok_or("S3 artifact endpoint is required")?,
                        bucket: self
                            .artifact_bucket
                            .ok_or("S3 artifact bucket is required")?,
                        region: self.artifact_region,
                        access_key_id: std::env::var("GOLDENHOOP_ARTIFACT_ACCESS_KEY")
                            .map_err(|_| "GOLDENHOOP_ARTIFACT_ACCESS_KEY is required")?,
                        secret_access_key: std::env::var("GOLDENHOOP_ARTIFACT_SECRET_KEY")
                            .map_err(|_| "GOLDENHOOP_ARTIFACT_SECRET_KEY is required")?,
                        session_token: std::env::var("GOLDENHOOP_ARTIFACT_SESSION_TOKEN").ok(),
                    },
                    installation,
                )?
            }
        })
    }
}

#[derive(Parser)]
#[command(
    name = "goldenhoopd",
    version,
    about = "GoldenHoop control API and separately supervised worker"
)]
struct Args {
    #[command(flatten)]
    metadata: MetadataOptions,
    #[arg(long, global = true, env = "GOLDENHOOP_CREDENTIAL_KEY_FILE")]
    credential_key_file: Option<PathBuf>,
    /// Tell the Linux systemd manager when the configured service is ready.
    #[arg(long, global = true)]
    systemd_notify: bool,
    #[command(subcommand)]
    command: Role,
}
#[derive(Subcommand)]
enum Role {
    /// Copy an offline system volume inside an isolated, single-use storage Pod.
    #[cfg(target_os = "linux")]
    #[command(hide = true)]
    CopySystemDisk {
        original_bytes: u64,
    },
    /// Serve the browser console over HTTPS for explicitly selected local services.
    #[cfg(target_os = "linux")]
    ConsoleGateway {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        certificate: PathBuf,
        #[arg(long)]
        key_file: PathBuf,
        /// Validate the configuration and certificate without opening a socket.
        #[arg(long)]
        check: bool,
    },
    /// Route trusted, single-team SDK requests to independent worker installations.
    Fleet {
        #[arg(long, default_value = "127.0.0.1:8080")]
        bind: SocketAddr,
        /// Private JSON inventory of worker installations.
        #[arg(long)]
        workers: PathBuf,
        #[arg(
            long,
            env = "GOLDENHOOP_API_TOKEN",
            hide_env_values = true,
            required_unless_present = "token_file",
            conflicts_with = "token_file"
        )]
        token: Option<String>,
        #[arg(long)]
        token_file: Option<PathBuf>,
    },
    VaultInit {
        path: PathBuf,
    },
    /// Verify an offline SQLite upgrade in a new private directory.
    #[cfg(target_os = "linux")]
    PrepareSqliteUpgrade {
        #[arg(long)]
        installation: uuid::Uuid,
        #[arg(long)]
        from_schema: u32,
        #[arg(long)]
        output: PathBuf,
    },
    Api {
        /// Single installation catalog for Kubernetes sandboxes and the desktop node.
        #[cfg(target_os = "linux")]
        #[arg(
            long,
            env = "GOLDENHOOP_CONTROL_CONFIG",
            requires = "desktop_assets",
            conflicts_with = "disable_desktop"
        )]
        control_config: Option<PathBuf>,
        /// Private, loopback-only desktop relay in a shared control pod.
        #[cfg(target_os = "linux")]
        #[arg(long, requires = "control_config", value_parser = clap::value_parser!(u16).range(1024..))]
        desktop_rpc_port: Option<u16>,
        #[arg(long, default_value = "127.0.0.1:8080")]
        bind: SocketAddr,
        /// Public browser origin trusted for desktop ticket exchange (HTTPS, or loopback HTTP).
        #[arg(long, env = "GOLDENHOOP_DESKTOP_ORIGIN")]
        desktop_origin: Option<String>,
        /// Verified noVNC bundle generated by scripts/install_desktop_viewer.py.
        #[arg(long, env = "GOLDENHOOP_DESKTOP_ASSETS", requires = "desktop_origin")]
        desktop_assets: Option<PathBuf>,
        /// Enable the local administrator desktop page for this installed root filesystem digest.
        #[arg(long, env = "GOLDENHOOP_DESKTOP_IMAGE", requires = "desktop_assets")]
        desktop_image: Option<String>,
        /// Run a command-only API; do not mount desktop SDK or browser endpoints.
        #[arg(long, conflicts_with_all = ["desktop_origin", "desktop_assets", "desktop_image"])]
        disable_desktop: bool,
        #[arg(
            long,
            env = "GOLDENHOOP_API_TOKEN",
            hide_env_values = true,
            required_unless_present_any = ["token_file", "systemd_credential"],
            conflicts_with_all = ["token_file", "systemd_credential"]
        )]
        token: Option<String>,
        /// Bootstrap bearer token from a private file owned by this process's user.
        #[arg(long, conflicts_with = "systemd_credential")]
        token_file: Option<PathBuf>,
        /// Named bootstrap token supplied in the unit's private credential mount.
        #[arg(long)]
        systemd_credential: Option<String>,
    },
    Worker {
        /// Join the shared Kubernetes control plane. The runtime fixes the worker role.
        #[arg(long, env = "GOLDENHOOP_SHARED_WORKER")]
        shared_worker: bool,
        /// Pin the local desktop worker RPC port when bridging a shared API pod.
        #[arg(long, requires = "shared_worker", value_parser = clap::value_parser!(u16).range(1024..))]
        desktop_rpc_port: Option<u16>,
        /// Wait for the current PostgreSQL worker to release its advisory lock.
        #[arg(long)]
        standby: bool,
        #[arg(long, value_enum, default_value = "docker")]
        runtime: RuntimeSelection,
        #[arg(long, env = "GOLDENHOOP_FIRECRACKER_CONFIG")]
        firecracker_config: Option<PathBuf>,
        #[arg(long, env = "GOLDENHOOP_KUBERNETES_CONFIG")]
        kubernetes_config: Option<PathBuf>,
        #[arg(
            long,
            env = "GOLDENHOOP_AGENT_IMAGE",
            default_value = "goldenhoop-agent:local"
        )]
        agent_image: String,
        #[arg(long, env = "GOLDENHOOP_KERNEL_PROBE_IMAGE")]
        kernel_probe_image: Option<String>,
        #[arg(long, env = "GOLDENHOOP_EGRESS_CONTROLLER_IMAGE")]
        egress_controller_image: Option<String>,
        #[arg(long, requires = "egress_controller_image")]
        network_config: Option<PathBuf>,
        #[arg(
            long,
            requires = "credential_key_file",
            env = "GOLDENHOOP_CREDENTIAL_CONFIG"
        )]
        credential_config: Option<PathBuf>,
        #[arg(long)]
        allow_runc_development: bool,
        #[command(flatten)]
        artifacts: Box<ArtifactOptions>,
    },
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    let metadata = args.metadata.select();
    match args.command {
        #[cfg(target_os = "linux")]
        Role::CopySystemDisk { original_bytes } => disk_copy::run(original_bytes)?,
        #[cfg(target_os = "linux")]
        Role::ConsoleGateway {
            config,
            certificate,
            key_file,
            check,
        } => {
            gateway::run(&config, &certificate, &key_file, check, &metadata).await?;
        }
        #[cfg(target_os = "linux")]
        Role::PrepareSqliteUpgrade {
            installation,
            from_schema,
            output,
        } => {
            if args.systemd_notify || args.credential_key_file.is_some() {
                return Err(
                    "offline preparation does not accept service or credential options".into(),
                );
            }
            let path = metadata
                .sqlite_path()
                .ok_or("SQLite metadata is required")?;
            let receipt = upgrade::prepare(path, &output, installation, from_schema).await?;
            println!("{}", serde_json::to_string(&receipt)?);
        }
        Role::VaultInit { path } => {
            if args.systemd_notify {
                return Err(
                    "systemd readiness is only available for API and worker services".into(),
                );
            }
            goldenhoop_credentials::VaultKey::create(&path)?;
        }
        Role::Fleet {
            bind,
            workers,
            token,
            token_file,
        } => {
            if !bind.ip().is_loopback() || args.credential_key_file.is_some() {
                return Err(
                    "fleet requires a loopback bind and its own private worker inventory".into(),
                );
            }
            let readiness = service::Readiness::open(args.systemd_notify)?;
            let token = service::bootstrap_token(token, token_file.as_deref(), None)?;
            let store = metadata.open_api().await?;
            let router = goldenhoop_control::fleet::router(store.clone(), &token, &workers).await?;
            drop(token);
            let listener = tokio::net::TcpListener::bind(bind).await?;
            readiness.publish()?;
            println!(
                "{}",
                serde_json::json!({"event":"fleet_started","address":listener.local_addr()?,"installation_id":store.installation_id()})
            );
            let result = axum::serve(listener, router)
                .with_graceful_shutdown(async {
                    let _ = tokio::signal::ctrl_c().await;
                })
                .await;
            store.close().await;
            result?;
        }
        Role::Api {
            #[cfg(target_os = "linux")]
            control_config,
            #[cfg(target_os = "linux")]
            desktop_rpc_port,
            bind,
            desktop_origin,
            desktop_assets,
            desktop_image,
            disable_desktop,
            token,
            token_file,
            systemd_credential,
        } => {
            if systemd_credential.is_some() && !args.systemd_notify {
                return Err("named systemd credentials require --systemd-notify".into());
            }
            let readiness = service::Readiness::open(args.systemd_notify)?;
            let token = service::bootstrap_token(
                token,
                token_file.as_deref(),
                systemd_credential.as_deref(),
            )?;
            BearerAuth::new(&token)?;
            if !bind.ip().is_loopback() {
                return Err(
                    "API must bind loopback; use a local TLS reverse proxy for remote clients"
                        .into(),
                );
            }
            let store = metadata.open_api().await?;
            let listener = tokio::net::TcpListener::bind(bind).await?;
            let vault = args
                .credential_key_file
                .as_deref()
                .map(goldenhoop_credentials::VaultKey::open)
                .transpose()?;
            if let Some(key) = &vault {
                store.verify_vault_key(key).await?;
            }
            let mut router = api::router_with_desktop_mode(
                store.clone(),
                &token,
                vault.clone(),
                desktop_origin.as_deref(),
                !disable_desktop,
            )?;
            if let Some(path) = desktop_assets {
                router = router.merge(api::desktop_asset_routes(&path)?);
            }
            if let Some(image) = desktop_image {
                router = router.merge(api::desktop_portal_routes(&image)?);
            }
            #[cfg(not(target_os = "linux"))]
            let desktop_rpc_port: Option<u16> = None;
            let local = std::env::var_os("GOLDENHOOP_POD_READY_DIR").map(|dir| {
                metadata::LocalWorker::new(store.clone(), PathBuf::from(dir), desktop_rpc_port)
            });
            #[cfg(target_os = "linux")]
            if let Some(path) = control_config {
                if !cfg!(feature = "kubernetes") || !metadata.is_postgres() {
                    return Err("shared control requires a Kubernetes build and PostgreSQL".into());
                }
                if local.is_some() != desktop_rpc_port.is_some() {
                    return Err("shared pods must pin a private desktop relay port; host deployments must omit it".into());
                }
                if let Some(owner) = &local {
                    // Only the elected pod may resume pending image imports.
                    owner.wait_for_shared_owner().await?;
                }
                router = plane::shared::router(
                    router,
                    store.clone(),
                    &token,
                    &path,
                    listener.local_addr()?.port(),
                    vault,
                )
                .await?;
            }
            if let Some(owner) = local {
                if !metadata.is_postgres() {
                    return Err("pod-local ownership requires PostgreSQL".into());
                }
                router = router.layer(axum::middleware::from_fn_with_state(
                    owner,
                    metadata::require_local_worker,
                ));
            }
            drop(token);
            readiness.publish()?;
            println!(
                "{}",
                serde_json::json!({"event":"api_started","address":listener.local_addr()?,"installation_id":store.installation_id(),"metadata_backend":metadata.name()})
            );
            let result = axum::serve(listener, router)
                .with_graceful_shutdown(async {
                    let _ = tokio::signal::ctrl_c().await;
                })
                .await;
            store.close().await;
            result?;
        }
        Role::Worker {
            shared_worker,
            desktop_rpc_port,
            standby,
            runtime,
            firecracker_config,
            kubernetes_config,
            agent_image,
            kernel_probe_image,
            egress_controller_image,
            network_config,
            credential_config,
            allow_runc_development,
            artifacts,
        } => {
            let readiness = service::Readiness::open(args.systemd_notify)?;
            let native = matches!(
                runtime,
                RuntimeSelection::Firecracker | RuntimeSelection::Both
            );
            if native != firecracker_config.is_some() {
                return Err("--runtime firecracker/both requires --firecracker-config; Docker mode does not use a native configuration".into());
            }
            if matches!(runtime, RuntimeSelection::Kubernetes) != kubernetes_config.is_some() {
                return Err("--runtime kubernetes requires --kubernetes-config; local runtimes do not use it".into());
            }
            if metadata.is_postgres() && !matches!(artifacts.artifact_backend, ArtifactBackend::S3)
            {
                return Err("PostgreSQL workers require --artifact-backend s3".into());
            }
            use goldenhoop_store::WorkerRole;
            let role=match (shared_worker, metadata.is_postgres(), &runtime) {
                (false,_,_)=>WorkerRole::Exclusive,
                (true,true,RuntimeSelection::Kubernetes)=>WorkerRole::Kubernetes,
                (true,true,RuntimeSelection::Firecracker) if cfg!(all(target_os="linux",target_arch="x86_64",feature="kubernetes")) && std::env::var_os("GOLDENHOOP_DESKTOP_PLACEMENT").is_some()=>WorkerRole::DesktopNode,
                _=>return Err("shared workers require PostgreSQL and either Kubernetes or a Kubernetes-scheduled Firecracker node".into()),
            };
            if desktop_rpc_port.is_some() && role != WorkerRole::DesktopNode {
                return Err(
                    "a fixed desktop RPC port requires the shared Firecracker node role".into(),
                );
            }
            if metadata.is_postgres() && native && role != WorkerRole::DesktopNode {
                return Err("local Firecracker image coordination requires SQLite metadata".into());
            }
            let local_owner = std::env::var_os("GOLDENHOOP_POD_READY_DIR").map(PathBuf::from);
            if (standby || local_owner.is_some())
                && (kubernetes_config.is_none() || !metadata.is_postgres())
            {
                return Err("standby requires Kubernetes and PostgreSQL".into());
            }
            if let Some(dir) = &local_owner {
                for name in ["active-worker", "standby-verified"] {
                    if let Err(error) = std::fs::remove_file(dir.join(name))
                        && error.kind() != std::io::ErrorKind::NotFound
                    {
                        return Err(error.into());
                    }
                }
            }
            if standby {
                let candidate = metadata.open_api().await?;
                let storage = (*artifacts)
                    .clone()
                    .connect(&metadata, candidate.installation_id())?;
                candidate.verify_artifact_backend(storage.binding()).await?;
                storage.ids().await?;
                let config = kubernetes_config
                    .as_deref()
                    .ok_or("missing Kubernetes configuration")?;
                Worker::verify_standby(config, candidate.installation_id()).await?;
                candidate.close().await;
            }
            let (store, lock) = metadata
                .open_worker_when_available(standby, role, local_owner.as_deref())
                .await?;
            let artifacts = (*artifacts).connect(&metadata, store.installation_id())?;
            let network_options = network_config
                .map(
                    |path| -> Result<NetworkOptions, Box<dyn std::error::Error>> {
                        let mut bytes = Vec::new();
                        std::fs::File::open(path)?
                            .take(64 * 1024 + 1)
                            .read_to_end(&mut bytes)?;
                        if bytes.len() > 64 * 1024 {
                            return Err("network config exceeds 64 KiB".into());
                        }
                        Ok(serde_json::from_slice(&bytes)?)
                    },
                )
                .transpose()?;
            let credentials = if let Some(path) = args.credential_key_file.as_deref() {
                let key = goldenhoop_credentials::VaultKey::open(path)?;
                let providers = if let Some(path) = credential_config {
                    let bytes = goldenhoop_credentials::read_private_config(&path)?;
                    serde_json::from_slice(&bytes)
                        .map_err(|_| "invalid private credential configuration")?
                } else {
                    Default::default()
                };
                Some(CredentialSetup::new(key, providers)?)
            } else {
                None
            };
            let listener = tokio::net::TcpListener::bind((
                std::net::Ipv4Addr::LOCALHOST,
                desktop_rpc_port.unwrap_or_default(),
            ))
            .await?;
            let worker = Worker::new(
                store.clone(),
                RuntimeSetup {
                    agent_image: matches!(
                        runtime,
                        RuntimeSelection::Docker | RuntimeSelection::Both
                    )
                    .then_some(agent_image),
                    kernel_probe_image,
                    allow_runc_development,
                    firecracker_config,
                    kubernetes_config,
                },
                format!("http://{}", listener.local_addr()?),
                artifacts,
                NetworkSetup {
                    controller_image: egress_controller_image,
                    options: network_options,
                    credentials,
                },
            )
            .await?;
            let router = worker.router()?;
            if let Some(dir) = &local_owner {
                store.check_worker_ownership().await?;
                let registration = store.worker().await?;
                if registration.id != worker.registration_id()
                    || !registration.profiles.iter().any(|profile| {
                        profile.availability == goldenhoop_protocol::Availability::Available
                            && profile
                                .capabilities
                                .contains(&goldenhoop_protocol::Capability::Artifacts)
                    })
                {
                    return Err("active worker failed its runtime or storage probe".into());
                }
                let temp = dir.join(format!("worker-{}", worker.registration_id()));
                std::fs::write(&temp, worker.registration_id().to_string())?;
                std::fs::rename(temp, dir.join("active-worker"))?;
            }
            readiness.publish()?;
            let (shutdown, receive) = tokio::sync::watch::channel(false);
            let reconcile = tokio::spawn(worker.clone().run(receive.clone()));
            let heartbeat = tokio::spawn(worker.clone().heartbeat(receive.clone()));
            let sweep = tokio::spawn(worker.clone().sweep_artifacts(receive.clone()));
            let desktops = tokio::spawn(worker.clone().sweep_desktops(receive.clone()));
            let desktop_network =
                tokio::spawn(worker.clone().serve_desktop_network(receive.clone()));
            let expire = tokio::spawn(worker.expire(receive));
            println!(
                "{}",
                serde_json::json!({"event":"worker_started","installation_id":store.installation_id(),"metadata_backend":metadata.name()})
            );
            let signal = shutdown.clone();
            let serving = axum::serve(listener, router).with_graceful_shutdown(async move {
                let _ = tokio::signal::ctrl_c().await;
                let _ = signal.send(true);
            });
            let result = if metadata.is_postgres() {
                tokio::select! {
                    result = serving => result,
                    error = metadata::wait_for_worker_session_loss(&store) => {
                        if error.code == goldenhoop_protocol::ErrorCode::Conflict {
                            eprintln!("PostgreSQL worker session lost; restart this worker");
                        } else {
                            eprintln!("PostgreSQL worker ownership unverified; restart this worker");
                        }
                        // Driver effects already sent to the runtime are reconciled
                        // by the next owner. Stop every local dispatch task now.
                        std::process::exit(1);
                    }
                }
            } else {
                serving.await
            };
            let _ = shutdown.send(true);
            if let Some(dir) = &local_owner {
                let _ = std::fs::remove_file(dir.join("active-worker"));
            }
            let _ = tokio::join!(
                reconcile,
                heartbeat,
                expire,
                sweep,
                desktops,
                desktop_network
            );
            store.close().await;
            result?;
            drop(lock);
        }
    }
    Ok(())
}
