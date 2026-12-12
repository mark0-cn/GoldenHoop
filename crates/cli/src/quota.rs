//! Compare and replace one installation's admission budget.
use super::*;

#[derive(Subcommand)]
pub(super) enum Action {
    /// Read the effective policy and charges, including pending cleanup.
    Get,
    /// Apply a YAML or JSON file. Use - to read stdin. Requires the bootstrap token.
    Set {
        file: PathBuf,
        /// Refuse to apply the edit to another installation.
        #[arg(long, requires = "revision")]
        installation: Option<Uuid>,
        /// Refuse a concurrent edit since the displayed revision.
        #[arg(long, requires = "installation")]
        revision: Option<u64>,
    },
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    quota: InstallationQuota,
}

pub(super) async fn run(client: &Client, action: Option<Action>) -> CliResult<u8> {
    let current = client.installation_quota().await?;
    let Some(Action::Set {
        file,
        installation,
        revision,
    }) = action
    else {
        print_json(&current)?;
        return Ok(0);
    };
    let mut data = Vec::new();
    if file.as_os_str() == "-" {
        std::io::stdin().take(4097).read_to_end(&mut data)?;
    } else {
        std::fs::File::open(file)?
            .take(4097)
            .read_to_end(&mut data)?;
    }
    if data.len() > 4096 {
        return Err("quota file exceeds 4096 bytes".into());
    }
    let limits = serde_yaml_ng::from_slice::<Config>(&data)?.quota;
    let change = UpdateInstallationQuota {
        installation_id: installation.unwrap_or(current.installation_id),
        expected_revision: revision.unwrap_or(current.revision),
        limits,
    };
    print_json(&client.update_installation_quota(&change).await?)?;
    Ok(0)
}
