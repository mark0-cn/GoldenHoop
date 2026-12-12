use super::*;

#[derive(Subcommand)]
pub(super) enum FilesystemCommand {
    Files {
        sandbox: Uuid,
        #[arg(default_value = ".")]
        path: String,
    },
    FilePut {
        sandbox: Uuid,
        local: PathBuf,
        remote: String,
    },
    /// Download atomically; an existing destination is never overwritten.
    FileGet {
        sandbox: Uuid,
        remote: String,
        local: PathBuf,
    },
    FileRemove {
        sandbox: Uuid,
        path: String,
    },
}

pub(super) async fn run(client: &Client, command: FilesystemCommand) -> CliResult<u8> {
    match command {
        FilesystemCommand::Files { sandbox, path } => {
            print_json(&client.list_files(sandbox, &path).await?)?
        }
        FilesystemCommand::FilePut {
            sandbox,
            local,
            remote,
        } => {
            let mut data = Vec::new();
            std::fs::File::open(local)?
                .take(16 * 1024 * 1024 + 1)
                .read_to_end(&mut data)?;
            client.write_file(sandbox, &remote, &data).await?;
        }
        FilesystemCommand::FileGet {
            sandbox,
            remote,
            local,
        } => {
            let data = client.read_file(sandbox, &remote, 16 * 1024 * 1024).await?;
            let parent = local
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| std::path::Path::new("."));
            let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
            temporary.write_all(&data)?;
            temporary.as_file().sync_all()?;
            temporary
                .persist_noclobber(local)
                .map_err(|error| error.error)?;
        }
        FilesystemCommand::FileRemove { sandbox, path } => {
            client.remove_file(sandbox, &path).await?
        }
    }
    Ok(0)
}
