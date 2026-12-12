//! Restore both PostgreSQL databases in one disposable, networkless server.
//! No production credentials, host paths or runtime sockets enter the container.
use super::*;

fn docker() -> Command {
    Command::new("docker")
}

fn in_database(id: &str, program: &str, database: &str) -> Command {
    let mut cmd = docker();
    cmd.args(["exec", "-i", id, program, "-U", "postgres", "-d", database]);
    cmd
}

fn restore(root: &Path, id: &str, expected: &Observation) -> CliResult<()> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    // Wait for the final server, not the image entrypoint's temporary server.
    loop {
        if docker()
            .args([
                "exec",
                id,
                "pg_isready",
                "-U",
                "postgres",
                "-h",
                "127.0.0.1",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?
            .success()
        {
            break;
        }
        if std::time::Instant::now() >= deadline {
            return Err("isolated PostgreSQL never became ready".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    for name in ["metadata", "journal"] {
        if !docker()
            .args(["exec", id, "createdb", "-U", "postgres", name])
            .status()?
            .success()
        {
            return Err("failed to initialize rehearsal database".into());
        }
        let file = files::open(&root.join(format!("{name}.dump")))?;
        if !in_database(id, "pg_restore", name)
            .args([
                "--no-owner",
                "--no-privileges",
                "--exit-on-error",
                "--single-transaction",
            ])
            .stdin(file)
            .stderr(Stdio::null())
            .status()?
            .success()
        {
            return Err(format!("isolated restore failed for {name}").into());
        }
    }
    let mut observed: Observation = serde_json::from_str(&query(
        &mut in_database(id, "psql", "metadata"),
        META_QUERY,
    )?)?;
    let journal = query(
        &mut in_database(id, "psql", "journal"),
        &journal_query(expected.installation_id),
    )?;
    observed.journal = Some(format!("{:x}", Sha256::digest(journal.as_bytes())));
    if &observed != expected {
        return Err("recovered metadata or journal differs".into());
    }
    Ok(())
}

pub(super) fn run(root: &Path, pg: &Postgres, expected: &Observation) -> CliResult<()> {
    let image = pg
        .drill_image
        .as_deref()
        .ok_or("set drill_image to a local PostgreSQL image pinned by digest")?;
    let digest = image
        .split_once("@sha256:")
        .map(|(_, s)| s)
        .or_else(|| image.strip_prefix("sha256:"));
    if image.starts_with('-') || !digest.is_some_and(files::valid_id) {
        return Err("drill image must be digest-pinned".into());
    }
    let owner = Uuid::new_v4().to_string();
    let label = format!("dev.goldenhoop.backup-drill={owner}");
    let created = docker()
        .args([
            "create",
            "--pull=never",
            "--network=none",
            "--label",
            &label,
            "--env",
            "POSTGRES_HOST_AUTH_METHOD=trust",
            image,
        ])
        .output()?;
    if !created.status.success() {
        return Err("could not create isolated PostgreSQL container".into());
    }
    let output = String::from_utf8(created.stdout)?;
    let id = output.trim();
    if !files::valid_id(id) {
        return Err("invalid rehearsal container ID".into());
    }
    let result = (|| {
        if !docker()
            .args(["start", id])
            .stdout(Stdio::null())
            .status()?
            .success()
        {
            return Err("could not start rehearsal database".into());
        }
        restore(root, id, expected)
    })();
    let check = docker()
        .args([
            "inspect",
            "--type=container",
            "--format",
            r#"{{index .Config.Labels "dev.goldenhoop.backup-drill"}}"#,
            id,
        ])
        .output()?;
    if !check.status.success() || String::from_utf8(check.stdout)?.trim() != owner {
        return Err(format!("cannot confirm rehearsal ownership for {id}").into());
    }
    if !docker()
        .args(["rm", "-fv", id])
        .stdout(Stdio::null())
        .status()?
        .success()
    {
        return Err(format!("could not collect rehearsal container {id}").into());
    }
    let left = docker()
        .args(["ps", "-aq", "--filter", &format!("label={label}")])
        .output()?;
    if !left.status.success() || !left.stdout.is_empty() {
        return Err("rehearsal cleanup is unconfirmed".into());
    }
    result
}
