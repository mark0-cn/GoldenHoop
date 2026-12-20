//! One client owns pairing, installation, reusable service profiles and
//! project-only execution. Nothing here reads the Agent's chat history.
use super::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, path::Path, process::Command as Process};
use zeroize::Zeroizing;
mod install;
mod sync;
mod tools;
mod vault;
pub(super) use tools::AgentServer;

#[derive(clap::Args)]
pub(super) struct Options {
    /// Local profile name. Omit to use the selected default.
    #[arg(long, global = true)]
    profile: Option<String>,
    #[command(subcommand)]
    command: Action,
}

#[derive(Clone, Copy, clap::ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Target {
    Codex,
    ClaudeCode,
    Both,
    None,
}

#[derive(clap::Args)]
struct Setup {
    /// Pairing invitation ID copied from the console. Never supply a token.
    #[arg(long, requires = "project")]
    pair: Option<Uuid>,
    #[arg(long, requires = "pair")]
    project: Option<Uuid>,
    #[arg(long, value_enum, default_value = "codex")]
    client: Target,
    #[arg(long,default_value_t=24,value_parser=clap::value_parser!(u32).range(1..=720))]
    interval_hours: u32,
    /// Start pairing and return the comparison code immediately. Finish with agent confirm.
    #[arg(long, requires = "pair")]
    no_wait: bool,
}
#[derive(Subcommand)]
enum Action {
    /// Install a verified Skill and register the official stdio adapter.
    Setup(Setup),
    /// Pair without changing the local Skill or MCP registration.
    Pair {
        #[arg(long)]
        pair: Uuid,
        #[arg(long)]
        project: Uuid,
        #[arg(long)]
        no_wait: bool,
    },
    /// Finish an approved pending pairing and make the profile the default.
    Confirm,
    /// Select an existing default sandbox for future sessions.
    Use { name: String },
    /// List profile names and expiration times without disclosing credentials.
    Profiles,
    /// Recheck a target, authorization and expiration without starting a sandbox.
    Doctor,
    /// Explicitly connect to the saved target and wake it if authorized.
    Connect,
    /// Start the official, project-bound MCP server on stdio.
    Mcp,
    /// Check CLI, MCP and Skill versions and local differences.
    Check {
        #[arg(long)]
        force: bool,
        #[arg(long)]
        watch: bool,
    },
    /// Install only verified changes. Preserves modified local files.
    Update,
    /// Run one compiled or interpreted command in the selected remote sandbox.
    Exec {
        #[arg(long)]
        key: Option<String>,
        #[arg(long, default_value_t = 120)]
        seconds: u64,
        #[arg(last = true, required = true)]
        argv: Vec<String>,
    },
    /// Save a version. Reuse the same request key and expected version after a lost response.
    Save {
        #[arg(long)]
        key: String,
        #[arg(long)]
        expected_version: i64,
    },
    /// Compare and sync a selected local project directory.
    Sync {
        directory: PathBuf,
        #[arg(long)]
        pull: bool,
        #[arg(long)]
        apply: bool,
    },
    /// One process, one project, only approved remote tools. Reads JSON lines from stdin.
    RemoteOnly,
    /// Start the selected agent with local command and file editing disabled.
    Launch {
        #[arg(value_enum, default_value = "codex")]
        client: Target,
        #[arg(long)]
        dry_run: bool,
        #[arg(last = true)]
        prompt: Vec<String>,
    },
    /// Remove the selected device credential from this user account.
    Logout {
        #[arg(long)]
        pending: bool,
    },
}

#[derive(Clone, Serialize, Deserialize)]
struct Profile {
    endpoint: String,
    installation: Uuid,
    project: Uuid,
    key_id: Uuid,
    ca: Option<String>,
    #[serde(default)]
    agent: Option<Uuid>,
    #[serde(default)]
    expires: Option<chrono::DateTime<chrono::Utc>>,
}
fn hash(b: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(b.as_ref()))
}
fn home() -> CliResult<PathBuf> {
    Ok(
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or("Cannot determine user home")?,
    )
}
fn config() -> CliResult<PathBuf> {
    let dir = std::env::var_os("GOLDENHOOP_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or(home()?.join(".goldenhoop"));
    if !dir.is_absolute() || dir.parent().is_none() {
        return Err("Invalid configuration directory".into());
    }
    fs::create_dir_all(&dir)?;
    if dir.symlink_metadata()?.file_type().is_symlink() {
        return Err("Linked configuration directory".into());
    }
    Ok(dir)
}
fn check_name(name: &str) -> CliResult<()> {
    if name.is_empty()
        || name.len() > 56
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err("Invalid connection profile name".into());
    }
    Ok(())
}
fn persist(path: &Path, data: &[u8]) -> CliResult<()> {
    let parent = path.parent().ok_or("Missing profile parent")?;
    if path
        .symlink_metadata()
        .is_ok_and(|p| !p.is_file() || p.is_symlink())
    {
        return Err("Refusing a linked path".into());
    }
    let mut f = tempfile::NamedTempFile::new_in(parent)?;
    f.write_all(data)?;
    f.as_file_mut().sync_all()?;
    f.persist(path)?;
    Ok(())
}
fn write_json(path: &Path, data: &impl Serialize) -> CliResult<()> {
    persist(path, &serde_json::to_vec_pretty(data)?)
}
fn selected(name: Option<&str>) -> CliResult<String> {
    let name = match name {
        Some(n) => n.to_owned(),
        None => fs::read_to_string(config()?.join("default")).map_err(
            |_| "No paired sandbox. Open Connect Agent in the console and pair this device.",
        )?,
    };
    check_name(&name)?;
    Ok(name)
}
fn path(name: &str, pending: bool) -> CliResult<PathBuf> {
    check_name(name)?;
    Ok(config()?.join(format!(
        "{}-{name}.json",
        if pending { "pending" } else { "profile" }
    )))
}
impl Profile {
    fn read(name: &str, pending: bool) -> CliResult<Self> {
        Ok(serde_json::from_slice(&fs::read(path(name, pending)?)?)?)
    }
    fn target(&self) -> String {
        hash(format!(
            "{}\0{}\0{}\0{}\0{}",
            self.endpoint,
            self.installation,
            self.project,
            self.key_id,
            self.ca.as_deref().unwrap_or_default()
        ))
    }
    fn client(&self) -> CliResult<Client> {
        let secret = vault::load(self)?;
        Ok(Client::with_ca(
            &self.endpoint,
            &secret,
            self.ca.as_deref().map(str::as_bytes),
        )?)
    }
    async fn connect(
        &self,
        client: &Client,
        wake: bool,
        source: &str,
    ) -> CliResult<AgentConnection> {
        let started = std::time::Instant::now();
        let mut first = true;
        loop {
            let c = client
                .agent_connect(self.project, None, wake, source)
                .await?;
            if c.key_id != self.key_id || self.agent.is_some_and(|a| c.agent_id != a) {
                return Err("Agent identity changed".into());
            }
            if !wake || c.binding.state == "running" {
                return Ok(c);
            }
            if !matches!(
                c.binding.state.as_str(),
                "starting" | "resuming" | "preparing"
            ) || started.elapsed().as_secs() > 420
            {
                return Err(
                    "Sandbox is not running. Check the original project before retrying.".into(),
                );
            }
            tokio::time::sleep(Duration::from_millis(if first { 600 } else { 1500 })).await;
            first = false;
        }
    }
}

fn ca_file() -> CliResult<Option<String>> {
    std::env::var_os("GOLDENHOOP_CA_FILE")
        .map(fs::read_to_string)
        .transpose()
        .map_err(Into::into)
}
fn public_http(endpoint: &str, ca: Option<&str>) -> CliResult<reqwest::Client> {
    let url = reqwest::Url::parse(endpoint)?;
    if endpoint.contains('\\')
        || url.host_str().is_none()
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || !(url.scheme() == "https"
            || url.scheme() == "http"
                && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")))
    {
        return Err(
            "Set a trusted HTTPS service root without user information, query or fragment".into(),
        );
    }
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(45));
    if let Some(pem) = ca {
        builder = builder.tls_certs_only([reqwest::Certificate::from_pem(pem.as_bytes())?]);
    }
    Ok(builder.build()?)
}
async fn pair(base: &str, name: &str, id: Uuid, project: Uuid, no_wait: bool) -> CliResult<()> {
    let pending = path(name, true)?;
    let ca = ca_file()?;
    let http = public_http(base, ca.as_deref())?;
    if pending.exists() {
        return Err(
            "An invitation is already pending. Run agent confirm or agent logout --pending.".into(),
        );
    }
    let secret = Zeroizing::new(format!(
        "gha_{}.{}{}",
        id.simple(),
        Uuid::new_v4().simple(),
        Uuid::new_v4().simple()
    ));
    let digest = Sha256::digest(secret.as_bytes());
    let verifier = format!("{digest:x}");
    let endpoint = base.trim_end_matches('/');
    let url = format!("{endpoint}/v1/agent-grants/{id}/claim");
    let res = http
        .post(url)
        .json(&json!({"verifier":verifier}))
        .send()
        .await?
        .error_for_status()?;
    if !res.status().is_success() {
        return Err("Unexpected pairing redirect".into());
    }
    let reply: Value = res.json().await?;
    let code = &hash(digest)[..12];
    let installation: Uuid = serde_json::from_value(reply["installation_id"].clone())?;
    if reply["code"] != code || reply["pairing_id"] != id.to_string() || installation.is_nil() {
        return Err("Pairing challenge mismatch".into());
    }
    let p = Profile {
        endpoint: endpoint.into(),
        installation,
        project,
        key_id: id,
        ca,
        agent: None,
        expires: None,
    };
    vault::save(&p, &secret)?;
    if let Err(e) = write_json(&pending, &p) {
        let _ = vault::remove(&p);
        return Err(e);
    }
    if no_wait {
        print_json(
            &json!({"status":"pending_user_approval","comparison_code":code,"profile":name,"project":project,"next":"agent confirm"}),
        )?;
        return Ok(());
    }
    eprintln!(
        "Compare {code} with the code in the GoldenHoop console and approve the requested scope."
    );
    confirm(name, true).await
}

async fn confirm(name: &str, wait: bool) -> CliResult<()> {
    let mut pending = Profile::read(name, true)?;
    let client = pending.client()?;
    let start = std::time::Instant::now();
    loop {
        match client.health().await {
            Ok(h) if h.installation_id==pending.installation=>break,
            Err(goldenhoop_client::Error::Api(e)) if e.code==ErrorCode::Unauthorized&&wait&&start.elapsed()<Duration::from_secs(560)=>{
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
            _=>return Err("Pairing not confirmed. Verify the installation and approval, then run agent confirm.".into()),
        }
    }
    let state = pending.connect(&client, false, "cli").await?;
    pending.agent = Some(state.agent_id);
    pending.expires = Some(state.expires_at);
    let prior = Profile::read(name, false).ok();
    write_json(&path(name, false)?, &pending)?;
    persist(&config()?.join("default"), name.as_bytes())?;
    fs::remove_file(path(name, true)?)?;
    if let Some(old) = prior
        && old.target() != pending.target()
    {
        vault::remove(&old)?
    }
    print_json(&summary(&state))
}

fn summary(c: &AgentConnection) -> Value {
    json!({"agent_id":c.agent_id,"key_id":c.key_id,"logical_id":c.binding.id,"sandbox_id":c.binding.sandbox_id,
        "generation":c.binding.generation,"state":c.binding.state,"version":c.version,"policy":c.policy,"os":c.os,"environment":c.binding.environment,"persistence":c.binding.persistence,
        "project_root":c.project_root,"expires_at":c.expires_at,"expires_soon":c.expires_at-chrono::Utc::now()<chrono::Duration::hours(24),
        "remaining_runs":c.remaining_runs,"network_revision":c.network_revision})
}
pub(super) async fn run(opts: Options, base: &str) -> CliResult<u8> {
    let profile = opts.profile.as_deref();
    let local = profile.unwrap_or("default");
    check_name(local)?;
    match opts.command {
        Action::Pair {
            pair: id,
            project,
            no_wait,
        } => pair(base, local, id, project, no_wait).await?,
        Action::Confirm => confirm(local, false).await?,
        Action::Setup(o) => {
            install::setup(base, o.client, o.interval_hours, false).await?;
            if let (Some(id), Some(project)) = (o.pair, o.project) {
                pair(base, local, id, project, o.no_wait).await?;
            }
        }
        Action::Use { name } => {
            let p = Profile::read(&name, false)?;
            let state = p.connect(&p.client()?, false, "cli").await?;
            persist(&config()?.join("default"), name.as_bytes())?;
            print_json(&summary(&state))?;
        }
        Action::Profiles => {
            let mut list = vec![];
            for file in fs::read_dir(config()?)? {
                let entry = file?;
                let filename = entry.file_name();
                let Some(name) = filename
                    .to_str()
                    .and_then(|f| f.strip_prefix("profile-"))
                    .and_then(|f| f.strip_suffix(".json"))
                else {
                    continue;
                };
                let p = Profile::read(name, false)?;
                list.push(json!({"profile":name,"project":p.project,"expires_at":p.expires,"default":selected(None).as_deref().ok()==Some(name)}));
            }
            print_json(&list)?
        }
        Action::Logout { pending } => {
            let name = if pending {
                local.to_owned()
            } else {
                selected(profile)?
            };
            let p = Profile::read(&name, pending)?;
            vault::remove(&p)?;
            fs::remove_file(path(&name, pending)?)?;
            if !pending && selected(None).ok() == Some(name) {
                fs::remove_file(config()?.join("default"))?;
            }
            print_json(
                &json!({"local_credential_removed":true,"server_revocation":"Revoke in Agent access"}),
            )?
        }
        Action::Check { force, watch } => return install::check(force, watch).await,
        Action::Update => install::update().await?,
        Action::Launch {
            client,
            dry_run,
            prompt,
        } => return install::launch(client, profile, dry_run, prompt),
        Action::Mcp => mcp::serve_paired(AgentServer::new(opts.profile)).await?,
        Action::RemoteOnly => return tools::remote_only(profile).await,
        command => {
            let p = Profile::read(&selected(profile)?, false)?;
            let c = p.client()?;
            let info = p
                .connect(
                    &c,
                    !matches!(command, Action::Doctor | Action::Save { .. }),
                    "cli",
                )
                .await?;
            match command {
                Action::Doctor | Action::Connect => print_json(&summary(&info))?,
                Action::Exec {
                    argv,
                    key: k,
                    seconds,
                } => {
                    let output = tools::execute(&c, &info, argv, &key(k), seconds).await?;
                    let ok = output["success"] == true;
                    print_json(&output)?;
                    if !ok {
                        return Ok(1);
                    }
                }
                Action::Save {
                    key,
                    expected_version,
                } => {
                    let mut snapshot = info;
                    snapshot.version = expected_version;
                    print_json(&summary(&c.agent_save(&snapshot, &key).await?))?;
                }
                Action::Sync {
                    directory,
                    pull,
                    apply,
                } => print_json(&sync::directory(&c, &info, &directory, pull, apply).await?)?,
                _ => unreachable!(),
            }
        }
    }
    Ok(0)
}
