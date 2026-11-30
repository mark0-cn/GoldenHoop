#[cfg(target_os = "linux")]
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::{fs, net::SocketAddr, path::PathBuf};

    use clap::{Parser, Subcommand};
    use goldenhoop_kubernetes::{
        NodeCommand, NodeRoute, NodeRouter, NodeWorker, Reconciler, Scope,
    };
    use kube::{
        Config,
        config::{KubeConfigOptions, Kubeconfig},
    };
    use tokio::{
        net::TcpListener,
        signal::unix::{SignalKind, signal},
    };
    use uuid::Uuid;

    #[derive(Parser)]
    #[command(about = "Private mutually authenticated execution on a guarded Kubernetes node")]
    struct Args {
        #[arg(long)]
        scope: PathBuf,
        /// Explicit read-only Kubernetes identity; otherwise use in-cluster credentials.
        #[arg(long)]
        kubeconfig: Option<PathBuf>,
        #[command(subcommand)]
        action: Action,
    }

    #[derive(Subcommand)]
    enum Action {
        /// Listen on a trusted node for authenticated control-plane requests.
        Serve {
            #[arg(long)]
            node: String,
            #[arg(long)]
            listen: SocketAddr,
            #[arg(long, default_value = "/run/containerd/containerd.sock")]
            cri_socket: PathBuf,
            #[arg(long)]
            controller_ca: PathBuf,
            /// SHA-256 of an authorized controller leaf certificate in DER form.
            #[arg(long, required = true)]
            controller_certificate_sha256: Vec<String>,
            #[arg(long)]
            certificate: PathBuf,
            #[arg(long)]
            key: PathBuf,
        },
        /// Locate the original released Pod and call its registered node.
        Exec {
            #[arg(long)]
            routes: PathBuf,
            #[arg(long)]
            node_ca: PathBuf,
            #[arg(long)]
            certificate: PathBuf,
            #[arg(long)]
            key: PathBuf,
            #[arg(long)]
            allocation: String,
            #[arg(long)]
            pod_uid: Uuid,
            #[arg(long, default_value_t = 10)]
            timeout_seconds: u32,
            #[arg(last = true, required = true)]
            argv: Vec<String>,
        },
    }

    let args = Args::parse();
    let scope: Scope = serde_json::from_slice(&fs::read(args.scope)?)?;
    let config = match args.kubeconfig {
        Some(path) => {
            Config::from_custom_kubeconfig(
                Kubeconfig::read_from(path)?,
                &KubeConfigOptions::default(),
            )
            .await?
        }
        None => Config::incluster()?,
    };
    let reader = Reconciler::new(config, scope)?;
    match args.action {
        Action::Serve {
            node,
            listen,
            cri_socket,
            controller_ca,
            controller_certificate_sha256,
            certificate,
            key,
        } => {
            let worker = NodeWorker::new(reader, node, cri_socket, &controller_certificate_sha256)?;
            let listener = TcpListener::bind(listen).await?;
            let mut terminate = signal(SignalKind::terminate())?;
            let key = zeroize::Zeroizing::new(fs::read(key)?);
            worker
                .serve(
                    listener,
                    &fs::read(controller_ca)?,
                    &fs::read(certificate)?,
                    &key,
                    async {
                        tokio::select! {
                            _ = terminate.recv() => {}
                            _ = tokio::signal::ctrl_c() => {}
                        }
                    },
                )
                .await?;
        }
        Action::Exec {
            routes,
            node_ca,
            certificate,
            key,
            allocation,
            pod_uid,
            timeout_seconds,
            argv,
        } => {
            let routes: Vec<NodeRoute> = serde_json::from_slice(&fs::read(routes)?)?;
            let key = zeroize::Zeroizing::new(fs::read(key)?);
            let router = NodeRouter::new(
                reader,
                routes,
                &fs::read(node_ca)?,
                &fs::read(certificate)?,
                &key,
            )?;
            drop(key);
            let exit = router
                .execute(NodeCommand {
                    allocation,
                    pod_uid,
                    argv,
                    timeout_seconds,
                })
                .await?;
            println!("{}", serde_json::to_string(&exit)?);
        }
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("GoldenHoop private Kubernetes node routing requires Linux");
    std::process::ExitCode::from(2)
}
