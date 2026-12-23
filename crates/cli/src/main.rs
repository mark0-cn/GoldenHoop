use std::{
    io::{Read, Write},
    path::PathBuf,
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use clap::{Parser, Subcommand};
use futures_util::StreamExt;
use goldenhoop_client::*;
use uuid::Uuid;

mod agent;
mod backup;
mod code;
mod dev;
mod flow;
mod qemu_images;
mod windows;
mod workbench;
mod workspace;
use code::CodeCommand;
mod sessions;
use sessions::SessionsCommand;
mod artifacts;
use artifacts::ArtifactsCommand;
mod filesystem;
use filesystem::FilesystemCommand;
mod execution;
use execution::ExecutionCommand;
mod sandbox;
use sandbox::SandboxCommand;
mod credentials;
use credentials::CredentialCommand;
mod snapshots;
use snapshots::SnapshotCommand;
mod templates;
use templates::TemplateCommand;
mod pools;
use pools::PoolCommand;
mod batches;
use batches::BatchCommand;
mod capacity;
mod catalog;
mod doctor;
mod evaluate;
mod mcp;
mod preview;
mod quota;

#[derive(Parser)]
#[command(name = "goldenhoop", version, about = "GoldenHoop sandbox client")]
struct Args {
    #[arg(
        long,
        global = true,
        env = "GOLDENHOOP_ENDPOINT",
        default_value = "http://127.0.0.1:8080"
    )]
    endpoint: String,
    #[command(subcommand)]
    command: Command,
}

fn capability(value: &str) -> std::result::Result<Capability, String> {
    serde_json::from_value(serde_json::Value::String(value.into()))
        .map_err(|_| format!("unknown capability: {value}"))
}

fn code_language(value: &str) -> std::result::Result<CodeLanguage, String> {
    CodeLanguage::ALL
        .into_iter()
        .find(|language| language.as_str() == value)
        .ok_or_else(|| "language must be python, java, go, typescript, bash or javascript".into())
}
#[derive(clap::Args)]
struct ScopeArgs {
    #[arg(long, requires_all=["child_memory_bytes","child_pids"])]
    child_cpu_millis: Option<u32>,
    #[arg(long, requires_all=["child_cpu_millis","child_pids"])]
    child_memory_bytes: Option<u64>,
    #[arg(long, requires_all=["child_cpu_millis","child_memory_bytes"])]
    child_pids: Option<u32>,
    #[arg(long, value_delimiter=',', value_parser=capability)]
    feature_limit: Option<Vec<Capability>>,
    #[arg(long, conflicts_with = "feature_limit")]
    no_features: bool,
    #[arg(long="require", value_delimiter=',', value_parser=capability)]
    required_capabilities: Vec<Capability>,
}
impl ScopeArgs {
    fn budget(&self) -> Option<ResourceLimits> {
        self.child_cpu_millis
            .zip(self.child_memory_bytes)
            .zip(self.child_pids)
            .map(|((cpu_millis, memory_bytes), pids)| ResourceLimits {
                cpu_millis,
                memory_bytes,
                pids,
            })
    }
    fn features(&self) -> Option<std::collections::BTreeSet<Capability>> {
        if self.no_features {
            Some(Default::default())
        } else {
            self.feature_limit
                .as_ref()
                .map(|items| items.iter().copied().collect())
        }
    }
}

#[derive(Subcommand)]
enum Command {
    /// Project storage, build distribution and multi-environment test runs.
    Workflow {
        #[command(subcommand)]
        command: flow::Action,
    },
    /// Pair a project, manage the official MCP server or run remote tools.
    Agent(agent::Options),
    /// Operate a KubeVirt Windows guest with a prepared disk and independent Kubernetes credentials.
    Windows(windows::Options),
    /// Inspect a local system disk or manage QEMU imports on this installation.
    Qemu {
        #[command(subcommand)]
        command: qemu_images::Action,
    },
    /// Launch a named environment, enable its desktop, or reopen a durable sandbox.
    #[command(name = "sandbox")]
    Workbench {
        #[command(subcommand)]
        command: workbench::Action,
    },
    /// Work inside a persistent remote development workspace.
    Dev {
        #[command(subcommand)]
        command: dev::Action,
    },
    /// Reopen projects, move files, import Git and manage server-side tasks.
    Workspace {
        #[command(subcommand)]
        command: workspace::Action,
    },
    Profiles,
    /// Check the service, effective permissions, catalog and quota without creating a sandbox.
    Capabilities,
    /// Create a sandbox using an operator-approved environment name.
    Environment {
        name: String,
        #[arg(long)]
        key: String,
        #[arg(long)]
        ttl_seconds: Option<u64>,
    },
    /// Back up a quiesced installation and rehearse isolated recovery.
    Backup(backup::Options),
    /// Inspect limits or atomically apply a JSON/YAML quota file.
    Quota {
        #[command(subcommand)]
        action: Option<quota::Action>,
    },
    /// Estimate spare slots from Kubernetes metrics. Only --apply updates scheduling preferences.
    Capacity(capacity::Options),
    /// Run isolated agent trials from a JSON/YAML task and save a report.
    Eval(evaluate::Options),
    /// Prepare versioned Docker workload images on the execution host.
    Catalog {
        #[command(subcommand)]
        command: catalog::Action,
    },
    /// Discover HTTP ports, or preview one on a temporary isolated localhost origin.
    Preview {
        sandbox: Uuid,
        #[arg(long, value_parser=clap::value_parser!(u16).range(1..))]
        port: Option<u16>,
        #[arg(long,default_value_t=600,value_parser=clap::value_parser!(u64).range(1..=3600))]
        seconds: u64,
    },
    /// Run a stdio MCP server, or print connection settings and run a live API check.
    Mcp {
        /// Limit this server to remote tools for a single development workspace.
        #[arg(long, conflicts_with = "clients")]
        workspace: Option<Uuid>,
        /// Bind this tool server to a single physical sandbox. No global
        /// catalog, automatic replacement, host transfer or allocation tools.
        #[arg(long,conflicts_with_all=["clients","workspace"])]
        sandbox: Option<Uuid>,
        #[arg(long, conflicts_with_all=["check","clients"])]
        config: bool,
        #[arg(long, conflicts_with = "clients")]
        check: bool,
        #[arg(long)]
        clients: bool,
    },
    /// Start independent rootfs branches. Reuse the key after an interrupted run.
    Fork {
        snapshot: Uuid,
        #[arg(long, default_value_t=2, value_parser=clap::value_parser!(u8).range(1..=16))]
        count: u8,
        #[arg(long)]
        key: String,
    },
    /// Read installation health and sandbox observations without changing state.
    Doctor {
        #[arg(long, conflicts_with = "after")]
        sandbox: Option<Uuid>,
        #[arg(long)]
        operation: Option<Uuid>,
        #[arg(long)]
        after: Option<Uuid>,
        #[arg(long, default_value_t = 100, value_parser = clap::value_parser!(u32).range(1..=1000))]
        limit: u32,
        #[arg(long, default_value_t = 300, value_parser = clap::value_parser!(u32).range(1..=86400))]
        stale_seconds: u32,
    },
    Batch {
        #[command(subcommand)]
        command: BatchCommand,
    },
    Pool {
        #[command(subcommand)]
        command: PoolCommand,
    },
    Templates {
        #[command(subcommand)]
        command: TemplateCommand,
    },
    Snapshots {
        #[command(subcommand)]
        command: SnapshotCommand,
    },
    Keys {
        #[command(subcommand)]
        command: KeyCommand,
    },
    Credentials {
        #[command(subcommand)]
        command: CredentialCommand,
    },
    Audit {
        #[arg(long, default_value_t = 0)]
        after: u64,
        #[arg(long, default_value_t = 100)]
        limit: u32,
        #[arg(long)]
        through: Option<u64>,
    },
    #[command(flatten)]
    Sandbox(SandboxCommand),
    #[command(flatten)]
    Execution(ExecutionCommand),
    #[command(flatten)]
    Filesystem(FilesystemCommand),
    #[command(flatten)]
    Artifacts(ArtifactsCommand),
    #[command(flatten)]
    Sessions(SessionsCommand),
    #[command(flatten)]
    Code(CodeCommand),
}

#[derive(Subcommand)]
enum KeyCommand {
    Create { request: PathBuf },
    Get { id: Uuid },
    Revoke { id: Uuid },
}

type CliResult<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn print_json(value: &impl serde::Serialize) -> CliResult<()> {
    serde_json::to_writer(std::io::stdout().lock(), value)?;
    println!();
    std::io::stdout().flush()?;
    Ok(())
}
fn key(key: Option<String>) -> String {
    key.unwrap_or_else(|| Uuid::new_v4().to_string())
}

async fn run(args: Args) -> CliResult<u8> {
    if let Command::Agent(options) = args.command {
        return agent::run(options, &args.endpoint).await;
    }
    if let Command::Workspace { command } = &args.command
        && workspace::offline(command)?
    {
        return Ok(0);
    }
    if let Command::Qemu {
        command:
            qemu_images::Action::Plan {
                installation,
                ref namespace,
            },
    } = args.command
    {
        return qemu_images::plan(installation, namespace);
    }
    if let Command::Qemu {
        command: qemu_images::Action::Inspect { ref file },
    } = args.command
    {
        return qemu_images::inspect(file);
    }
    if let Command::Windows(options) = args.command {
        return windows::run(options);
    }
    if let Command::Backup(options) = args.command {
        return backup::run(options).await;
    }
    if let Command::Capacity(options) = args.command {
        return capacity::run(options);
    }
    if let Command::Catalog { command } = args.command {
        return catalog::run(command);
    }
    if let Command::Mcp {
        config: true,
        workspace,
        sandbox,
        ..
    } = &args.command
    {
        let mut command = vec![
            "--endpoint".to_owned(),
            args.endpoint.clone(),
            "mcp".to_owned(),
        ];
        if let Some(id) = workspace {
            command.extend(["--workspace".into(), id.to_string()]);
        }
        if let Some(id) = sandbox {
            command.extend(["--sandbox".into(), id.to_string()]);
        }
        print_json(&serde_json::json!({"mcpServers":{"goldenhoop":{
            "command":"goldenhoop","args":command}}}))?;
        return Ok(0);
    }
    if let Command::Mcp { clients: true, .. } = &args.command {
        print_json(&mcp::clients()?)?;
        return Ok(0);
    }
    let token = std::env::var("GOLDENHOOP_API_TOKEN")
        .map_err(|_| "set GOLDENHOOP_API_TOKEN in the environment")?;
    let ca = std::env::var_os("GOLDENHOOP_CA_FILE")
        .map(std::fs::read)
        .transpose()?;
    let client = Client::with_ca(&args.endpoint, &token, ca.as_deref())?;
    match args.command {
        Command::Agent(_)
        | Command::Windows(_)
        | Command::Catalog { .. }
        | Command::Capacity(_)
        | Command::Backup(_) => unreachable!(),
        Command::Qemu { command } => return qemu_images::run(&client, command).await,
        Command::Workbench { command } => return workbench::run(&client, command).await,
        Command::Workflow { command } => return flow::run(&client, command).await,
        Command::Dev { command } => return dev::run(&client, command).await,
        Command::Workspace { command } => return workspace::run(&client, command).await,
        Command::Profiles => print_json(&client.profiles().await?)?,
        Command::Capabilities => print_json(&client.capabilities().await?)?,
        Command::Environment {
            name,
            key,
            ttl_seconds,
        } => {
            let task = client
                .create_environment_with(
                    &name,
                    EnvironmentOptions {
                        ttl_seconds,
                        ..Default::default()
                    },
                    &key,
                )
                .await?;
            print_json(&task)?;
        }
        Command::Quota { action } => return quota::run(&client, action).await,
        Command::Eval(options) => return evaluate::run(&client, options).await,
        Command::Preview {
            sandbox,
            port,
            seconds,
        } => preview::start(client, sandbox, port, seconds).await?,
        Command::Mcp {
            check: true,
            workspace,
            sandbox,
            ..
        } => {
            if let Some(id) = sandbox {
                let status = client.sandbox(id).await?;
                if status.id != id || status.state != SandboxState::Running {
                    return Err("bound sandbox is not running".into());
                }
            }
            let profiles = client.profiles().await?;
            let report = client.capabilities().await?;
            print_json(
                &serde_json::json!({"profiles":profiles,"tools":mcp::bound_tools(mcp::allowed(&report),workspace,sandbox),"capabilities":report}),
            )?;
        }
        Command::Mcp {
            workspace, sandbox, ..
        } => mcp::serve(&client, workspace, sandbox).await?,
        Command::Fork {
            snapshot,
            count,
            key,
        } => {
            let record = client.snapshot(snapshot).await?;
            let source = client.sandbox(record.source_sandbox_id).await?;
            let mut target = CreateSandbox::new(source.profile, source.image);
            target.resources = source.resources;
            target.ttl_seconds = 600;
            let jobs = (0..count).map(|i| {
                let client = client.clone();
                let spec = target.clone();
                let branch = format!("{key}-{i}");
                async move { client.fork(snapshot, spec, &branch).await }
            });
            let results = futures_util::future::join_all(jobs).await;
            let mut failed = false;
            for (index, result) in results.into_iter().enumerate() {
                match result {
                    Ok(sandbox) => {
                        print_json(&serde_json::json!({"index":index,"sandbox":sandbox}))?
                    }
                    Err(e) => {
                        failed = true;
                        print_json(&serde_json::json!({"index":index,"error":e.to_string()}))?;
                    }
                }
            }
            if failed {
                return Ok(1);
            }
        }
        Command::Doctor {
            sandbox,
            operation,
            after,
            limit,
            stale_seconds,
        } => {
            let health = client.health().await?;
            let now = chrono::Utc::now();
            let (items, next_cursor) = match sandbox {
                Some(id) => (vec![client.sandbox(id).await?], None),
                None => {
                    let page = client.list(after, limit).await?;
                    (page.items, page.next_cursor)
                }
            };
            let operation = if let Some(id) = operation {
                let op = client.operation(id).await?;
                Some(serde_json::json!({
                    "id": op.id,
                    "resource_id": op.resource_id,
                    "state": op.state,
                    "error_code": op.error.as_ref().map(|error| &error.code),
                }))
            } else {
                None
            };
            let sandboxes = items
                .iter()
                .filter_map(|item| doctor::sandbox(item, now, stale_seconds, sandbox.is_some()))
                .collect::<Vec<_>>();
            print_json(&serde_json::json!({
                "health": health,
                "checked_at": now,
                "scanned": items.len(),
                "next_cursor": next_cursor,
                "sandboxes": sandboxes,
                "operation": operation,
            }))?;
        }
        Command::Batch { command } => return batches::run(&client, command).await,
        Command::Pool { command } => return pools::run(&client, command).await,
        Command::Templates { command } => return templates::run(&client, command).await,
        Command::Snapshots { command } => return snapshots::run(&client, command).await,
        Command::Keys {
            command: KeyCommand::Create { request },
        } => {
            let mut data = Vec::new();
            std::fs::File::open(request)?
                .take(64 * 1024 + 1)
                .read_to_end(&mut data)?;
            if data.len() > 64 * 1024 {
                return Err("key request exceeds size limit".into());
            }
            let request: CreateApiKey = serde_json::from_slice(&data)?;
            print_json(&client.issue_api_key(&request).await?)?;
        }
        Command::Keys {
            command: KeyCommand::Get { id },
        } => print_json(&client.api_key(id).await?)?,
        Command::Keys {
            command: KeyCommand::Revoke { id },
        } => print_json(&client.revoke_api_key(id).await?)?,
        Command::Audit {
            after,
            limit,
            through,
        } => {
            let page = if let Some(through) = through {
                client.audit_through(after, limit, through).await?
            } else {
                client.audit(after, limit).await?
            };
            print_json(&page)?;
        }
        Command::Credentials { command } => return credentials::run(&client, command).await,
        Command::Sandbox(command) => return sandbox::run(&client, command).await,
        Command::Execution(command) => return execution::run(&client, command).await,
        Command::Filesystem(command) => return filesystem::run(&client, command).await,
        Command::Artifacts(command) => return artifacts::run(&client, command).await,
        Command::Sessions(command) => return sessions::run(&client, command).await,
        Command::Code(command) => return code::run(&client, command).await,
    }
    Ok(0)
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    match run(Args::parse()).await {
        Ok(code) => std::process::ExitCode::from(code),
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::from(125)
        }
    }
}
