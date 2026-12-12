use super::*;

#[derive(Subcommand)]
pub(super) enum BatchCommand {
    /// Submit a JSON template and replica count; print the member operations.
    Create {
        #[arg(long)]
        request: PathBuf,
        #[arg(long)]
        idempotency_key: Option<String>,
    },
    Get {
        id: Uuid,
    },
    List {
        #[arg(long)]
        after: Option<Uuid>,
        #[arg(long, default_value_t = 20)]
        limit: u32,
    },
    /// Request termination of all members and print their operation IDs.
    Terminate {
        id: Uuid,
        #[arg(long)]
        idempotency_key: Option<String>,
    },
}

pub(super) async fn run(client: &Client, command: BatchCommand) -> CliResult<u8> {
    match command {
        BatchCommand::Create {
            request,
            idempotency_key,
        } => {
            let mut bytes = Vec::new();
            std::fs::File::open(request)?
                .take(128 * 1024 + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() > 128 * 1024 {
                return Err("batch request file exceeds 128 KiB".into());
            }
            let request: CreateSandboxBatch = serde_json::from_slice(&bytes)?;
            let key = key(idempotency_key);
            eprintln!("idempotency_key={key}");
            print_json(&client.create_batch(&request, &key).await?)?;
        }
        BatchCommand::Get { id } => print_json(&client.batch(id).await?)?,
        BatchCommand::List { after, limit } => print_json(&client.batches(after, limit).await?)?,
        BatchCommand::Terminate {
            id,
            idempotency_key,
        } => {
            let key = key(idempotency_key);
            eprintln!("idempotency_key={key}");
            print_json(&client.terminate_batch(id, &key).await?)?;
        }
    }
    Ok(0)
}
