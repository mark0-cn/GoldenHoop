use super::*;

#[derive(Subcommand)]
pub(super) enum TemplateCommand {
    Allocate {
        id: Uuid,
        #[arg(long)]
        version: Uuid,
        #[arg(long)]
        idempotency_key: Option<String>,
        #[arg(long)]
        no_wait: bool,
    },
    Allocation {
        sandbox: Uuid,
    },
    Create {
        name: String,
        #[arg(long)]
        idempotency_key: Option<String>,
    },
    Get {
        id: Uuid,
    },
    List {
        #[arg(long)]
        after: Option<Uuid>,
        #[arg(long, default_value_t = 100)]
        limit: u32,
    },
    Publish {
        id: Uuid,
        /// JSON PublishTemplateVersion with source, defaults and expected current.
        #[arg(long)]
        request: PathBuf,
        #[arg(long)]
        idempotency_key: Option<String>,
        #[arg(long)]
        no_wait: bool,
    },
    Version {
        id: Uuid,
        version: Uuid,
    },
    Versions {
        id: Uuid,
        #[arg(long)]
        after: Option<Uuid>,
        #[arg(long, default_value_t = 100)]
        limit: u32,
    },
    Retire {
        id: Uuid,
        #[arg(long)]
        idempotency_key: Option<String>,
        #[arg(long)]
        no_wait: bool,
    },
    RetireVersion {
        id: Uuid,
        version: Uuid,
        #[arg(long)]
        idempotency_key: Option<String>,
        #[arg(long)]
        no_wait: bool,
    },
}

pub(super) async fn run(client: &Client, command: TemplateCommand) -> CliResult<u8> {
    match command {
        TemplateCommand::Allocate {
            id,
            version,
            idempotency_key,
            no_wait,
        } => {
            let key = key(idempotency_key);
            eprintln!("idempotency_key={key}");
            let created = client
                .allocate_template_version(
                    id,
                    &AllocateTemplateVersion {
                        version_id: version,
                    },
                    &key,
                )
                .await?;
            eprintln!(
                "template_id={id} version_id={version} sandbox_id={} operation_id={}",
                created.sandbox.id, created.operation.id
            );
            if let Some(startup) = &created.startup {
                eprintln!("startup_execution_id={}", startup.id);
            }
            if no_wait {
                print_json(&created)?;
            } else {
                client
                    .wait_operation(created.operation.id, Duration::from_secs(300))
                    .await?;
                let value = client.template_allocation(created.sandbox.id).await?;
                let now_millis = i64::try_from(
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)?
                        .as_millis(),
                )?;
                if value.template_id != id
                    || value.version_id != version
                    || value.version_sha256 != created.version_sha256
                    || value.operation.id != created.operation.id
                    || value.operation.state != OperationState::Succeeded
                    || value.sandbox.state != SandboxState::Running
                    || value.sandbox.cleanup != CleanupState::Pending
                    || value.sandbox.expires_at.timestamp_millis() <= now_millis
                    || value.startup.as_ref().map(|startup| startup.id)
                        != created.startup.as_ref().map(|startup| startup.id)
                    || value.startup.as_ref().is_some_and(|startup| {
                        !matches!(
                            startup.state,
                            ExecutionState::Running | ExecutionState::Succeeded
                        )
                    })
                {
                    return Err(Error::Protocol(
                        "original template target is not confirmed Running",
                    )
                    .into());
                }
                print_json(&value)?;
            }
        }
        TemplateCommand::Allocation { sandbox } => {
            print_json(&client.template_allocation(sandbox).await?)?
        }
        TemplateCommand::Create {
            name,
            idempotency_key,
        } => {
            let key = key(idempotency_key);
            eprintln!("idempotency_key={key}");
            let result = client
                .create_template(&CreateTemplate { name }, &key)
                .await?;
            eprintln!(
                "template_id={} operation_id={}",
                result.template.id, result.operation.id
            );
            print_json(&result)?;
        }
        TemplateCommand::Get { id } => print_json(&client.template(id).await?)?,
        TemplateCommand::List { after, limit } => {
            print_json(&client.list_templates(after, limit).await?)?
        }
        TemplateCommand::Version { id, version } => {
            print_json(&client.template_version(id, version).await?)?
        }
        TemplateCommand::Versions { id, after, limit } => {
            print_json(&client.list_template_versions(id, after, limit).await?)?
        }
        TemplateCommand::Publish {
            id,
            request,
            idempotency_key,
            no_wait,
        } => {
            let mut data = Vec::new();
            std::fs::File::open(request)?
                .take(131_073)
                .read_to_end(&mut data)?;
            if data.len() > 131_072 {
                return Err("template publication request exceeds size limit".into());
            }
            let request: PublishTemplateVersion = serde_json::from_slice(&data)?;
            let key = key(idempotency_key);
            eprintln!("idempotency_key={key}");
            let created = client.publish_template_version(id, &request, &key).await?;
            eprintln!(
                "template_id={id} version_id={} operation_id={}",
                created.version.id, created.operation.id
            );
            if no_wait {
                print_json(&created)?;
            } else {
                client
                    .wait_operation(created.operation.id, Duration::from_secs(300))
                    .await?;
                let value = client.template_version(id, created.version.id).await?;
                if value.state != TemplateVersionState::Ready {
                    return Err(Error::Protocol(
                        "template version is not validated Ready after publication",
                    )
                    .into());
                }
                print_json(&value)?;
            }
        }
        TemplateCommand::Retire {
            id,
            idempotency_key,
            no_wait,
        } => {
            let key = key(idempotency_key);
            eprintln!("idempotency_key={key}");
            let op = client.retire_template(id, &key).await?;
            eprintln!("template_id={id} operation_id={}", op.id);
            if no_wait {
                print_json(&op)?;
            } else {
                client
                    .wait_operation(op.id, Duration::from_secs(300))
                    .await?;
                let value = client.template(id).await?;
                if value.state != TemplateState::Retired {
                    return Err(Error::Protocol("template retirement is not confirmed").into());
                }
                print_json(&value)?;
            }
        }
        TemplateCommand::RetireVersion {
            id,
            version,
            idempotency_key,
            no_wait,
        } => {
            let key = key(idempotency_key);
            eprintln!("idempotency_key={key}");
            let op = client.retire_template_version(id, version, &key).await?;
            eprintln!(
                "template_id={id} version_id={version} operation_id={}",
                op.id
            );
            if no_wait {
                print_json(&op)?;
            } else {
                client
                    .wait_operation(op.id, Duration::from_secs(300))
                    .await?;
                let value = client.template_version(id, version).await?;
                if value.state != TemplateVersionState::Closed {
                    return Err(Error::Protocol("template version closure is not confirmed").into());
                }
                print_json(&value)?;
            }
        }
    }
    Ok(0)
}
