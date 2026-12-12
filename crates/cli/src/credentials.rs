use super::*;

#[derive(Subcommand)]
pub(super) enum CredentialCommand {
    List {
        sandbox: Uuid,
    },
    Get {
        sandbox: Uuid,
        id: Uuid,
    },
    Put {
        sandbox: Uuid,
        id: Uuid,
        request: PathBuf,
    },
    Revoke {
        sandbox: Uuid,
        id: Uuid,
    },
    Ca {
        sandbox: Uuid,
    },
}

pub(super) async fn run(client: &Client, command: CredentialCommand) -> CliResult<u8> {
    match command {
        CredentialCommand::List { sandbox } => print_json(&client.credentials(sandbox).await?)?,
        CredentialCommand::Get { sandbox, id } => {
            print_json(&client.credential(sandbox, id).await?)?
        }
        CredentialCommand::Revoke { sandbox, id } => {
            print_json(&client.revoke_credential(sandbox, id).await?)?
        }
        CredentialCommand::Ca { sandbox } => print_json(&client.credential_ca(sandbox).await?)?,
        CredentialCommand::Put {
            sandbox,
            id,
            request,
        } => {
            let mut bytes = zeroize::Zeroizing::new(Vec::new());
            std::fs::File::open(request)?
                .take(256 * 1024 + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() > 256 * 1024 {
                return Err("credential request exceeds 256 KiB".into());
            }
            let request: WriteCredential =
                serde_json::from_slice(&bytes).map_err(|_| "invalid credential request")?;
            print_json(&client.put_credential(sandbox, id, &request).await?)?;
        }
    }
    Ok(0)
}
