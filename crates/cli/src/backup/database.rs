//! Read durable identity and unsettled work independently of the running API.
use super::*;
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::process::{Command, Stdio};
mod rehearsal;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Postgres {
    metadata_service: String,
    journal_service: String,
    drill_image: Option<String>,
}

#[derive(Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(deny_unknown_fields)]
pub(super) struct Observation {
    pub(super) installation_id: Uuid,
    schema_version: String,
    unfinished_operations: Vec<String>,
    uncollected_sandboxes: Vec<String>,
    pub(super) artifact_backend: Option<String>,
    pub(super) available_artifacts: BTreeMap<Uuid, String>,
    journal: Option<String>,
}

fn standalone(path: &Path) -> CliResult<()> {
    if !path.is_absolute() {
        return Err("use an absolute SQLite file path".into());
    }
    files::open(path)?;
    for suffix in ["-wal", "-journal", "-shm"] {
        let mut sidecar = path.as_os_str().to_os_string();
        sidecar.push(suffix);
        match fs::symlink_metadata(&sidecar) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
            Ok(_) => return Err("stop all SQLite writers and checkpoint the database first".into()),
        }
    }
    Ok(())
}

pub(super) async fn sqlite(path: &Path) -> CliResult<Observation> {
    standalone(path)?;
    let options = SqliteConnectOptions::new()
        .filename(path)
        .read_only(true)
        .immutable(true);
    let mut db = SqliteConnection::connect_with(&options).await?;
    let check: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(&mut db)
        .await?;
    if check != "ok" {
        return Err("SQLite integrity check failed".into());
    }
    let id: String = sqlx::query_scalar("SELECT value FROM meta WHERE key='installation_id'")
        .fetch_one(&mut db)
        .await?;
    let retained: Vec<(String, String)> = sqlx::query_as(
        "SELECT id, json_extract(payload,'$.sha256') FROM artifacts WHERE state='available'",
    )
    .fetch_all(&mut db)
    .await?;
    let mut available_artifacts = BTreeMap::new();
    for (id, digest) in retained {
        available_artifacts.insert(Uuid::parse_str(&id)?, digest);
    }
    let observation = Observation {
        installation_id: Uuid::parse_str(&id)?,
        schema_version: sqlx::query_scalar("SELECT value FROM meta WHERE key='schema_version'")
            .fetch_one(&mut db)
            .await?,
        unfinished_operations: sqlx::query_scalar(
            "SELECT id FROM operations WHERE state IN ('pending','running') ORDER BY id",
        )
        .fetch_all(&mut db)
        .await?,
        uncollected_sandboxes: sqlx::query_scalar(
            "SELECT id FROM sandboxes WHERE cleanup<>'complete' ORDER BY id",
        )
        .fetch_all(&mut db)
        .await?,
        artifact_backend: sqlx::query_scalar("SELECT value FROM meta WHERE key='artifact_backend'")
            .fetch_optional(&mut db)
            .await?,
        available_artifacts,
        journal: None,
    };
    db.close().await?;
    Ok(observation)
}

const META_QUERY: &str = "SELECT json_build_object(
    'installation_id',installation_id,'schema_version',schema_version::text,
    'artifact_backend',(SELECT value FROM goldenhoop_control.meta WHERE key='artifact_backend'),
    'available_artifacts',coalesce((SELECT json_object_agg(id,payload::json->>'sha256')
        FROM goldenhoop_control.artifacts WHERE state='available'),'{}'::json),
    'unfinished_operations',ARRAY(SELECT id FROM goldenhoop_control.operations WHERE state IN ('pending','running') ORDER BY id),
    'uncollected_sandboxes',ARRAY(SELECT id FROM goldenhoop_control.sandboxes WHERE cleanup<>'complete' ORDER BY id))
    FROM goldenhoop_control.metadata WHERE singleton";

fn journal_query(id: Uuid) -> String {
    // The only interpolated input is a typed UUID. Preserve the phase and
    // generation of every dispatch so a restore cannot pass by row count alone.
    format!(
        "SELECT coalesce(json_agg(json_build_array(namespace_uid,sandbox_id,generation,phase)
        ORDER BY namespace_uid,sandbox_id,generation),'[]'::json)::text
        FROM goldenhoop_kube_allocations_v1 WHERE installation_id='{id}'"
    )
}

fn query(cmd: &mut Command, statement: &str) -> CliResult<String> {
    let output = cmd
        .args(["-X", "-w", "-qAt", "-v", "ON_ERROR_STOP=1", "-c", statement])
        .output()?;
    if !output.status.success() {
        return Err("could not read PostgreSQL recovery identity".into());
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

fn service(tool: &str, name: &str) -> CliResult<Command> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err("expected a libpq service name, without connection credentials".into());
    }
    let mut cmd = Command::new(tool);
    cmd.arg(format!("--dbname=service={name}"))
        .env("PGCONNECT_TIMEOUT", "10");
    Ok(cmd)
}

pub(super) async fn observe(config: &Config) -> CliResult<Observation> {
    let result = if let Some(path) = &config.sqlite {
        sqlite(path).await?
    } else {
        let pg = config
            .postgres
            .as_ref()
            .ok_or("missing PostgreSQL services")?;
        let mut meta: Observation = serde_json::from_str(&query(
            &mut service("psql", &pg.metadata_service)?,
            META_QUERY,
        )?)?;
        let entries = query(
            &mut service("psql", &pg.journal_service)?,
            &journal_query(config.installation_id),
        )?;
        meta.journal = Some(format!("{:x}", Sha256::digest(entries.as_bytes())));
        meta
    };
    if result.installation_id != config.installation_id {
        return Err("database installation UUID differs from plan".into());
    }
    Ok(result)
}

pub(super) async fn capture(config: &Config, root: &Path) -> CliResult<()> {
    if let Some(source) = &config.sqlite {
        let target = root.join("metadata.sqlite");
        standalone(source)?;
        files::copy_file(source, &target)?;
        if files::digest(source)? != files::digest(&target)? {
            return Err("SQLite changed during capture".into());
        }
    } else if let Some(pg) = &config.postgres {
        for (name, db) in [
            ("metadata.dump", &pg.metadata_service),
            ("journal.dump", &pg.journal_service),
        ] {
            let f = fs::File::create_new(root.join(name))?;
            let result = service("pg_dump", db)?
                .args(["-w", "--format=custom", "--lock-wait-timeout=15s"])
                .stdout(f.try_clone()?)
                .stderr(Stdio::null())
                .status()?;
            if !result.success() {
                return Err(format!("pg_dump failed for {name}").into());
            }
            f.sync_all()?;
        }
    }
    Ok(())
}

pub(super) async fn validate(
    root: &Path,
    expected: &Observation,
    config: &Config,
    drill: bool,
) -> CliResult<()> {
    if expected.installation_id != config.installation_id {
        return Err("metadata identity mismatch".into());
    }
    if let Some(pg) = &config.postgres {
        if expected.journal.is_none() {
            return Err("PostgreSQL backup is missing its journal".into());
        }
        for name in ["metadata.dump", "journal.dump"] {
            let result = Command::new("pg_restore")
                .args(["--exit-on-error", "--file=-"])
                .arg(root.join(name))
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()?;
            if !result.success() {
                return Err(format!("unreadable database archive: {name}").into());
            }
        }
        if drill {
            rehearsal::run(root, pg, expected)?;
        }
    } else if &sqlite(&root.join("metadata.sqlite")).await? != expected {
        return Err("restored SQLite identity or outstanding work differs".into());
    }
    Ok(())
}
