//! Client-side workspace operations. All work runs inside the explicitly selected sandbox.
use super::*;
use serde_json::json;
mod automation;
mod review;
mod transfer;
mod usage;

#[derive(Subcommand)]
pub(super) enum Action {
    /// Print a dedicated Kubernetes gVisor namespace, resource budget and read-only observer role.
    TenantPlan(automation::Tenant),
    /// Print a Kubernetes CronJob for a trusted submitter using an existing ConfigMap and Secret.
    SchedulePlan(automation::Schedule),
    /// Run one job in a new named sandbox and confirm cleanup before reporting success.
    RunOnce { environment: String, spec: PathBuf },
    /// Import an existing trusted checkout at its current commit, without local Git configuration.
    Import {
        sandbox: Uuid,
        source: PathBuf,
        #[arg(long, default_value = "repo")]
        destination: String,
    },
    /// Copy a large file into a running workspace, retrying already verified chunks.
    Upload {
        sandbox: Uuid,
        local: PathBuf,
        remote: String,
    },
    /// Resume a large file transfer and publish the verified destination without overwriting.
    Download {
        sandbox: Uuid,
        remote: String,
        local: PathBuf,
    },
    /// Export a Git binary patch for human review. No local checkout is changed.
    Diff {
        sandbox: Uuid,
        output: PathBuf,
        #[arg(long, default_value = "repo")]
        directory: String,
    },
    /// Validate a patch in a private Git index. Publish only with --publish and the reviewed digest.
    ReviewPatch(review::Options),
    /// Estimate charges from reserved compute time and group jobs by their declared project and agent.
    Usage {
        #[arg(long, default_value_t = 0.0)]
        core_hour: f64,
        #[arg(long, default_value_t = 0.0)]
        gib_hour: f64,
    },
    /// List saved projects and their cumulative reserved resources.
    Projects {
        #[arg(long)]
        after: Option<Uuid>,
    },
    /// Reopen the data disk in a fresh compute lease.
    Open {
        volume: Uuid,
        #[arg(long)]
        key: String,
    },
    /// List or follow tasks in one sandbox or the whole authorized installation.
    Jobs {
        #[arg(long)]
        sandbox: Option<Uuid>,
        #[arg(long)]
        after: Option<Uuid>,
    },
    /// Submit a JSON or YAML task definition and retain its execution receipts.
    Submit {
        sandbox: Uuid,
        spec: PathBuf,
        #[arg(long)]
        key: String,
    },
    /// Inspect the immutable command before approving a task.
    Review { sandbox: Uuid, job: Uuid },
    /// Act on a specific observed job revision.
    Control {
        sandbox: Uuid,
        job: Uuid,
        action: String,
        revision: u64,
        #[arg(long)]
        key: String,
    },
    /// Preview one sandbox service without exposing the credentials.
    Share {
        sandbox: Uuid,
        port: u16,
        #[arg(long, default_value_t = 600)]
        seconds: u32,
    },
    /// Invalidate a previously issued preview.
    Unshare { sandbox: Uuid, link: Uuid },
}

pub(super) fn offline(action: &Action) -> CliResult<bool> {
    match action {
        Action::ReviewPatch(options) => review::run(options)?,
        Action::TenantPlan(t) => print_json(&automation::tenant(t)?)?,
        Action::SchedulePlan(s) => print_json(&automation::schedule(s)?)?,
        _ => return Ok(false),
    }
    Ok(true)
}
pub(super) async fn run(client: &Client, action: Action) -> CliResult<u8> {
    match action {
        Action::ReviewPatch(_) | Action::TenantPlan(_) | Action::SchedulePlan(_) => {
            return Err("use offline plan rendering".into());
        }
        Action::RunOnce { environment, spec } => {
            return automation::once(client, &environment, &spec).await;
        }
        Action::Import {
            sandbox,
            source,
            destination,
        } => transfer::import(client, sandbox, &source, &destination).await?,
        Action::Upload {
            sandbox,
            local,
            remote,
        } => {
            let sha = transfer::upload(client, sandbox, &local, &remote).await?;
            print_json(&json!({"path":remote,"sha256":sha}))?;
        }
        Action::Download {
            sandbox,
            remote,
            local,
        } => {
            let sha = transfer::download(client, sandbox, &remote, &local).await?;
            print_json(&json!({"path":local,"sha256":sha}))?;
        }
        Action::Diff {
            sandbox,
            output,
            directory,
        } => {
            transfer::path_ok(&directory)?;
            let name = format!("gh-diff-{}.patch", Uuid::new_v4());
            transfer::execute(
                client,
                sandbox,
                r#"git -C "./$1" diff --binary --no-ext-diff --no-textconv HEAD -- > "$2""#,
                &[&directory, &name],
            )
            .await?;
            let result = transfer::download(client, sandbox, &name, &output).await;
            let cleanup = client.remove_file(sandbox, &name).await;
            let digest = result?;
            cleanup?;
            print_json(&json!({"patch":output,"sha256":digest,"untracked_files_included":false}))?;
        }
        Action::Usage {
            core_hour,
            gib_hour,
        } => usage::run(client, core_hour, gib_hour).await?,
        Action::Projects { after } => print_json(&client.projects(after).await?)?,
        Action::Open { volume, key } => {
            let receipt = client.open_project(volume, &key).await?;
            print_json(&receipt)?;
            client
                .wait_operation(receipt.operation.id, Duration::from_secs(420))
                .await?;
            let sandbox = client.sandbox(receipt.sandbox.id).await?;
            if sandbox.state != SandboxState::Running {
                return Err("project was admitted but did not reach running".into());
            }
            print_json(&sandbox)?;
        }
        Action::Jobs { sandbox, after } => print_json(&client.jobs(sandbox, after).await?)?,
        Action::Submit { sandbox, spec, key } => {
            print_json(
                &client
                    .submit_job(sandbox, &automation::load(&spec)?, &key)
                    .await?,
            )?;
        }
        Action::Review { sandbox, job } => print_json(&client.job_command(sandbox, job).await?)?,
        Action::Control {
            sandbox,
            job,
            action,
            revision,
            key,
        } => {
            let request = JobControl {
                action: serde_json::from_value(json!(action))?,
                expected_revision: revision,
            };
            print_json(&client.control_job(sandbox, job, &request, &key).await?)?;
        }
        Action::Share {
            sandbox,
            port,
            seconds,
        } => print_json(&client.preview_link(sandbox, port, seconds).await?)?,
        Action::Unshare { sandbox, link } => {
            client.revoke_preview(sandbox, link).await?;
            print_json(&json!({"revoked":true}))?;
        }
    }
    Ok(0)
}
