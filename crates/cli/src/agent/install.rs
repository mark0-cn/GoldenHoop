//! Single-source installer. Load a bounded public manifest, verify every
//! archive entry in memory and publish only a complete, reviewed package.
use super::*;
use chrono::Utc;
use std::{
    collections::{BTreeMap, BTreeSet},
    process::Stdio,
};

const LIMIT: u64 = 32 * 1024 * 1024;
const SKILL: &str = "console/skills/goldenhoop";
#[derive(Serialize, Deserialize, Clone)]
struct File {
    path: String,
    bytes: u64,
    sha256: String,
}
#[derive(Serialize, Deserialize, Clone)]
struct Manifest {
    name: String,
    schema_version: u32,
    version: String,
    bytes: u64,
    sha256: String,
    archive: String,
    files: Vec<File>,
}
#[derive(Serialize, Deserialize)]
struct Installation {
    endpoint: String,
    ca: Option<String>,
    client: Target,
    hours: u32,
    cli: PathBuf,
    binary_sha256: String,
    manifest: Manifest,
    destinations: Vec<PathBuf>,
}
fn installed() -> CliResult<Installation> {
    let record: Installation =
        serde_json::from_slice(&fs::read(config()?.join("installation.json"))?)?;
    if !(1..=720).contains(&record.hours) {
        return Err("Invalid update interval".into());
    }
    record.manifest.validate()?;
    Ok(record)
}
fn root(kind: &str) -> CliResult<PathBuf> {
    let base = match kind {
        "codex" => std::env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .unwrap_or(home()?.join(".codex")),
        _ => std::env::var_os("CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .unwrap_or(home()?.join(".claude")),
    };
    if !base.is_absolute() {
        return Err("Client root must be absolute".into());
    }
    Ok(base.join("skills").join("goldenhoop"))
}
fn clients(target: Target) -> &'static [&'static str] {
    match target {
        Target::Codex => &["codex"],
        Target::ClaudeCode => &["claude"],
        Target::Both => &["codex", "claude"],
        Target::None => &[],
    }
}
fn sha(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}
fn valid_path(name: &str) -> bool {
    name.len() <= 240
        && name.split('/').all(|s| {
            let stem = s.split('.').next().unwrap_or_default().to_ascii_uppercase();
            !s.starts_with('.')
                && !s.ends_with('.')
                && !s.is_empty()
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                && !matches!(stem.as_str(), "AUX" | "NUL" | "CON" | "PRN")
                && !(stem.len() == 4
                    && (stem.starts_with("COM") || stem.starts_with("LPT"))
                    && stem.as_bytes()[3].is_ascii_digit())
        })
}
impl Manifest {
    fn validate(&self) -> CliResult<()> {
        let mut names = BTreeSet::new();
        if self.name != "goldenhoop"
            || self.schema_version != 1
            || self.archive != "bundle.tar"
            || self.version.is_empty()
            || self.version.len() > 80
            || !self
                .version
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".+-".contains(&c))
            || self.bytes == 0
            || self.bytes > LIMIT
            || !sha(&self.sha256)
            || self.files.len() > 256
            || !self.files.iter().all(|f| {
                valid_path(&f.path)
                    && names.insert(f.path.to_ascii_lowercase())
                    && sha(&f.sha256)
                    && f.bytes <= self.bytes
            })
            || !self.files.iter().any(|f| f.path == "SKILL.md")
            || self.files.iter().map(|f| f.bytes).sum::<u64>() > self.bytes
        {
            return Err("Invalid Skill manifest".into());
        }
        Ok(())
    }
    fn unpack(&self, bytes: &[u8]) -> CliResult<BTreeMap<String, Vec<u8>>> {
        self.validate()?;
        if bytes.len() as u64 != self.bytes || hash(bytes) != self.sha256 {
            return Err("Skill archive digest mismatch".into());
        }
        let mut files = BTreeMap::new();
        for entry in tar::Archive::new(bytes).entries()?.raw(true) {
            let mut entry = entry?;
            let path = String::from_utf8(entry.path_bytes().into_owned())?;
            let name = path
                .strip_prefix("goldenhoop/")
                .ok_or("Wrong archive root")?;
            let target = self
                .files
                .iter()
                .find(|f| f.path == name)
                .ok_or("Unexpected Skill entry")?;
            if !entry.header().entry_type().is_file()
                || entry.size() != target.bytes
                || files.contains_key(name)
            {
                return Err("Unexpected entry type, size or duplicate".into());
            }
            let mut contents = vec![];
            entry.read_to_end(&mut contents)?;
            if contents.len() as u64 != target.bytes || hash(&contents) != target.sha256 {
                return Err("Skill file verification failed".into());
            }
            files.insert(name.to_owned(), contents);
        }
        if files.len() != self.files.len() {
            return Err("Incomplete Skill package".into());
        }
        Ok(files)
    }
}
async fn fetch(http: &reqwest::Client, url: &str, max: u64) -> CliResult<Vec<u8>> {
    let mut r = http.get(url).send().await?.error_for_status()?;
    if !r.status().is_success() || r.content_length().is_some_and(|v| v > max) {
        return Err("Unexpected response from verified endpoint".into());
    }
    let mut data = Vec::new();
    while let Some(v) = r.chunk().await? {
        if (data.len() + v.len()) as u64 > max {
            return Err("Download exceeds size limit".into());
        }
        data.extend_from_slice(&v);
    }
    Ok(data)
}
fn inspect(path: &Path) -> CliResult<Option<String>> {
    for p in path.ancestors().filter(|v| v.parent().is_some()) {
        match p.symlink_metadata() {
            Ok(meta) if meta.is_symlink() => {
                return Err("Linked Skill paths are not permitted".into());
            }
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    if !path.exists() {
        return Ok(None);
    }
    if !path.is_file() || path.metadata()?.len() > LIMIT {
        return Err("Unrecognized installed file".into());
    }
    Ok(Some(hash(fs::read(path)?)))
}
fn differences(dir: &Path, m: &Manifest) -> CliResult<Vec<String>> {
    let mut paths = vec![];
    for file in &m.files {
        if inspect(&dir.join(&file.path))?.as_deref() != Some(file.sha256.as_str()) {
            paths.push(file.path.clone());
        }
    }
    Ok(paths)
}
fn preflight(dir: &Path, next: &Manifest, prior: Option<&Manifest>) -> CliResult<()> {
    for f in &next.files {
        if let Some(digest) = inspect(&dir.join(&f.path))?
            && digest != f.sha256
            && !prior.is_some_and(|old| {
                old.files
                    .iter()
                    .any(|v| v.path == f.path && v.sha256 == digest)
            })
        {
            return Err(format!(
                "Local customization preserved: {}. Review before installing.",
                f.path
            )
            .into());
        }
    }
    Ok(())
}
fn publish(
    dir: &Path,
    manifest: &Manifest,
    files: &BTreeMap<String, Vec<u8>>,
    prior: Option<&Manifest>,
) -> CliResult<()> {
    preflight(dir, manifest, prior)?;
    let mut backups = Vec::new();
    let result: CliResult<()> = (|| {
        for (name, bytes) in files {
            let file = dir.join(name);
            if inspect(&file)?.is_some_and(|v| v == hash(bytes)) {
                continue;
            }
            fs::create_dir_all(file.parent().ok_or("Missing parent")?)?;
            let old = if file.exists() {
                Some(fs::read(&file)?)
            } else {
                None
            };
            if let Some(old) = &old
                && !prior.is_some_and(|m| {
                    m.files
                        .iter()
                        .any(|f| f.path == *name && f.sha256 == hash(old))
                })
            {
                return Err("Local Skill changed during installation".into());
            }
            persist(&file, bytes)?;
            backups.push((file, old, hash(bytes)));
        }
        if !differences(dir, manifest)?.is_empty() {
            return Err("Installed Skill files did not verify".into());
        }
        Ok(())
    })();
    if result.is_err() {
        for (file, previous, digest) in backups.into_iter().rev() {
            if inspect(&file)? != Some(digest) {
                continue;
            }
            if let Some(old) = previous {
                persist(&file, &old)?
            } else {
                fs::remove_file(file)?
            }
        }
    }
    result
}

fn client_program(kind: &str) -> Process {
    let mut cmd = Process::new(if cfg!(windows) {
        format!("{kind}.cmd")
    } else {
        kind.to_owned()
    });
    cmd.env_remove("GOLDENHOOP_API_TOKEN").stdin(Stdio::null());
    cmd
}
fn register(kind: &str, cli: &Path, previous: Option<&Path>) -> CliResult<()> {
    let target = cli.to_str().ok_or("Non-UTF-8 CLI path")?;
    let mut check = client_program(kind);
    check.args(["mcp", "get", "goldenhoop"]);
    if kind == "codex" {
        check.arg("--json");
    }
    let result = check.output()?;
    if result.status.success() {
        let info = String::from_utf8_lossy(&result.stdout);
        let existing = if kind == "codex" {
            let v: Value = serde_json::from_slice(&result.stdout)?;
            if v["transport"]["args"] != json!(["agent", "mcp"]) {
                return Err("An unmanaged GoldenHoop MCP configuration already exists".into());
            }
            PathBuf::from(
                v["transport"]["command"]
                    .as_str()
                    .ok_or("Existing tool has no executable")?,
            )
        } else if info.contains(target) && info.contains("agent mcp") {
            return Ok(());
        } else {
            return Err(
                "Existing MCP configuration preserved. Review the registered command.".into(),
            );
        };
        if existing == cli {
            return Ok(());
        }
        if Some(existing.as_path()) != previous {
            return Err("Existing GoldenHoop MCP configuration preserved".into());
        }
    }
    let mut add = client_program(kind);
    add.args(["mcp", "add"]);
    if kind == "claude" {
        add.args(["--scope", "user", "--transport", "stdio"]);
    }
    let result = add
        .args(["goldenhoop", "--", target, "agent", "mcp"])
        .output()?;
    if !result.status.success() {
        return Err(format!("Could not register GoldenHoop with {kind}").into());
    }
    Ok(())
}

fn stage_cli(src: &Path) -> CliResult<(PathBuf, String)> {
    let data = fs::read(src)?;
    let digest = hash(&data);
    let bin = config()?.join("bin").join(&digest[..16]);
    fs::create_dir_all(&bin)?;
    let cli = bin.join(if cfg!(windows) {
        "goldenhoop.exe"
    } else {
        "goldenhoop"
    });
    if !cli.exists() {
        let mut file = tempfile::NamedTempFile::new_in(&bin)?;
        file.write_all(&data)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.as_file()
                .set_permissions(fs::Permissions::from_mode(0o700))?;
        }
        file.as_file_mut().sync_all()?;
        file.persist_noclobber(&cli)?;
    }
    if cli.symlink_metadata()?.is_symlink() || hash(fs::read(&cli)?) != digest {
        return Err("Installed executable failed verification".into());
    }
    Ok((cli, digest))
}

pub(super) async fn setup(base: &str, target: Target, hours: u32, update: bool) -> CliResult<()> {
    let endpoint = base.trim_end_matches('/').to_owned();
    let old = installed().ok().filter(|i| i.endpoint == endpoint);
    let ca = if update {
        old.as_ref().and_then(|i| i.ca.clone())
    } else {
        ca_file()?
    };
    let http = public_http(&endpoint, ca.as_deref())?;
    let manifest: Manifest = serde_json::from_slice(
        &fetch(
            &http,
            &format!("{endpoint}/{SKILL}/manifest.json"),
            128 * 1024,
        )
        .await?,
    )?;
    manifest.validate()?;
    let destinations = clients(target)
        .iter()
        .map(|n| root(n))
        .collect::<CliResult<Vec<_>>>()?;
    let prior = old.as_ref().map(|v| &v.manifest);
    let mut download = false;
    for d in &destinations {
        preflight(d, &manifest, prior)?;
        download |= !differences(d, &manifest)?.is_empty();
    }
    if download {
        let files = manifest.unpack(
            &fetch(
                &http,
                &format!("{endpoint}/{SKILL}/bundle.tar"),
                manifest.bytes,
            )
            .await?,
        )?;
        for dir in &destinations {
            publish(dir, &manifest, &files, prior)?
        }
    }
    let mut current = std::env::current_exe()?;
    let mut staged = None;
    if update
        && let Some((url, sha, size)) = binary(&http, &endpoint).await?
        && hash(fs::read(&current)?) != sha
    {
        let bytes = fetch(&http, &url, size).await?;
        if hash(&bytes) != sha || bytes.len() as u64 != size {
            return Err("CLI update digest mismatch".into());
        }
        let mut temp = tempfile::NamedTempFile::new_in(config()?)?;
        temp.write_all(&bytes)?;
        current = temp.path().to_owned();
        staged = Some(temp);
    }
    let (cli, binary_sha256) = stage_cli(&current)?;
    drop(staged);
    for kind in clients(target) {
        register(kind, &cli, old.as_ref().map(|v| v.cli.as_path()))?
    }
    let receipt = Installation {
        endpoint,
        ca,
        client: target,
        hours,
        cli,
        binary_sha256,
        manifest,
        destinations,
    };
    let path = config()?.join("installation.json");
    write_json(&path, &receipt)?;
    print_json(
        &json!({"installed":true,"cli":receipt.cli,"skill_files":receipt.manifest.files.len(),"bundle_downloads":u8::from(download),
        "skill_sha256":receipt.manifest.sha256,"interval_hours":hours,"mcp_clients":clients(target),"reload_client":true}),
    )
}

async fn binary(http: &reqwest::Client, base: &str) -> CliResult<Option<(String, String, u64)>> {
    let os = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "windows-x86_64",
        ("linux", "x86_64") => "linux-x86_64",
        _ => return Ok(None),
    };
    let res = http
        .get(format!("{base}/console/clients/manifest.json"))
        .send()
        .await?;
    // Older deployments route unknown console assets through authentication.
    // Never send a bearer to discover a public download.
    if matches!(res.status().as_u16(), 401 | 404) {
        return Ok(None);
    }
    if !res.status().is_success() || res.content_length().is_none_or(|size| size > 32768) {
        return Err("Invalid client distribution".into());
    }
    let data: Value = res.json().await?;
    let Some(info) = data.get(os) else {
        return Ok(None);
    };
    let sha = info["sha256"]
        .as_str()
        .filter(|s| self::sha(s))
        .ok_or("Missing client digest")?;
    let size = info["bytes"]
        .as_u64()
        .filter(|n| (1..=256 * 1024 * 1024).contains(n))
        .ok_or("Invalid client package size")?;
    Ok(Some((
        format!("{base}/console/clients/{os}"),
        sha.to_owned(),
        size,
    )))
}
pub(super) async fn update() -> CliResult<()> {
    let record = installed()?;
    setup(&record.endpoint, record.client, record.hours, true).await
}

fn cache_file(dir: &Path, base: &str) -> CliResult<PathBuf> {
    let state = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("XDG_STATE_HOME"))
        .map(PathBuf::from)
        .unwrap_or(home()?.join(".local/state"));
    if !state.is_absolute() {
        return Err("State directory must be absolute".into());
    }
    let root = dir.canonicalize()?;
    let value = root.to_str().ok_or("Invalid skill path")?;
    let value = value.strip_prefix(r"\\?\").unwrap_or(value);
    let key = hash(format!("{base}\0{value}"));
    let parent = state.join("goldenhoop");
    fs::create_dir_all(&parent)?;
    Ok(parent.join(format!("skill-{key}.json")))
}
fn period(record: &Installation) -> CliResult<u32> {
    let hours = std::env::var("GOLDENHOOP_SKILL_CHECK_HOURS")
        .ok()
        .map(|v| v.parse::<u32>())
        .transpose()?
        .unwrap_or(record.hours);
    if !(1..=720).contains(&hours) {
        return Err("Use an interval between 1 and 720 hours".into());
    }
    Ok(hours)
}
async fn once(force: bool) -> CliResult<(Value, u64)> {
    let installed = installed()?;
    let hours = period(&installed)?;
    let dir = installed.destinations.first().ok_or("No installed skill")?;
    let http = public_http(&installed.endpoint, installed.ca.as_deref())?;
    let cache = cache_file(dir, &installed.endpoint)?;
    let mut stored: Value = fs::read(&cache)
        .ok()
        .and_then(|s| serde_json::from_slice(&s).ok())
        .unwrap_or(Value::Null);
    let now = Utc::now().timestamp();
    let mut checked = stored["checked"]
        .as_i64()
        .filter(|v| *v > 0 && *v <= now)
        .unwrap_or_default();
    let interval = i64::from(hours) * 3600;
    let prior = serde_json::from_value::<Manifest>(stored["manifest"].clone())
        .ok()
        .filter(|v| v.validate().is_ok());
    let due = force
        || prior.is_none()
        || checked + interval <= now
        || !stored["client_checked"].is_boolean();
    if due {
        let mut req = http.get(format!("{}/{SKILL}/manifest.json", installed.endpoint));
        let tag = stored["etag"]
            .as_str()
            .filter(|v| v.len() == 66 && v.starts_with('"') && v.ends_with('"') && sha(&v[1..65]));
        if let Some(v) = tag
            && prior.is_some()
        {
            req = req.header("if-none-match", v);
        }
        let res = req.send().await?;
        let etag = res
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let manifest = if res.status().as_u16() == 304 && tag.is_some() && etag.as_deref() == tag {
            prior.ok_or("Unverified cache")?
        } else {
            if res.status() != 200 || res.content_length().is_none_or(|n| n > 128 * 1024) {
                return Err("Unverified public Skill manifest".into());
            }
            let m: Manifest = res.json().await?;
            m.validate()?;
            m
        };
        let binary = binary(&http, &installed.endpoint).await?;
        let changed = installed.manifest.sha256 != manifest.sha256;
        stored = json!({"manifest":manifest,"etag":etag,"pending":changed,"checked":now,
            "client_checked":true,"cli_sha256":binary.map(|x|x.1)});
        checked = now;
    }
    let m: Manifest = serde_json::from_value(stored["manifest"].clone())?;
    m.validate()?;
    let mut files = BTreeSet::new();
    for root in &installed.destinations {
        files.extend(differences(root, &m)?);
    }
    let cli = stored["cli_sha256"]
        .as_str()
        .map(|v| v != installed.binary_sha256);
    let local_cli = hash(fs::read(&installed.cli)?) == installed.binary_sha256;
    let status = if cli == Some(true) || installed.manifest.sha256 != m.sha256 {
        "update_available"
    } else if !files.is_empty() || !local_cli {
        "different"
    } else {
        "current"
    };
    if due {
        for root in &installed.destinations {
            write_json(&cache_file(root, &installed.endpoint)?, &stored)?;
        }
    }
    Ok((
        json!({"status":status,"checked_now":due,"interval_hours":hours,"next_check_at":chrono::DateTime::from_timestamp(checked+interval,0),
        "changed_files":files,"cli_and_mcp_update":cli,"local_cli_matches":local_cli,"skill_sha256":m.sha256}),
        (checked + interval - now).max(1) as u64,
    ))
}

pub(super) async fn check(mut force: bool, watch: bool) -> CliResult<u8> {
    loop {
        let (message, delay) = match once(force).await {
            Ok(v) => v,
            Err(e) if watch => {
                eprintln!("Update check failed: {e}");
                (json!({"status":"unavailable"}), 300)
            }
            Err(e) => return Err(e),
        };
        print_json(&message)?;
        if !watch {
            return Ok(if message["status"] == "current" {
                0
            } else {
                10
            });
        }
        force = false;
        tokio::time::sleep(Duration::from_secs(delay)).await;
    }
}
pub(super) async fn background_check() -> Option<Value> {
    if !config().ok()?.join("installation.json").is_file() {
        return None;
    }
    let result = tokio::time::timeout(Duration::from_secs(12), once(false)).await;
    match result {
        Ok(Ok((data, _))) => Some(data),
        _ => Some(json!({"status":"unavailable"})),
    }
}

pub(super) fn launch(
    client: Target,
    profile: Option<&str>,
    dry: bool,
    prompt: Vec<String>,
) -> CliResult<u8> {
    let record = installed()?;
    if hash(fs::read(&record.cli)?) != record.binary_sha256 {
        return Err("Unverified MCP launcher".into());
    }
    let cli = record.cli.to_str().ok_or("Invalid MCP path")?;
    let mut mcp_args = vec!["agent", "mcp"];
    if let Some(p) = profile {
        check_name(p)?;
        mcp_args.extend(["--profile", p]);
    }
    let program = match client {
        Target::Codex => "codex",
        Target::ClaudeCode => "claude",
        _ => return Err("Select codex or claude-code".into()),
    };
    let args: Vec<String> = if program == "codex" {
        vec![
            "exec".into(),
            "--ignore-user-config".into(),
            "--skip-git-repo-check".into(),
            "--ephemeral".into(),
            "--sandbox".into(),
            "read-only".into(),
            "--disable".into(),
            "shell_tool".into(),
            "--disable".into(),
            "unified_exec".into(),
            "-c".into(),
            "approval_policy=\"never\"".into(),
            "-c".into(),
            format!(
                "mcp_servers.goldenhoop.command={}",
                serde_json::to_string(cli)?
            ),
            "-c".into(),
            format!(
                "mcp_servers.goldenhoop.args={}",
                serde_json::to_string(&mcp_args)?
            ),
            "-c".into(),
            "mcp_servers.goldenhoop.required=true".into(),
            "-".into(),
        ]
    } else {
        vec![
            "--print".into(),
            "--tools".into(),
            String::new(),
            "--strict-mcp-config".into(),
            "--mcp-config".into(),
            json!({"mcpServers":{"goldenhoop":{"command":cli,"args":mcp_args}}}).to_string(),
        ]
    };
    if dry {
        print_json(&json!({"program":program,"args":args}))?;
        return Ok(0);
    }
    if prompt.is_empty() {
        return Err("Provide a remote development task after --".into());
    }
    let empty = tempfile::tempdir()?;
    let mut child = client_program(program)
        .args(&args)
        .current_dir(empty.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()?;
    writeln!(
        child.stdin.take().ok_or("Missing agent stdin")?,
        "Only use the paired GoldenHoop tools for project operations. Stop if the remote target is unavailable. {}",
        prompt.join(" ")
    )?;
    Ok(if child.wait()?.success() { 0 } else { 1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> (Manifest, Vec<u8>) {
        let content = b"# GoldenHoop";
        let mut t = tar::Builder::new(Vec::new());
        let mut h = tar::Header::new_gnu();
        h.set_size(content.len() as u64);
        h.set_mode(0o644);
        t.append_data(&mut h, "goldenhoop/SKILL.md", &content[..])
            .unwrap();
        let bytes = t.into_inner().unwrap();
        (
            Manifest {
                name: "goldenhoop".into(),
                schema_version: 1,
                version: "1.0".into(),
                archive: "bundle.tar".into(),
                bytes: bytes.len() as u64,
                sha256: hash(&bytes),
                files: vec![File {
                    path: "SKILL.md".into(),
                    bytes: content.len() as u64,
                    sha256: hash(content),
                }],
            },
            bytes,
        )
    }

    #[test]
    fn checks_both_tar_and_member_digests_before_install() {
        let (mut m, mut bytes) = sample();
        assert_eq!(m.unpack(&bytes).unwrap()["SKILL.md"], b"# GoldenHoop");
        bytes[512] ^= 1;
        assert!(m.unpack(&bytes).is_err());
        m.sha256 = hash(&bytes);
        assert!(m.unpack(&bytes).is_err());
    }

    #[test]
    fn rejects_ambiguous_names_and_undeclared_files() {
        let (mut m, bytes) = sample();
        let mut file = m.files[0].clone();
        for name in [
            "../x",
            "/x",
            r"a\b",
            "nul.txt",
            "links/COM1",
            "a//b",
            ".config",
            "skill.md",
            "x.",
            "C:/x",
        ] {
            file.path = name.to_owned();
            m.files.push(file.clone());
            assert!(m.validate().is_err(), "{name}");
            m.files.pop();
        }
        file.path = "workflows/files.md".into();
        m.files.push(file);
        assert!(m.unpack(&bytes).is_err());
    }
}
