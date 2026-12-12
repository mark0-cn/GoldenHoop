use super::*;

#[derive(Subcommand)]
pub(super) enum PoolCommand {
    /// Create a pool from a JSON definition.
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
    /// Take one ready sandbox. Reuse the key to replay an uncertain request.
    Claim {
        id: Uuid,
        #[arg(long)]
        idempotency_key: Option<String>,
    },
    /// Stop refilling and collect only unclaimed sandboxes.
    Retire {
        id: Uuid,
        #[arg(long)]
        idempotency_key: Option<String>,
    },
}

pub(super) async fn run(client: &Client, command: PoolCommand) -> CliResult<u8> {
    match command {
        PoolCommand::Create {
            request,
            idempotency_key,
        } => {
            let mut bytes = Vec::new();
            std::fs::File::open(request)?
                .take(64 * 1024 + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() > 64 * 1024 {
                return Err("pool request file exceeds 64 KiB".into());
            }
            let request: CreateSandboxPool = serde_json::from_slice(&bytes)?;
            let key = key(idempotency_key);
            eprintln!("idempotency_key={key}");
            print_json(&client.create_pool(&request, &key).await?)?;
        }
        PoolCommand::Get { id } => print_json(&client.pool(id).await?)?,
        PoolCommand::List { after, limit } => print_json(&client.pools(after, limit).await?)?,
        PoolCommand::Claim {
            id,
            idempotency_key,
        } => {
            let key = key(idempotency_key);
            eprintln!("idempotency_key={key}");
            print_json(&client.claim_pool(id, &key).await?)?;
        }
        PoolCommand::Retire {
            id,
            idempotency_key,
        } => {
            let key = key(idempotency_key);
            eprintln!("idempotency_key={key}");
            print_json(&client.retire_pool(id, &key).await?)?;
        }
    }
    Ok(0)
}
