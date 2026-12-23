//! CLI for the same high-level sandbox API used by the browser. Stop on
//! stale identities. A locally supplied configuration is data, never code.
use super::*;

#[derive(Subcommand)]
pub(super) enum Action {
    /// Inspect per-environment availability, desktop and networking options.
    Catalog,
    /// List durable bindings, including saved or hibernated projects.
    List,
    /// Return the current physical sandbox ID and generation.
    Binding { id: Uuid },
    /// Launch from a named environment or a reviewed LaunchSandbox JSON request.
    Launch {
        #[arg(required_unless_present = "config", conflicts_with = "config")]
        environment: Option<String>,
        #[arg(long,conflicts_with_all=["name","desktop","keep","network"])]
        config: Option<PathBuf>,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        desktop: bool,
        #[arg(long,value_parser=["files","memory","temporary","machine"])]
        keep: Option<String>,
        #[arg(long,value_parser=["offline","allowlist","public"])]
        network: Option<String>,
        /// Reuse only with the same launch parameters after an interruption.
        #[arg(long)]
        key: Option<String>,
    },
    /// Apply a transition to the last observed generation. Omit --run only if stopped.
    Apply {
        id: Uuid,
        #[arg(value_parser=["open","display","save","close","restart","abandon","terminate","hibernate","resume","discard","delete"])]
        action: String,
        #[arg(long)]
        generation: u64,
        #[arg(long)]
        run: Option<Uuid>,
        #[arg(long)]
        discard_unsaved: bool,
    },
    /// Apply reviewed SandboxVariables JSON with revision and run identity.
    Variables {
        id: Uuid,
        #[arg(long)]
        config: PathBuf,
    },
    /// List saved archives and their checksums.
    Versions { id: Uuid },
    /// Clone a saved version of a file project without reusing its network or grants.
    Clone {
        id: Uuid,
        #[arg(long)]
        name: String,
        #[arg(long)]
        version: i64,
        #[arg(long)]
        sha256: String,
        #[arg(long)]
        key: String,
    },
    /// List personal and team presets, optionally selecting one version history.
    Presets { id: Option<Uuid> },
    /// Publish a reviewed JSON preset with its expected version.
    Publish {
        id: Uuid,
        #[arg(long)]
        config: PathBuf,
    },
    /// List connection names and allowed targets. Values are never exported.
    Connections,
}
fn read<T: serde::de::DeserializeOwned>(file: PathBuf) -> CliResult<T> {
    let mut data = Vec::new();
    std::fs::File::open(file)?
        .take(131073)
        .read_to_end(&mut data)?;
    if data.len() > 131072 {
        return Err("sandbox configuration exceeds 128 KiB".into());
    }
    serde_json::from_slice(&data).map_err(|_| "invalid sandbox JSON configuration".into())
}

pub(super) async fn run(client: &Client, command: Action) -> CliResult<u8> {
    match command {
        Action::Catalog => print_json(&client.sandbox_catalog().await?)?,
        Action::List => print_json(&client.sandbox_inventory().await?)?,
        Action::Binding { id } => print_json(&client.sandbox_binding(id).await?)?,
        Action::Launch {
            environment,
            config,
            name,
            desktop,
            keep,
            network,
            key,
        } => {
            let mut storage = None;
            let request = if let Some(p) = config {
                let mut value = read::<serde_json::Value>(p)?;
                storage = value
                    .as_object_mut()
                    .ok_or("Expected a launch object")?
                    .remove("storage")
                    .map(serde_json::from_value::<workflow::LaunchFiles>)
                    .transpose()?;
                serde_json::from_value(value)?
            } else {
                let mut r = LaunchSandbox::new(environment.ok_or("missing environment")?);
                r.name = name.unwrap_or_default();
                r.desktop = desktop;
                if let Some(v) = keep {
                    r.persistence = serde_json::from_value(serde_json::Value::String(v))?;
                }
                if let Some(v) = network {
                    r.network = serde_json::from_value(serde_json::Value::String(v))?;
                }
                r
            };
            let key = key.unwrap_or_else(|| {
                let generated = Uuid::new_v4().to_string();
                eprintln!("Launch key: {generated}");
                generated
            });
            print_json(
                &client
                    .launch_with_storage(&request, storage.as_ref(), &key)
                    .await?,
            )?;
        }
        Action::Apply {
            id,
            action,
            generation,
            run,
            discard_unsaved,
        } => {
            if matches!(
                action.as_str(),
                "delete" | "terminate" | "abandon" | "discard"
            ) && !discard_unsaved
            {
                return Err("review the target, then supply --discard-unsaved".into());
            }
            print_json(
                &client
                    .sandbox_action(
                        id,
                        &SandboxAction {
                            action,
                            generation,
                            sandbox_id: run,
                            discard_unsaved,
                        },
                    )
                    .await?,
            )?;
        }
        Action::Variables { id, config } => {
            print_json(&client.set_sandbox_variables(id, &read(config)?).await?)?
        }
        Action::Versions { id } => print_json(&client.sandbox_versions(id).await?)?,
        Action::Clone {
            id,
            name,
            version,
            sha256,
            key,
        } => print_json(
            &client
                .clone_sandbox(
                    id,
                    &CloneSandbox {
                        name,
                        version,
                        sha256,
                    },
                    &key,
                )
                .await?,
        )?,
        Action::Presets { id } => print_json(&client.sandbox_presets(id).await?)?,
        Action::Publish { id, config } => {
            print_json(&client.publish_sandbox_preset(id, &read(config)?).await?)?
        }
        Action::Connections => print_json(&client.sandbox_connections().await?)?,
    }
    Ok(0)
}
