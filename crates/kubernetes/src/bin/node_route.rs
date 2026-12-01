#[cfg(target_os = "linux")]
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::{fs, io::Read, net::SocketAddr, path::PathBuf};

    use clap::{Parser, Subcommand};
    use goldenhoop_kubernetes::{
        NodeCommand, NodeRoute, NodeRouter, NodeWorker, Reconciler, Scope,
    };
    use goldenhoop_protocol::AGENT_RPC_FRAME_LIMIT;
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
    #[command(about = "Private mutually authenticated requests on a guarded Kubernetes node")]
    struct Args {
        #[arg(long)]
        scope: PathBuf,
        /// Explicit read-only Kubernetes identity; otherwise use in-cluster credentials.
        #[arg(long)]
        kubeconfig: Option<PathBuf>,
        #[command(subcommand)]
        action: Action,
    }

    #[derive(clap::Args)]
    struct WorkloadRoute {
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
    }

    impl WorkloadRoute {
        fn router(&self, reader: Reconciler) -> Result<NodeRouter, Box<dyn std::error::Error>> {
            let routes: Vec<NodeRoute> = serde_json::from_slice(&fs::read(&self.routes)?)?;
            let key = zeroize::Zeroizing::new(fs::read(&self.key)?);
            Ok(NodeRouter::new(
                reader,
                routes,
                &fs::read(&self.node_ca)?,
                &fs::read(&self.certificate)?,
                &key,
            )?)
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[derive(clap::Args)]
    struct KataRoute {
        #[arg(long)]
        node: String,
        #[arg(long)]
        pod: String,
        #[arg(long)]
        pod_uid: Uuid,
        #[arg(long)]
        runtime_class: String,
        #[arg(long)]
        qemu_binary: PathBuf,
        #[arg(long)]
        shim_binary: PathBuf,
        #[arg(long, default_value = "/run/containerd/containerd.sock")]
        cri_socket: PathBuf,
    }

    #[cfg(target_arch = "x86_64")]
    impl KataRoute {
        fn into_target(self) -> (PathBuf, goldenhoop_kubernetes::KataQemuWorkload) {
            (
                self.cri_socket,
                goldenhoop_kubernetes::KataQemuWorkload {
                    node: self.node,
                    pod: self.pod,
                    pod_uid: self.pod_uid,
                    runtime_class: self.runtime_class,
                    qemu_binary: self.qemu_binary,
                    shim_binary: self.shim_binary,
                },
            )
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[derive(clap::Args)]
    struct KataStartupRoute {
        #[command(flatten)]
        route: KataRoute,
        /// The approved init image digest from trusted installation configuration.
        #[arg(long)]
        guard_image: String,
        /// Administrator-pinned path of the Kata guest's read-only root image on this node.
        #[arg(long)]
        guest_image: PathBuf,
    }

    #[cfg(target_arch = "x86_64")]
    fn kata_witness() -> Result<goldenhoop_kubernetes::KataVmWitness, Box<dyn std::error::Error>> {
        const LIMIT: usize = 4096;
        let mut bytes = Vec::new();
        std::io::stdin()
            .lock()
            .take((LIMIT + 1) as u64)
            .read_to_end(&mut bytes)?;
        if bytes.len() > LIMIT {
            return Err("Kata startup witness exceeds the supported size".into());
        }
        Ok(serde_json::from_slice(&bytes)?)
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
            #[cfg(target_arch = "x86_64")]
            /// Trusted local QEMU, Kata shim and guest root image paths.
            #[arg(long)]
            kata_config: Option<PathBuf>,
        },
        /// Locate the original released Pod and call its registered node.
        Exec {
            #[command(flatten)]
            route: WorkloadRoute,
            #[arg(long, default_value_t = 10)]
            timeout_seconds: u32,
            #[arg(last = true, required = true)]
            argv: Vec<String>,
        },
        /// Read CRI inventory for the original Pod, including a retained API receipt.
        Observe(WorkloadRoute),
        #[cfg(target_arch = "x86_64")]
        /// Read the original Kata QEMU VM evidence on this trusted node.
        ObserveKata(KataRoute),
        #[cfg(target_arch = "x86_64")]
        /// Read the original paused VM and print its startup witness.
        PrepareKataStart(KataStartupRoute),
        #[cfg(target_arch = "x86_64")]
        /// Authorize only the same paused VM, using its trusted witness from stdin.
        AuthorizeKataStart(KataStartupRoute),
        #[cfg(target_arch = "x86_64")]
        /// Verify deletion on this node, using the original trusted witness from stdin.
        ConfirmKataCollection(KataRoute),
        /// Send one typed agent RPC supplied on stdin to its original Pod.
        AgentRpc {
            #[command(flatten)]
            route: WorkloadRoute,
            #[cfg(target_arch = "x86_64")]
            /// Require the released Kata VM and its registered node.
            #[arg(long)]
            kata: bool,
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
            #[cfg(target_arch = "x86_64")]
            kata_config,
        } => {
            let worker = NodeWorker::new(reader, node, cri_socket, &controller_certificate_sha256)?;
            #[cfg(target_arch = "x86_64")]
            let worker = match kata_config {
                Some(path) => worker.with_kata(serde_json::from_slice(&fs::read(path)?)?)?,
                None => worker,
            };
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
            route,
            timeout_seconds,
            argv,
        } => {
            let exit = route
                .router(reader)?
                .execute(NodeCommand {
                    allocation: route.allocation,
                    pod_uid: route.pod_uid,
                    argv,
                    timeout_seconds,
                })
                .await?;
            println!("{}", serde_json::to_string(&exit)?);
        }
        Action::Observe(route) => {
            let inventory = route
                .router(reader)?
                .observe(&route.allocation, route.pod_uid)
                .await?;
            println!("{}", serde_json::to_string(&inventory)?);
        }
        #[cfg(target_arch = "x86_64")]
        Action::ObserveKata(route) => {
            let (cri_socket, target) = route.into_target();
            let observed =
                goldenhoop_kubernetes::observe_kata_on_node(&reader, &cri_socket, target).await?;
            println!("{}", serde_json::to_string(&observed)?);
        }
        #[cfg(target_arch = "x86_64")]
        Action::PrepareKataStart(KataStartupRoute {
            route,
            guard_image,
            guest_image,
        }) => {
            let (cri_socket, target) = route.into_target();
            let prepared = goldenhoop_kubernetes::prepare_kata_start_on_node(
                &reader,
                &cri_socket,
                target,
                &guard_image,
                &guest_image,
            )
            .await?;
            println!("{}", serde_json::to_string(&prepared)?);
        }
        #[cfg(target_arch = "x86_64")]
        Action::AuthorizeKataStart(KataStartupRoute {
            route,
            guard_image,
            guest_image,
        }) => {
            let (cri_socket, target) = route.into_target();
            let witness = kata_witness()?;
            let authorized = goldenhoop_kubernetes::authorize_kata_start_on_node(
                &reader,
                &cri_socket,
                target,
                &guard_image,
                &guest_image,
                &witness,
            )
            .await?;
            println!("{}", serde_json::to_string(&authorized)?);
        }
        #[cfg(target_arch = "x86_64")]
        Action::ConfirmKataCollection(route) => {
            let (cri_socket, target) = route.into_target();
            let witness = kata_witness()?;
            let collected = goldenhoop_kubernetes::confirm_kata_collection_on_node(
                &reader,
                &cri_socket,
                target,
                &witness,
            )
            .await?;
            println!("{}", serde_json::to_string(&collected)?);
        }
        Action::AgentRpc {
            route,
            #[cfg(target_arch = "x86_64")]
            kata,
        } => {
            let mut bytes = Vec::new();
            std::io::stdin()
                .lock()
                .take(AGENT_RPC_FRAME_LIMIT as u64)
                .read_to_end(&mut bytes)?;
            if bytes.len() >= AGENT_RPC_FRAME_LIMIT {
                return Err("agent request exceeds supported size".into());
            }
            let request = serde_json::from_slice(&bytes)?;
            let router = route.router(reader)?;
            let normal = || router.agent_rpc(&route.allocation, route.pod_uid, &request);
            #[cfg(target_arch = "x86_64")]
            let reply = if kata {
                router
                    .kata_agent_rpc(&route.allocation, route.pod_uid, &request)
                    .await?
            } else {
                normal().await?
            };
            #[cfg(not(target_arch = "x86_64"))]
            let reply = normal().await?;
            println!("{}", serde_json::to_string(&reply)?);
        }
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("GoldenHoop private Kubernetes node routing requires Linux");
    std::process::ExitCode::from(2)
}
