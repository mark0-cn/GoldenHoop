#[cfg(target_os = "linux")]
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::{
        fs,
        io::{self, Read},
        path::{Path, PathBuf},
    };

    use clap::Parser;
    use goldenhoop_kubernetes::{NodeCommand, Reconciler, Scope, execute_on_node};
    use kube::{
        Config,
        config::{KubeConfigOptions, Kubeconfig},
    };
    use uuid::Uuid;

    #[derive(Parser)]
    #[command(
        about = "Execute a bounded command in an original released GoldenHoop Pod on this Linux node"
    )]
    struct Args {
        /// Installation scope file, or - to read it from stdin.
        #[arg(long)]
        scope: PathBuf,
        /// Explicit read-only kubeconfig; otherwise use in-cluster credentials.
        #[arg(long)]
        kubeconfig: Option<PathBuf>,
        /// Administrator-configured identity of the current node.
        #[arg(long)]
        node: String,
        /// Local containerd CRI socket. Only accessible to the trusted node process.
        #[arg(long, default_value = "/run/containerd/containerd.sock")]
        cri_socket: PathBuf,
        #[arg(long)]
        allocation: String,
        #[arg(long)]
        pod_uid: Uuid,
        #[arg(long, default_value_t = 10)]
        timeout_seconds: u32,
        #[arg(last = true, required = true)]
        argv: Vec<String>,
    }

    let args = Args::parse();
    let scope = if args.scope == Path::new("-") {
        let mut bytes = Vec::new();
        io::stdin().lock().take(65537).read_to_end(&mut bytes)?;
        if bytes.len() > 65536 {
            return Err("scope input exceeds its limit".into());
        }
        bytes
    } else {
        fs::read(args.scope)?
    };
    let scope: Scope = serde_json::from_slice(&scope)?;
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
    let exit = execute_on_node(
        &reader,
        &args.node,
        &args.cri_socket,
        NodeCommand {
            allocation: args.allocation,
            pod_uid: args.pod_uid,
            argv: args.argv,
            timeout_seconds: args.timeout_seconds,
        },
    )
    .await?;
    println!("{}", serde_json::to_string(&exit)?);
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("GoldenHoop node execution requires Linux and a local containerd CRI endpoint");
    std::process::ExitCode::from(2)
}
