use super::*;

#[derive(Subcommand)]
pub(super) enum ExecutionCommand {
    Execution {
        id: Uuid,
    },
    Cancel {
        id: Uuid,
    },
    /// Literal argv after --; streams are collected until explicit completion.
    Exec {
        sandbox: Uuid,
        #[arg(long, default_value_t = 300)]
        timeout: u64,
        #[arg(long, default_value_t = 4194304)]
        output_limit: u64,
        #[arg(long, default_value = "/workspace")]
        cwd: String,
        #[arg(long)]
        idempotency_key: Option<String>,
        #[arg(long)]
        json: bool,
        #[arg(last = true, required = true)]
        argv: Vec<String>,
    },
}

pub(super) async fn run(client: &Client, command: ExecutionCommand) -> CliResult<u8> {
    match command {
        ExecutionCommand::Execution { id } => print_json(&client.execution(id).await?)?,
        ExecutionCommand::Cancel { id } => print_json(&client.cancel(id).await?)?,
        ExecutionCommand::Exec {
            sandbox,
            timeout,
            output_limit,
            cwd,
            idempotency_key,
            json,
            argv,
        } => {
            let mut command = CommandSpec::new(argv);
            command.timeout_seconds = timeout;
            command.max_output_bytes = output_limit;
            command.cwd = cwd;
            let result = client
                .run_with_key(sandbox, &command, &key(idempotency_key))
                .await?;
            if json {
                print_json(&serde_json::json!({"execution":result.execution,
                    "stdout_base64":STANDARD.encode(&result.stdout),"stderr_base64":STANDARD.encode(&result.stderr)}))?;
            } else {
                std::io::stdout().lock().write_all(&result.stdout)?;
                std::io::stderr().lock().write_all(&result.stderr)?;
            }
            return Ok(match result.execution.state {
                ExecutionState::Succeeded => 0,
                ExecutionState::TimedOut => 124,
                ExecutionState::Cancelled => 130,
                _ => result
                    .execution
                    .exit_code
                    .and_then(|n| u8::try_from(n).ok())
                    .filter(|n| *n != 0)
                    .unwrap_or(1),
            });
        }
    }
    Ok(0)
}
