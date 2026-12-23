//! CI-friendly project operations. Print only the receipt, never environment
//! secrets. Waiting is opt-in and exits unsuccessfully on non-passing targets.
use super::*;
use goldenhoop_client::workflow::{Command as Request, Decision, Plan};
use serde_json::Value;

#[derive(Subcommand)]
pub(super) enum Action {
    /// List available personal and shared projects.
    Spaces,
    /// Show roles, available versions and the current project revision.
    Team { space: Uuid },
    /// Inspect launchable environments in this exact team scope.
    Catalog { space: Uuid },
    /// Apply a reviewed team change document with its expected revision.
    TeamApply {
        space: Uuid,
        config: PathBuf,
        #[arg(long)]
        key: String,
    },
    /// Submit a manual or verification plan for pickup by another member.
    Submit {
        space: Uuid,
        plan: Uuid,
        assignee: Uuid,
        #[arg(long = "input")]
        inputs: Vec<Uuid>,
        #[arg(long)]
        key: String,
    },
    /// List file versions, plans and run summaries.
    List {
        space: Uuid,
        #[arg(long)]
        after: Option<Uuid>,
    },
    /// Submit a reviewed workflow JSON request. Keep the same key on retry.
    Apply {
        space: Uuid,
        config: PathBuf,
        #[arg(long)]
        key: String,
    },
    /// Upload missing chunks and verify the stored object.
    Upload {
        space: Uuid,
        file: PathBuf,
        #[arg(long)]
        path: String,
        #[arg(long)]
        key: String,
    },
    /// Download to a new local file. Existing paths are never replaced.
    Download {
        space: Uuid,
        file: Uuid,
        output: PathBuf,
    },
    /// Transfer from a sandbox without a local copy.
    Import {
        space: Uuid,
        sandbox: Uuid,
        path: String,
        #[arg(long)]
        save_as: String,
        #[arg(long)]
        key: String,
    },
    /// Publish a version from a project file.
    Publish {
        space: Uuid,
        file: Uuid,
        path: String,
        version: String,
        #[arg(long, default_value = "")]
        commit: String,
        #[arg(long)]
        key: String,
    },
    /// Deliver a set of files according to a Plan JSON document.
    Distribute {
        space: Uuid,
        config: PathBuf,
        #[arg(long)]
        key: String,
    },
    /// Validate and save a test plan from a JSON document.
    Plan {
        space: Uuid,
        config: PathBuf,
        #[arg(long)]
        key: String,
    },
    /// Submit an existing plan. Pass --input for each replacement input.
    Run {
        space: Uuid,
        plan: Uuid,
        #[arg(long = "input")]
        inputs: Vec<Uuid>,
        #[arg(long)]
        key: String,
        #[arg(long, default_value_t = 0)]
        wait_seconds: u64,
    },
    /// Fetch a machine-readable report, optionally comparing a prior run.
    Results {
        space: Uuid,
        run: Uuid,
        #[arg(long)]
        compare: Option<Uuid>,
        #[arg(long, default_value_t = 0)]
        wait_seconds: u64,
    },
    /// Retry only terminal failed targets.
    RetryFailed {
        space: Uuid,
        run: Uuid,
        #[arg(long)]
        key: String,
    },
    /// Confirm a human outcome or request cleanup, rollback or cancellation.
    Decide {
        space: Uuid,
        run: Uuid,
        #[arg(long)]
        step: Option<Uuid>,
        #[arg(value_parser=["pass","fail","release","cancel","restore","retry"])]
        decision: String,
        #[arg(long, default_value = "")]
        note: String,
        #[arg(long)]
        key: String,
    },
}
fn read<T: serde::de::DeserializeOwned>(path: PathBuf) -> CliResult<T> {
    let file = std::fs::File::open(path)?;
    if file.metadata()?.len() > 256 * 1024 {
        return Err("workflow document exceeds 256 KiB".into());
    }
    Ok(serde_json::from_reader(file)?)
}
async fn report(
    client: &Client,
    space: Uuid,
    id: Uuid,
    compare: Option<Uuid>,
    wait: u64,
) -> CliResult<u8> {
    let started = tokio::time::Instant::now();
    loop {
        let v = client.test_results(space, id, compare).await?;
        if wait == 0 {
            print_json(&v)?;
            return Ok(0);
        }
        if v["terminal"] == true {
            let pass = v["total"]
                .as_u64()
                .is_some_and(|n| n > 0 && v["passed"].as_u64() == Some(n));
            print_json(&v)?;
            return Ok(if pass { 0 } else { 1 });
        }
        if started.elapsed() >= Duration::from_secs(wait) {
            print_json(&v)?;
            return Ok(2);
        }
        tokio::time::sleep(Duration::from_secs(2)).await
    }
}

pub(super) async fn run(client: &Client, action: Action) -> CliResult<u8> {
    let value: Value = match action {
        Action::Spaces => client.project_spaces().await?,
        Action::Team { space } => client.project_team(space).await?,
        Action::Catalog { space } => client.project_catalog(space).await?,
        Action::TeamApply { space, config, key } => {
            client.team_change(space, &read(config)?, &key).await?
        }
        Action::Submit {
            space,
            plan,
            assignee,
            inputs,
            key,
        } => {
            client
                .test_submit(
                    space,
                    plan,
                    assignee,
                    (!inputs.is_empty()).then_some(inputs),
                    &key,
                )
                .await?
        }
        Action::List { space, after } => client.storage_list(space, after).await?,
        Action::Apply { space, config, key } => {
            client
                .workflow(space, &read::<Request>(config)?, Some(&key))
                .await?
        }
        Action::Upload {
            space,
            file,
            path,
            key,
        } => {
            let limit = client.project_spaces().await?["max_file_bytes"]
                .as_u64()
                .ok_or("missing upload capabilities")?;
            let f = std::fs::File::open(file)?;
            let meta = f.metadata()?;
            if !meta.is_file() || meta.len() > limit {
                return Err("expected a regular file within the project limit".into());
            }
            let mut data = vec![];
            f.take(meta.len() + 1).read_to_end(&mut data)?;
            if data.len() as u64 != meta.len() {
                return Err("upload source changed".into());
            }
            serde_json::to_value(client.storage_upload(space, &path, &data, &key).await?)?
        }
        Action::Download {
            space,
            file,
            output,
        } => {
            let mut after = None;
            let entry = loop {
                let page = client.storage_list(space, after).await?;
                if let Some(f) = page["items"]
                    .as_array()
                    .and_then(|items| items.iter().find(|f| f["id"] == file.to_string()))
                {
                    break serde_json::from_value(f.clone())?;
                }
                let next: Option<Uuid> = serde_json::from_value(page["next"].clone())?;
                if next <= after {
                    return Err("file version missing".into());
                }
                after = next
            };
            let bytes = client
                .storage_download(
                    &entry,
                    usize::try_from(
                        client.project_spaces().await?["max_file_bytes"]
                            .as_u64()
                            .ok_or("missing project limit")?,
                    )?,
                )
                .await?;
            let mut out = std::fs::File::create_new(output)?;
            out.write_all(&bytes)?;
            out.sync_all()?;
            serde_json::to_value(entry)?
        }
        Action::Import {
            space,
            sandbox,
            path,
            save_as,
            key,
        } => {
            client
                .storage_import(space, sandbox, &path, &save_as, &key)
                .await?
        }
        Action::Publish {
            space,
            file,
            path,
            version,
            commit,
            key,
        } => {
            client
                .artifact_publish(space, file, &path, &version, &commit, &key)
                .await?
        }
        Action::Distribute { space, config, key } => {
            client
                .storage_distribute(space, read::<Plan>(config)?, &key)
                .await?
        }
        Action::Plan { space, config, key } => {
            client
                .test_plan_create(space, read::<Plan>(config)?, &key)
                .await?
        }
        Action::Run {
            space,
            plan,
            inputs,
            key,
            wait_seconds,
        } => {
            let v = client
                .test_run(space, plan, (!inputs.is_empty()).then_some(inputs), &key)
                .await?;
            if wait_seconds > 0 {
                let id: Uuid = serde_json::from_value(v["run"].clone())?;
                eprintln!("Submitted workflow {id}");
                return report(client, space, id, None, wait_seconds).await;
            }
            v
        }
        Action::Results {
            space,
            run,
            compare,
            wait_seconds,
        } => return report(client, space, run, compare, wait_seconds).await,
        Action::RetryFailed { space, run, key } => {
            client.test_retry_failed(space, run, &key).await?
        }
        Action::Decide {
            space,
            run,
            step,
            decision,
            note,
            key,
        } => {
            let decision: Decision = serde_json::from_value(Value::String(decision))?;
            client
                .workflow(
                    space,
                    &Request::TestDecide {
                        run,
                        step,
                        decision,
                        note,
                    },
                    Some(&key),
                )
                .await?
        }
    };
    print_json(&value)?;
    Ok(0)
}
