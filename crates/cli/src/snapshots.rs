use super::*;

#[derive(Subcommand)]
pub(super) enum SnapshotCommand {
    /// Copy an offline guest, including private process state, into an independent sandbox.
    ForkMemory {
        id: Uuid,
        #[arg(long)]
        acknowledge_private_state: bool,
        #[arg(long, default_value_t = 600)]
        ttl_seconds: u64,
        #[arg(long)]
        idempotency_key: Option<String>,
        #[arg(long)]
        no_wait: bool,
    },
    Restore {
        id: Uuid,
        /// JSON RestoreSnapshot with an explicit target sandbox request.
        #[arg(long)]
        request: PathBuf,
        #[arg(long)]
        idempotency_key: Option<String>,
        #[arg(long)]
        no_wait: bool,
    },
    Restoration {
        sandbox: Uuid,
    },
    Create {
        sandbox: Uuid,
        #[arg(long,value_parser=snapshot_kind)]
        kind: SnapshotKind,
        #[arg(long)]
        idempotency_key: Option<String>,
        #[arg(long)]
        no_wait: bool,
    },
    Get {
        id: Uuid,
    },
    List {
        #[arg(long)]
        sandbox: Option<Uuid>,
        #[arg(long)]
        after: Option<Uuid>,
        #[arg(long, default_value_t = 100)]
        limit: u32,
    },
    Delete {
        id: Uuid,
        #[arg(long)]
        idempotency_key: Option<String>,
        #[arg(long)]
        no_wait: bool,
    },
}

fn snapshot_kind(value: &str) -> std::result::Result<SnapshotKind, String> {
    serde_json::from_value(serde_json::Value::String(value.into()))
        .map_err(|_| "snapshot kind must be rootfs, volumes or memory_and_disk".into())
}

pub(super) async fn run(client: &Client, command: SnapshotCommand) -> CliResult<u8> {
    match command {
        SnapshotCommand::ForkMemory {
            id,
            acknowledge_private_state,
            ttl_seconds,
            idempotency_key,
            no_wait,
        } => {
            let key = key(idempotency_key);
            eprintln!("idempotency_key={key}");
            let result = client
                .fork_memory(
                    id,
                    &ForkMemorySnapshot {
                        acknowledge_private_state,
                        ttl_seconds: Some(ttl_seconds),
                    },
                    &key,
                )
                .await?;
            eprintln!(
                "snapshot_id={id} sandbox_id={} operation_id={}",
                result.sandbox.id, result.operation.id
            );
            if no_wait {
                print_json(&result)?;
            } else {
                client
                    .wait_operation(result.operation.id, Duration::from_secs(420))
                    .await?;
                let current = client.snapshot_restoration(result.sandbox.id).await?;
                if current.sandbox.state != SandboxState::Running {
                    return Err(Error::Protocol("memory fork has no running target").into());
                }
                print_json(&current)?;
            }
        }
        SnapshotCommand::Restore {
            id,
            request,
            idempotency_key,
            no_wait,
        } => {
            let mut data = Vec::new();
            std::fs::File::open(request)?
                .take(64 * 1024 + 1)
                .read_to_end(&mut data)?;
            if data.len() > 64 * 1024 {
                return Err("restoration request exceeds size limit".into());
            }
            let request: RestoreSnapshot = serde_json::from_slice(&data)?;
            let key = key(idempotency_key);
            eprintln!("idempotency_key={key}");
            let restored = client.restore_snapshot(id, &request, &key).await?;
            eprintln!(
                "snapshot_id={id} sandbox_id={} operation_id={}",
                restored.sandbox.id, restored.operation.id
            );
            if no_wait {
                print_json(&restored)?;
            } else {
                client
                    .wait_operation(restored.operation.id, Duration::from_secs(60))
                    .await?;
                let current = client.snapshot_restoration(restored.sandbox.id).await?;
                if current.sandbox.state != SandboxState::Running {
                    return Err(
                        Error::Protocol("restoration has no observed running target").into(),
                    );
                }
                print_json(&current)?;
            }
        }
        SnapshotCommand::Restoration { sandbox } => {
            print_json(&client.snapshot_restoration(sandbox).await?)?
        }
        SnapshotCommand::Create {
            sandbox,
            kind,
            idempotency_key,
            no_wait,
        } => {
            let key = key(idempotency_key);
            eprintln!("idempotency_key={key}");
            let created = client
                .create_snapshot(sandbox, &CreateSnapshot { kind }, &key)
                .await?;
            eprintln!(
                "snapshot_id={} operation_id={}",
                created.snapshot.id, created.operation.id
            );
            if no_wait {
                print_json(&created)?;
            } else {
                client
                    .wait_operation(created.operation.id, Duration::from_secs(60))
                    .await?;
                let snapshot = client.snapshot(created.snapshot.id).await?;
                if snapshot.state != SnapshotState::Ready {
                    return Err(
                        Error::Protocol("snapshot is not Ready after capture operation").into(),
                    );
                }
                print_json(&snapshot)?;
            }
        }
        SnapshotCommand::Get { id } => print_json(&client.snapshot(id).await?)?,
        SnapshotCommand::List {
            sandbox,
            after,
            limit,
        } => print_json(&client.list_snapshots(sandbox, after, limit).await?)?,
        SnapshotCommand::Delete {
            id,
            idempotency_key,
            no_wait,
        } => {
            let key = key(idempotency_key);
            eprintln!("idempotency_key={key}");
            let operation = client.delete_snapshot(id, &key).await?;
            eprintln!("snapshot_id={id} operation_id={}", operation.id);
            if no_wait {
                print_json(&operation)?;
            } else {
                client
                    .wait_operation(operation.id, Duration::from_secs(60))
                    .await?;
                let snapshot = client.snapshot(id).await?;
                if snapshot.state != SnapshotState::Collected
                    || snapshot.cleanup != CleanupState::Complete
                {
                    return Err(
                        Error::Protocol("snapshot object collection is not confirmed").into(),
                    );
                }
                print_json(&snapshot)?;
            }
        }
    }
    Ok(0)
}
