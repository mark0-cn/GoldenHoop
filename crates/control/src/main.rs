use std::{net::SocketAddr, path::PathBuf};

use clap::{Parser, Subcommand};
use goldenhoop_artifacts::{BlobStore, S3Config};
use goldenhoop_control::{
    api,
    http::BearerAuth,
    worker::{CredentialSetup, NetworkOptions, NetworkSetup, RuntimeSetup, Worker},
};
use std::io::Read;

mod metadata;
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
#[derive(clap::Args)]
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
        #[arg(long, default_value = "127.0.0.1:8080")]
        bind: SocketAddr,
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
        Role::Api {
            bind,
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
            let router = api::router_with_vault(store.clone(), &token, vault)?;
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
            if metadata.is_postgres() && native {
                return Err("local Firecracker image coordination requires SQLite metadata".into());
            }
            let (store, lock) = metadata.open_worker().await?;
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
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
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
            readiness.publish()?;
            let (shutdown, receive) = tokio::sync::watch::channel(false);
            let reconcile = tokio::spawn(worker.clone().run(receive.clone()));
            let heartbeat = tokio::spawn(worker.clone().heartbeat(receive.clone()));
            let sweep = tokio::spawn(worker.clone().sweep_artifacts(receive.clone()));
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
            let _ = tokio::join!(reconcile, heartbeat, expire, sweep);
            store.close().await;
            result?;
            drop(lock);
        }
    }
    Ok(())
}
