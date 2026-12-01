#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::{io::Write, path::PathBuf};

    use clap::Parser;
    use goldenhoop_kubernetes::KubernetesDriver;
    use uuid::Uuid;

    #[derive(Parser)]
    #[command(about = "Run the private guarded gVisor NVIDIA hardware acceptance check")]
    struct Args {
        /// Absolute path to the scoped Kubernetes runtime configuration.
        #[arg(long)]
        config: PathBuf,
        /// Exact installation ID from the dedicated acceptance scope.
        #[arg(long)]
        installation: Uuid,
        /// Exact Kubernetes node name approved for this acceptance run.
        #[arg(long)]
        node: String,
        /// Read the original native binding or collected receipt of this public sandbox.
        #[arg(long)]
        observe_sandbox: Option<Uuid>,
    }

    let args = Args::parse();
    let driver = KubernetesDriver::connect(&args.config, args.installation).await?;
    let report = if let Some(id) = args.observe_sandbox {
        serde_json::to_value(driver.observe_nvidia_public_sandbox(&args.node, id).await?)?
    } else {
        serde_json::to_value(driver.check_nvidia_hardware(&args.node).await?)?
    };
    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, &report)?;
    writeln!(stdout)?;
    Ok(())
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
fn main() -> std::process::ExitCode {
    eprintln!("NVIDIA hardware acceptance requires Linux x86-64");
    std::process::ExitCode::FAILURE
}
