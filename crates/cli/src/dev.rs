//! Commands available to both the CLI and the workspace-bound MCP adapter.
use super::*;
use serde_json::{Value, json};

#[derive(Subcommand)]
pub(super) enum Action {
    /// List workspaces, network options and installed environments.
    List,
    /// Register and start a new workspace using an approved environment.
    New {
        name: String,
        #[arg(long, default_value = "ai-coding")]
        environment: String,
        #[arg(long,default_value="offline",value_parser=["offline","allowlist","public"])]
        network: String,
    },
    /// Resume a saved project or reuse its running session.
    Open { id: Uuid },
    /// Run literal arguments remotely and save the project after command collection.
    Run {
        id: Uuid,
        #[arg(long)]
        key: Option<String>,
        #[arg(last=true,required=true,num_args=1..)]
        argv: Vec<String>,
    },
    /// Checkpoint project files and caches.
    Save { id: Uuid, sandbox: Uuid },
    /// Inspect the live workspace or enlarge it in place. Values are in MiB.
    Resize {
        id: Uuid,
        sandbox: Uuid,
        #[arg(long,value_parser=clap::value_parser!(u32).range(1..=4096))]
        workspace_mib: Option<u32>,
    },
    /// Checkpoint the active sandbox then release it.
    Close { id: Uuid, sandbox: Uuid },
}

pub(super) async fn run(client: &Client, action: Action) -> CliResult<u8> {
    let out = match action {
        Action::List => client.dev_workspaces().await?,
        Action::Resize {
            id,
            sandbox,
            workspace_mib,
        } => json!(capacity(client, id, sandbox, workspace_mib).await?),
        Action::New {
            name,
            environment,
            network,
        } => {
            let w = client
                .create_dev_workspace(
                    &json!({"name":name,"environment":environment,"network":network}),
                )
                .await?;
            let id = Uuid::parse_str(w["id"].as_str().ok_or("missing workspace ID")?)?;
            eprintln!("workspace_id={id}");
            json!(client.open_dev_workspace(id).await?)
        }
        Action::Open { id } => json!(client.open_dev_workspace(id).await?),
        Action::Save { id, sandbox } => client.save_dev_workspace(id, sandbox, false).await?,
        Action::Close { id, sandbox } => client.save_dev_workspace(id, sandbox, true).await?,
        Action::Run {
            id,
            key: request,
            argv,
        } => {
            let k = key(request);
            eprintln!("idempotency_key={k}");
            execute(client, id, argv, &k).await?
        }
    };
    print_json(&out)?;
    Ok(
        if out.get("execution").is_some() && out["execution"]["state"] != "succeeded" {
            1
        } else {
            0
        },
    )
}

pub(super) async fn execute(
    client: &Client,
    id: Uuid,
    argv: Vec<String>,
    key: &str,
) -> CliResult<Value> {
    let w = client.open_dev_workspace(id).await?;
    let mut spec = CommandSpec::new(argv);
    spec.cwd = "/workspace/project".into();
    spec.timeout_seconds = 900;
    spec.max_output_bytes = 384 * 1024;
    let r = client.run_with_key(w.sandbox_id, &spec, key).await?;
    if r.execution.sandbox_id != w.sandbox_id || r.execution.cleanup != CleanupState::Complete {
        return Err("remote command collection not confirmed".into());
    }
    let receipt = client
        .save_dev_workspace(id, w.sandbox_id, false)
        .await
        .map_err(|_| {
            format!(
                "command {} finished, save not confirmed. Retry dev_save for {}",
                r.execution.id, w.sandbox_id
            )
        })?;
    Ok(json!({"execution":r.execution,"version":receipt["version"],
 "stdout":String::from_utf8_lossy(&r.stdout),"stderr":String::from_utf8_lossy(&r.stderr)}))
}

pub(super) fn relative(path: &str) -> CliResult<String> {
    if path.len() > 492
        || path.split('/').any(|p| {
            p.is_empty()
                || p == "."
                || p == ".."
                || p.eq_ignore_ascii_case(".git")
                || p.contains(['\\', ':'])
                || p.chars().any(char::is_control)
        })
    {
        return Err("use a project-relative workspace path".into());
    }
    Ok(format!("project/{path}"))
}

pub(super) async fn capacity(
    client: &Client,
    workspace: Uuid,
    sandbox: Uuid,
    target: Option<u32>,
) -> CliResult<WorkspaceCapacity> {
    let mut current = client
        .dev_workspace_capacity(workspace, sandbox, target)
        .await?;
    if let Some(goal) = target {
        let until = tokio::time::Instant::now() + Duration::from_secs(50);
        while current.workspace_mib != goal {
            if current.requested_mib != goal || tokio::time::Instant::now() >= until {
                return Err(
                    "resize has not been confirmed by the node. Inspect capacity again".into(),
                );
            }
            tokio::time::sleep(Duration::from_millis(750)).await;
            current = client
                .dev_workspace_capacity(workspace, sandbox, None)
                .await?;
        }
    }
    Ok(current)
}
