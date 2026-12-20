use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "goldenhoop-agent",
    version,
    about = "Sandbox-local agent; not a host command runner"
)]
struct Args {
    #[command(subcommand)]
    command: Action,
}
#[derive(Subcommand)]
enum Action {
    /// Run in a dedicated Windows guest, connected to COM1 through the SCM.
    #[cfg(windows)]
    WindowsService,
    ResolverConfig {
        gateway: std::net::Ipv4Addr,
    },
    Serve {
        #[arg(long, default_value = "/run/goldenhoop/agent.sock")]
        socket: std::path::PathBuf,
        #[arg(long, default_value = "/workspace")]
        workspace: std::path::PathBuf,
        #[arg(long)]
        task_cgroups: bool,
        /// Limit threads across the fixed non-root workload UID in this guest.
        #[arg(long, conflicts_with = "task_cgroups")]
        guest_task_limit: Option<u32>,
    },
    Rpc {
        #[arg(long, default_value = "/run/goldenhoop/agent.sock")]
        socket: std::path::PathBuf,
    },
    Ready,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    #[cfg(target_os = "linux")]
    match args.command {
        Action::ResolverConfig { gateway } => goldenhoop_agent::resolver::configure(gateway)?,
        Action::Serve {
            socket,
            workspace,
            task_cgroups,
            guest_task_limit,
        } => {
            if std::env::var("GOLDENHOOP_ISOLATED_AGENT").as_deref() != Ok("1") {
                return Err(
                    "refusing host execution: isolated worker environment is required".into(),
                );
            }
            goldenhoop_agent::service::serve_with_limits(
                &socket,
                &workspace,
                task_cgroups,
                guest_task_limit,
            )
            .await?;
        }
        Action::Rpc { socket } => {
            goldenhoop_agent::service::rpc_stdio(&socket).await?;
        }
        Action::Ready => {
            goldenhoop_agent::service::ready(std::path::Path::new("/run/goldenhoop/agent.sock"))
                .await?;
        }
    }
    #[cfg(windows)]
    if matches!(&args.command, Action::WindowsService) {
        if std::env::var("GOLDENHOOP_ISOLATED_AGENT").as_deref() != Ok("1") {
            return Err("This service requires an explicitly isolated Windows guest".into());
        }
        return goldenhoop_agent::service::windows_guest();
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = args;
        return Err("use the Linux sandbox agent or a Windows guest service".into());
    }
    #[allow(unreachable_code)]
    Ok(())
}
