use super::*;

#[derive(Subcommand)]
pub(super) enum SessionsCommand {
    #[command(name = "session-create")]
    Create {
        sandbox: Uuid,
        #[arg(long)]
        pty: bool,
        #[arg(long, default_value_t = 24)]
        rows: u16,
        #[arg(long, default_value_t = 80)]
        columns: u16,
        #[arg(long, default_value_t = 300)]
        timeout: u64,
        #[arg(long, default_value = "/workspace")]
        cwd: String,
        #[arg(long)]
        idempotency_key: Option<String>,
        #[arg(last = true)]
        argv: Vec<String>,
    },
    #[command(name = "session-get")]
    Get { id: Uuid },
    #[command(name = "session-list")]
    List {
        #[arg(long)]
        sandbox: Option<Uuid>,
        #[arg(long)]
        after: Option<Uuid>,
        #[arg(long, default_value_t = 100)]
        limit: u32,
    },
    /// Submit at most 64 KiB from a file, or - for stdin. This acknowledges delivery.
    #[command(name = "session-write")]
    Write {
        id: Uuid,
        sequence: u64,
        local: PathBuf,
    },
    #[command(name = "session-close-input")]
    CloseInput { id: Uuid, sequence: u64 },
    #[command(name = "session-resize")]
    Resize {
        id: Uuid,
        sequence: u64,
        rows: u16,
        columns: u16,
    },
    #[command(name = "session-receipt")]
    Receipt { id: Uuid, sequence: u64 },
    /// Emit durable events as JSON lines; EOF without completion is an error.
    #[command(name = "session-events")]
    Events {
        id: Uuid,
        #[arg(long, default_value_t = 0)]
        after: u64,
    },
}

async fn submit_control(client: &Client, id: Uuid, control: SessionControl) -> CliResult<u8> {
    eprintln!("session_id={id} control_sequence={}", control.sequence);
    client.session_control(id, &control).await?;
    let receipt = client
        .wait_session_control(id, control.sequence, Duration::from_secs(30))
        .await?;
    print_json(&receipt)?;
    Ok(if receipt.state == SessionControlState::Applied {
        0
    } else {
        125
    })
}

async fn session_events(client: &Client, id: Uuid, mut cursor: u64) -> CliResult<()> {
    eprintln!("session_id={id} after={cursor}");
    for _ in 0..3 {
        let mut events = match client.events(id, Some(cursor)).await {
            Ok(events) => events,
            Err(Error::Transport) => continue,
            Err(error) => return Err(error.into()),
        };
        while let Some(event) = events.next().await {
            let event = match event {
                Ok(event) => event,
                Err(Error::Transport) => break,
                Err(error) => return Err(error.into()),
            };
            if event.kind == EventKind::Completed {
                let execution: Execution = serde_json::from_value(event.data.clone())?;
                if execution.id != id
                    || !execution.state.is_terminal()
                    || execution.cleanup != CleanupState::Complete
                    || execution.finished_at.is_none()
                    || (execution.state == ExecutionState::Succeeded
                        && execution.exit_code != Some(0))
                {
                    return Err(Error::Protocol("invalid session completion").into());
                }
                print_json(&event)?;
                return Ok(());
            }
            cursor = event.sequence;
            print_json(&event)?;
        }
    }
    Err(format!("session {id} output ended without completion; resume after={cursor}; the session was not cancelled").into())
}

pub(super) async fn run(client: &Client, command: SessionsCommand) -> CliResult<u8> {
    match command {
        SessionsCommand::Create {
            sandbox,
            pty,
            rows,
            columns,
            timeout,
            cwd,
            idempotency_key,
            argv,
        } => {
            let key = key(idempotency_key);
            eprintln!("idempotency_key={key}");
            let mut spec = SessionSpec::shell();
            if !argv.is_empty() {
                spec.command.argv = argv;
            }
            spec.command.timeout_seconds = timeout;
            spec.command.cwd = cwd;
            if pty {
                spec.terminal = Some(TerminalSize { rows, columns });
            } else if rows != 24 || columns != 80 {
                return Err("terminal size requires --pty".into());
            }
            let session = client.create_session(sandbox, &spec, &key).await?;
            eprintln!("session_id={}", session.execution.id);
            print_json(&session)?;
        }
        SessionsCommand::Get { id } => print_json(&client.session(id).await?)?,
        SessionsCommand::List {
            sandbox,
            after,
            limit,
        } => print_json(&client.list_sessions(sandbox, after, limit).await?)?,
        SessionsCommand::Write {
            id,
            sequence,
            local,
        } => {
            let mut bytes = Vec::new();
            if local == std::path::Path::new("-") {
                std::io::stdin().take(65537).read_to_end(&mut bytes)?;
            } else {
                std::fs::File::open(local)?
                    .take(65537)
                    .read_to_end(&mut bytes)?;
            }
            if bytes.len() > 65536 {
                return Err("session input exceeds 64 KiB".into());
            }
            return submit_control(
                client,
                id,
                SessionControl {
                    sequence,
                    action: SessionAction::Write {
                        data_base64: STANDARD.encode(bytes),
                    },
                },
            )
            .await;
        }
        SessionsCommand::CloseInput { id, sequence } => {
            return submit_control(
                client,
                id,
                SessionControl {
                    sequence,
                    action: SessionAction::CloseInput,
                },
            )
            .await;
        }
        SessionsCommand::Resize {
            id,
            sequence,
            rows,
            columns,
        } => {
            return submit_control(
                client,
                id,
                SessionControl {
                    sequence,
                    action: SessionAction::Resize {
                        size: TerminalSize { rows, columns },
                    },
                },
            )
            .await;
        }
        SessionsCommand::Receipt { id, sequence } => {
            print_json(&client.session_control_status(id, sequence).await?)?
        }
        SessionsCommand::Events { id, after } => session_events(client, id, after).await?,
    }
    Ok(0)
}
