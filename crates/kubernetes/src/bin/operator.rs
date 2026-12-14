use std::{error::Error, fs, path::PathBuf};

use clap::{Parser, Subcommand, ValueEnum};
use goldenhoop_kubernetes::{
    KubernetesVolumeScope, NodeVmScope, Scope, allocation_crd, control_admission, control_rbac,
    firecracker_installation_manifests, kata_detached_cni, node_reader_rbac, operator_admission,
    operator_network_policy, operator_rbac, pod_installation_manifests, run_operator,
    verify_nvidia_admission, volume_admission, volume_writer_rbac,
};
use kube::{
    Client, Config,
    config::{KubeConfigOptions, Kubeconfig},
};

#[derive(Parser)]
#[command(name = "goldenhoop-kube-operator", version)]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, ValueEnum)]
enum InstallationProfile {
    Pod,
    Firecracker,
}

#[derive(Subcommand)]
enum Command {
    /// Print the PodAllocation CRD for an administrator to install.
    Crd,
    /// Verify the live workload scope, then emit its administrative manifests.
    InstallationManifests {
        #[arg(long, value_enum)]
        profile: InstallationProfile,
        #[arg(long)]
        scope: PathBuf,
        #[arg(long)]
        kubeconfig: PathBuf,
        #[arg(long)]
        context: String,
    },
    /// Print the service account and permissions for one installation.
    Rbac {
        #[arg(long)]
        scope: PathBuf,
    },
    /// Print the read-only Kubernetes permissions for a trusted node executor.
    NodeReaderRbac {
        #[arg(long)]
        scope: PathBuf,
    },
    /// Print the admission guard for control allocation submissions and receipts.
    ControlAdmission {
        #[arg(long)]
        scope: PathBuf,
    },
    /// Print the control-plane writer's scoped permissions.
    ControlRbac {
        #[arg(long)]
        scope: PathBuf,
    },
    /// Print the storage writer's scoped permissions.
    VolumeWriterRbac {
        #[arg(long)]
        scope: PathBuf,
    },
    /// Print the admission guards for managed PVC identities and holds.
    VolumeAdmission {
        #[arg(long)]
        scope: PathBuf,
    },
    /// Print the admission policy protecting the reservation scheduling gate.
    Admission {
        #[arg(long)]
        scope: PathBuf,
    },
    /// Check the installed NVIDIA writer and operator policies with server dry-runs.
    VerifyNvidiaAdmission {
        #[arg(long)]
        scope: PathBuf,
        #[arg(long)]
        writer_kubeconfig: PathBuf,
        #[arg(long)]
        operator_kubeconfig: PathBuf,
        #[arg(long)]
        writer_context: Option<String>,
        #[arg(long)]
        operator_context: Option<String>,
    },
    /// Print the dedicated workload namespace's default-deny NetworkPolicy.
    NetworkPolicy {
        #[arg(long)]
        scope: PathBuf,
    },
    /// Print the disconnected Kata CNI conflist for an administrator to install.
    KataDetachedCni {
        #[arg(long)]
        subnet: String,
    },
    /// Watch reservations and reconcile the original gated Pod.
    Run {
        #[arg(long)]
        scope: PathBuf,
        /// Optional explicit kubeconfig; otherwise use an in-cluster identity.
        #[arg(long)]
        kubeconfig: Option<PathBuf>,
        /// Trusted mTLS configuration for confirming original Pod exits (Linux).
        #[arg(long)]
        exit_routes: Option<PathBuf>,
    },
}

#[cfg(target_os = "linux")]
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExitRoutes {
    routes: Vec<goldenhoop_kubernetes::NodeRoute>,
    node_ca: PathBuf,
    certificate: PathBuf,
    key: PathBuf,
}

async fn explicit_config(path: PathBuf, context: Option<String>) -> Result<Config, Box<dyn Error>> {
    Ok(Config::from_custom_kubeconfig(
        Kubeconfig::read_from(path)?,
        &KubeConfigOptions {
            context,
            ..KubeConfigOptions::default()
        },
    )
    .await?)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    // A multi-package build can enable both rustls providers. Choose the
    // Kubernetes provider before commands that construct their own client.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    match Args::parse().command {
        Command::Crd => {
            println!("{}", serde_json::to_string_pretty(&allocation_crd())?);
        }
        Command::InstallationManifests {
            profile,
            scope,
            kubeconfig,
            context,
        } => {
            let config = explicit_config(kubeconfig, Some(context)).await?;
            if config.cluster_url.scheme_str() != Some("https") || config.accept_invalid_certs {
                return Err(
                    "installation requires a certificate-verified Kubernetes context".into(),
                );
            }
            let client = Client::try_from(config)?;
            let source = fs::read(scope)?;
            let resources = match profile {
                InstallationProfile::Pod => {
                    pod_installation_manifests(&client, &serde_json::from_slice::<Scope>(&source)?)
                        .await?
                }
                InstallationProfile::Firecracker => {
                    firecracker_installation_manifests(
                        &client,
                        &serde_json::from_slice::<NodeVmScope>(&source)?,
                    )
                    .await?
                }
            };
            println!("{}", serde_json::to_string_pretty(&resources)?);
        }
        Command::Rbac { scope } => {
            let scope: Scope = serde_json::from_slice(&fs::read(scope)?)?;
            println!("{}", serde_json::to_string_pretty(&operator_rbac(&scope)?)?);
        }
        Command::NodeReaderRbac { scope } => {
            let scope: Scope = serde_json::from_slice(&fs::read(scope)?)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&node_reader_rbac(&scope)?)?
            );
        }
        Command::ControlAdmission { scope } => {
            let scope: Scope = serde_json::from_slice(&fs::read(scope)?)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&control_admission(&scope)?)?
            );
        }
        Command::ControlRbac { scope } => {
            let scope: Scope = serde_json::from_slice(&fs::read(scope)?)?;
            println!("{}", serde_json::to_string_pretty(&control_rbac(&scope)?)?);
        }
        Command::VerifyNvidiaAdmission {
            scope,
            writer_kubeconfig,
            operator_kubeconfig,
            writer_context,
            operator_context,
        } => {
            let scope = serde_json::from_slice::<Scope>(&fs::read(scope)?)?;
            let writer = explicit_config(writer_kubeconfig, writer_context).await?;
            let operator = explicit_config(operator_kubeconfig, operator_context).await?;
            let receipt = Box::pin(verify_nvidia_admission(scope, writer, operator)).await?;
            println!("{}", serde_json::to_string_pretty(&receipt)?);
        }
        Command::VolumeWriterRbac { scope } => {
            let scope: KubernetesVolumeScope = serde_json::from_slice(&fs::read(scope)?)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&volume_writer_rbac(&scope)?)?
            );
        }
        Command::VolumeAdmission { scope } => {
            let scope: KubernetesVolumeScope = serde_json::from_slice(&fs::read(scope)?)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&volume_admission(&scope)?)?
            );
        }
        Command::Admission { scope } => {
            let scope: Scope = serde_json::from_slice(&fs::read(scope)?)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&operator_admission(&scope)?)?
            );
        }
        Command::NetworkPolicy { scope } => {
            let scope: Scope = serde_json::from_slice(&fs::read(scope)?)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&operator_network_policy(&scope)?)?
            );
        }
        Command::KataDetachedCni { subnet } => {
            println!(
                "{}",
                serde_json::to_string_pretty(&kata_detached_cni(&subnet)?)?
            );
        }
        Command::Run {
            scope,
            kubeconfig,
            exit_routes,
        } => {
            let scope: Scope = serde_json::from_slice(&fs::read(scope)?)?;
            let config = match kubeconfig {
                Some(path) => {
                    Config::from_custom_kubeconfig(
                        Kubeconfig::read_from(path)?,
                        &KubeConfigOptions::default(),
                    )
                    .await?
                }
                None => Config::incluster()?,
            };
            #[cfg(unix)]
            let mut term =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
            let shutdown = async move {
                #[cfg(unix)]
                tokio::select! {
                    _ = term.recv() => {}
                    result = tokio::signal::ctrl_c() => {
                        if let Err(error) = result {
                            eprintln!("cannot receive operator interrupt: {error}");
                        }
                    }
                }
                #[cfg(not(unix))]
                if let Err(error) = tokio::signal::ctrl_c().await {
                    eprintln!("cannot receive operator interrupt: {error}");
                }
            };
            if let Some(path) = exit_routes {
                #[cfg(target_os = "linux")]
                {
                    use goldenhoop_kubernetes::{
                        NodeRouter, Reconciler, run_operator_with_node_router,
                    };
                    let routes: ExitRoutes = serde_json::from_slice(&fs::read(path)?)?;
                    let key = zeroize::Zeroizing::new(fs::read(routes.key)?);
                    let router = NodeRouter::new(
                        Reconciler::new(config.clone(), scope.clone())?,
                        routes.routes,
                        &fs::read(routes.node_ca)?,
                        &fs::read(routes.certificate)?,
                        &key,
                    )?;
                    drop(key);
                    run_operator_with_node_router(config, scope, router, shutdown).await?;
                }
                #[cfg(not(target_os = "linux"))]
                {
                    let _ = path;
                    return Err(
                        "native Kubernetes exit confirmation requires a Linux operator".into(),
                    );
                }
            } else {
                run_operator(config, scope, shutdown).await?;
            }
        }
    }
    Ok(())
}
