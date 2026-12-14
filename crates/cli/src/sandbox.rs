use super::*;

#[derive(Subcommand)]
pub(super) enum SandboxCommand {
    Create {
        #[arg(long)]
        profile: String,
        #[arg(long)]
        image: String,
        #[arg(long, default_value_t = 1800)]
        ttl: u64,
        #[arg(long, default_value_t = 1073741824)]
        memory_bytes: u64,
        #[arg(long, default_value_t = 1000)]
        cpu_millis: u32,
        #[arg(long, default_value_t = 256)]
        pids: u32,
        #[arg(long)]
        gpu_count: Option<u32>,
        #[command(flatten)]
        scope: ScopeArgs,
        #[arg(long)]
        network_policy: Option<PathBuf>,
        #[arg(long)]
        idempotency_key: Option<String>,
    },
    List {
        #[arg(long)]
        after: Option<Uuid>,
        #[arg(long, default_value_t = 100)]
        limit: u32,
    },
    Get {
        id: Uuid,
    },
    Scope {
        id: Uuid,
    },
    IsolatedCreate {
        parent: Uuid,
        #[arg(long)]
        image: Option<String>,
        #[arg(long)]
        ttl: Option<u64>,
        #[arg(long, default_value_t = 1000)]
        cpu_millis: u32,
        #[arg(long, default_value_t = 1073741824)]
        memory_bytes: u64,
        #[arg(long, default_value_t = 256)]
        pids: u32,
        #[command(flatten)]
        scope: ScopeArgs,
        #[arg(long)]
        network_policy: Option<PathBuf>,
        #[arg(long)]
        idempotency_key: Option<String>,
        #[arg(long)]
        no_wait: bool,
    },
    IsolatedList {
        parent: Uuid,
        #[arg(long)]
        after: Option<Uuid>,
        #[arg(long, default_value_t = 100)]
        limit: u32,
    },
    Diagnostics {
        id: Uuid,
    },
    NetworkPolicy {
        id: Uuid,
    },
    NetworkPolicySet {
        id: Uuid,
        #[arg(long)]
        expected_revision: u64,
        #[arg(long)]
        policy: PathBuf,
        #[arg(long)]
        idempotency_key: Option<String>,
        #[arg(long)]
        no_wait: bool,
    },
    Delete {
        id: Uuid,
        #[arg(long)]
        idempotency_key: Option<String>,
    },
    Pause {
        id: Uuid,
        #[arg(long)]
        idempotency_key: Option<String>,
    },
    Resume {
        id: Uuid,
        #[arg(long)]
        idempotency_key: Option<String>,
    },
    Operation {
        id: Uuid,
    },
}

fn read_network_policy(path: PathBuf) -> CliResult<NetworkPolicy> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(64 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > 64 * 1024 {
        return Err("network policy file exceeds 64 KiB".into());
    }
    Ok(serde_json::from_slice(&bytes)?)
}

pub(super) async fn run(client: &Client, command: SandboxCommand) -> CliResult<u8> {
    match command {
        SandboxCommand::Create {
            profile,
            image,
            ttl,
            memory_bytes,
            cpu_millis,
            pids,
            gpu_count,
            scope,
            network_policy,
            idempotency_key,
        } => {
            let mut request = CreateSandbox::new(profile, image);
            request.ttl_seconds = ttl;
            request.resources = ResourceLimits {
                cpu_millis,
                memory_bytes,
                pids,
            };
            request.gpu_count = gpu_count;
            request.child_budget = scope.budget();
            request.feature_limit = scope.features();
            request.required_capabilities = scope.required_capabilities.into_iter().collect();
            if let Some(path) = network_policy {
                request.network = read_network_policy(path)?;
                request
                    .required_capabilities
                    .insert(Capability::NetworkPolicy);
            }
            let key = key(idempotency_key);
            eprintln!("idempotency_key={key}");
            let mut created = client.create(&request, &key).await?;
            // Emit identity before waiting, so a failed observation can be recovered.
            eprintln!(
                "sandbox_id={} operation_id={}",
                created.sandbox.id, created.operation.id
            );
            created.operation = client
                .wait_operation(created.operation.id, Duration::from_secs(60))
                .await?;
            created.sandbox = client.sandbox(created.sandbox.id).await?;
            print_json(&created)?;
        }
        SandboxCommand::Get { id } => print_json(&client.sandbox(id).await?)?,
        SandboxCommand::Scope { id } => print_json(&client.sandbox_scope(id).await?)?,
        SandboxCommand::IsolatedList {
            parent,
            after,
            limit,
        } => print_json(&client.isolated_sessions(parent, after, limit).await?)?,
        SandboxCommand::IsolatedCreate {
            parent,
            image,
            ttl,
            cpu_millis,
            memory_bytes,
            pids,
            scope,
            network_policy,
            idempotency_key,
            no_wait,
        } => {
            let mut request = CreateIsolatedSession {
                image,
                ttl_seconds: ttl,
                resources: ResourceLimits {
                    cpu_millis,
                    memory_bytes,
                    pids,
                },
                child_budget: scope.budget(),
                feature_limit: scope.features(),
                required_capabilities: scope.required_capabilities.into_iter().collect(),
                ..Default::default()
            };
            if let Some(path) = network_policy {
                request.network = Some(read_network_policy(path)?);
                request
                    .required_capabilities
                    .insert(Capability::NetworkPolicy);
            }
            let key = key(idempotency_key);
            eprintln!("idempotency_key={key}");
            let mut created = client
                .create_isolated_session(parent, &request, &key)
                .await?;
            eprintln!(
                "sandbox_id={} operation_id={}",
                created.sandbox.id, created.operation.id
            );
            if !no_wait {
                created.operation = client
                    .wait_operation(created.operation.id, Duration::from_secs(60))
                    .await?;
                created.sandbox = client.sandbox(created.sandbox.id).await?;
                created.scope = client.sandbox_scope(created.sandbox.id).await?;
            }
            print_json(&created)?;
        }
        SandboxCommand::Diagnostics { id } => print_json(&client.diagnostics(id).await?)?,
        SandboxCommand::NetworkPolicy { id } => print_json(&client.network_policy(id).await?)?,
        SandboxCommand::NetworkPolicySet {
            id,
            expected_revision,
            policy,
            idempotency_key,
            no_wait,
        } => {
            let request = SetNetworkPolicy {
                expected_revision,
                policy: read_network_policy(policy)?,
            };
            let key = key(idempotency_key);
            eprintln!("idempotency_key={key}");
            let mut changed = client.set_network_policy(id, &request, &key).await?;
            eprintln!("sandbox_id={id} operation_id={}", changed.operation.id);
            if !no_wait {
                changed.operation = client
                    .wait_operation(changed.operation.id, Duration::from_secs(60))
                    .await?;
            }
            print_json(&changed)?;
        }
        SandboxCommand::List { after, limit } => print_json(&client.list(after, limit).await?)?,
        SandboxCommand::Delete {
            id,
            idempotency_key,
        } => {
            let operation = client.terminate(id, &key(idempotency_key)).await?;
            print_json(
                &client
                    .wait_operation(operation.id, Duration::from_secs(60))
                    .await?,
            )?;
            let sandbox = client.sandbox(id).await?;
            if sandbox.cleanup != CleanupState::Complete
                || !matches!(
                    sandbox.state,
                    SandboxState::Terminated | SandboxState::Failed
                )
            {
                return Err(Error::Protocol("sandbox cleanup is not confirmed").into());
            }
        }
        SandboxCommand::Pause {
            id,
            idempotency_key,
        } => {
            let operation = client.pause(id, &key(idempotency_key)).await?;
            print_json(
                &client
                    .wait_operation(operation.id, Duration::from_secs(60))
                    .await?,
            )?;
        }
        SandboxCommand::Resume {
            id,
            idempotency_key,
        } => {
            let operation = client.resume(id, &key(idempotency_key)).await?;
            print_json(
                &client
                    .wait_operation(operation.id, Duration::from_secs(60))
                    .await?,
            )?;
        }
        SandboxCommand::Operation { id } => print_json(&client.operation(id).await?)?,
    }
    Ok(0)
}
