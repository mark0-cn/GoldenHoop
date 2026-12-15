//! Stage a local SQLite migration without changing the original installation.
use std::{
    error::Error,
    ffi::CString,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::Path,
    time::Duration,
};

use goldenhoop_store::{SQLITE_SCHEMA_VERSION, Store};
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use uuid::Uuid;

const MIN_SCHEMA: u32 = 29;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Debug, PartialEq, Eq, Serialize)]
struct Inventory {
    sandboxes: i64,
    operations: i64,
    executions: i64,
    idempotency_keys: i64,
    artifacts: i64,
    volumes: i64,
    volume_attachments: i64,
}

#[derive(Serialize)]
pub(crate) struct Receipt {
    format: u8,
    installation: Uuid,
    from_schema: u32,
    to_schema: u32,
    source_sha256: String,
    backup_sha256: String,
    migrated_sha256: String,
    prepared_by_version: &'static str,
    retained_rows: Inventory,
}

fn private_file(path: &Path, write: bool) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(write)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.nlink() != 1 || metadata.mode() & 0o077 != 0 {
        return Err("upgrade inputs must be private, regular, single-link files".into());
    }
    Ok(file)
}

fn private_parent(path: &Path) -> Result<File> {
    let parent = path
        .parent()
        .ok_or("a path with an existing parent is required")?;
    if !path.is_absolute() || fs::canonicalize(parent)? != parent {
        return Err("use an absolute path without aliases to an existing private directory".into());
    }
    let file = File::open(parent)?;
    let metadata = file.metadata()?;
    if !metadata.is_dir() || metadata.mode() & 0o077 != 0 {
        return Err("upgrade files must be inside owner-only directories".into());
    }
    Ok(file)
}

fn require_absent(path: &Path, reason: &'static str) -> Result<()> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
        Ok(_) => Err(reason.into()),
    }
}

fn require_checkpointed(path: &Path) -> Result<()> {
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut sidecar = path.as_os_str().to_os_string();
        sidecar.push(suffix);
        require_absent(
            Path::new(&sidecar),
            "SQLite sidecars remain; use the old version to recover and close the source cleanly",
        )?;
    }
    Ok(())
}

fn digest(file: &mut File) -> Result<String> {
    file.seek(SeekFrom::Start(0))?;
    let mut hash = Sha256::new();
    let mut bytes = [0; 65536];
    loop {
        let length = file.read(&mut bytes)?;
        if length == 0 {
            return Ok(format!("{:x}", hash.finalize()));
        }
        hash.update(&bytes[..length]);
    }
}

fn create_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

fn copy(from: &mut File, path: &Path) -> Result<File> {
    from.seek(SeekFrom::Start(0))?;
    let mut to = create_file(path)?;
    io::copy(from, &mut to)?;
    to.sync_all()?;
    Ok(to)
}

fn same_input(before: &Metadata, after: &Metadata) -> bool {
    before.dev() == after.dev()
        && before.ino() == after.ino()
        && before.len() == after.len()
        && before.mode() == after.mode()
        && before.uid() == after.uid()
        && before.nlink() == after.nlink()
        && (before.mtime(), before.mtime_nsec()) == (after.mtime(), after.mtime_nsec())
        && (before.ctime(), before.ctime_nsec()) == (after.ctime(), after.ctime_nsec())
}

async fn inspect(path: &Path, installation: Uuid, schema: u32) -> Result<Inventory> {
    require_checkpointed(path)?;
    let mut connection = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(path)
            .read_only(true)
            // Only inspect a private, fully checkpointed staged copy.
            .immutable(true)
            .busy_timeout(Duration::from_secs(5)),
    )
    .await?;
    let integrity: Vec<String> = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_all(&mut connection)
        .await?;
    if integrity != ["ok"] {
        return Err("SQLite integrity check failed on the staged copy".into());
    }
    let read = "SELECT value FROM meta WHERE key=?";
    let actual_id: String = sqlx::query_scalar(read)
        .bind("installation_id")
        .fetch_one(&mut connection)
        .await?;
    let actual_schema: String = sqlx::query_scalar(read)
        .bind("schema_version")
        .fetch_one(&mut connection)
        .await?;
    if Uuid::parse_str(&actual_id)? != installation || actual_schema.parse::<u32>()? != schema {
        return Err(
            "staged database installation or schema differs from the expected source".into(),
        );
    }
    for (label, query) in [
        (
            "sandbox resources",
            "SELECT COUNT(*) FROM sandboxes WHERE cleanup <> 'complete' OR handle IS NOT NULL",
        ),
        (
            "pending operations",
            "SELECT COUNT(*) FROM operations WHERE state NOT IN ('succeeded','failed','cancelled')",
        ),
        (
            "unfinished executions",
            "SELECT COUNT(*) FROM executions WHERE state IN ('pending','running')",
        ),
        (
            "pending artifact work",
            "SELECT COUNT(*) FROM artifacts WHERE NOT ((state='available' AND desired='available') OR (state IN ('deleted','failed') AND cleanup='complete'))",
        ),
        (
            "pending managed volumes",
            "SELECT COUNT(*) FROM managed_volumes WHERE phase NOT IN ('ready','collected')",
        ),
        (
            "open volume attachments",
            "SELECT COUNT(*) FROM managed_volume_attachments WHERE closed=0",
        ),
    ] {
        let open: i64 = sqlx::query_scalar(query).fetch_one(&mut connection).await?;
        if open != 0 {
            return Err(format!("offline upgrade requires a drain: {open} {label}").into());
        }
    }
    if schema >= 31 {
        let pools: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM sandbox_pools WHERE retired_at IS NULL")
                .fetch_one(&mut connection)
                .await?;
        if pools != 0 {
            return Err("offline upgrade requires all warm pools to be retired".into());
        }
    }
    let (sandboxes, operations, executions, idempotency_keys, artifacts, volumes, volume_attachments) =
        sqlx::query_as("SELECT (SELECT COUNT(*) FROM sandboxes),(SELECT COUNT(*) FROM operations),\
            (SELECT COUNT(*) FROM executions),(SELECT COUNT(*) FROM idempotency),(SELECT COUNT(*) FROM artifacts),\
            (SELECT COUNT(*) FROM managed_volumes),(SELECT COUNT(*) FROM managed_volume_attachments)")
            .fetch_one(&mut connection).await?;
    connection.close().await?;
    Ok(Inventory {
        sandboxes,
        operations,
        executions,
        idempotency_keys,
        artifacts,
        volumes,
        volume_attachments,
    })
}

fn publish(temporary: &Path, output: &Path) -> io::Result<()> {
    let temporary = CString::new(temporary.as_os_str().as_encoded_bytes())?;
    let output = CString::new(output.as_os_str().as_encoded_bytes())?;
    // SAFETY: both names are valid C strings for the duration of the call.
    // The kernel must reject collisions, including an empty output directory.
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            temporary.as_ptr(),
            libc::AT_FDCWD,
            output.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub(crate) async fn prepare(
    source_path: &Path,
    output: &Path,
    installation: Uuid,
    from_schema: u32,
) -> Result<Receipt> {
    if installation.is_nil() || !(MIN_SCHEMA..=SQLITE_SCHEMA_VERSION).contains(&from_schema) {
        return Err("expected installation and supported source schema are required".into());
    }
    let source_parent = private_parent(source_path)?;
    let parent = private_parent(output)?;
    require_absent(output, "upgrade output already exists")?;
    let lock = private_file(&source_path.with_extension("worker.lock"), true)?;
    fs2::FileExt::try_lock_exclusive(&lock)
        .map_err(|_| "the original worker still owns the database")?;
    require_checkpointed(source_path)?;
    let mut source = private_file(source_path, false)?;
    let initial = source.metadata()?;
    // SAFETY: geteuid reads the current process identity and has no preconditions.
    let uid = unsafe { libc::geteuid() };
    if source_parent.metadata()?.uid() != initial.uid() || parent.metadata()?.uid() != uid {
        return Err("database directory or upgrade output ownership differs".into());
    }

    let scratch = tempfile::Builder::new()
        .prefix(".goldenhoop-upgrade-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(output.parent().unwrap())?;
    let backup_path = scratch.path().join("backup.sqlite3");
    let candidate_path = scratch.path().join("migrated.sqlite3");
    let mut backup = copy(&mut source, &backup_path)?;
    let backup_sha256 = digest(&mut backup)?;
    let retained_rows = inspect(&backup_path, installation, from_schema).await?;
    drop(copy(&mut backup, &candidate_path)?);
    let store = Store::open(&candidate_path).await?;
    let migrated_installation = store.installation_id();
    store.close().await;
    if migrated_installation != installation
        || inspect(&candidate_path, installation, SQLITE_SCHEMA_VERSION).await? != retained_rows
    {
        return Err("migration changed the original installation or retained row counts".into());
    }
    let mut migrated = private_file(&candidate_path, false)?;
    let migrated_sha256 = digest(&mut migrated)?;
    migrated.sync_all()?;
    let source_sha256 = digest(&mut source)?;
    require_checkpointed(source_path)?;
    if backup_sha256 != source_sha256 || !same_input(&initial, &fs::symlink_metadata(source_path)?)
    {
        return Err("the original database changed during preparation".into());
    }
    let receipt = Receipt {
        format: 1,
        installation,
        from_schema,
        to_schema: SQLITE_SCHEMA_VERSION,
        source_sha256,
        backup_sha256,
        migrated_sha256,
        prepared_by_version: env!("CARGO_PKG_VERSION"),
        retained_rows,
    };
    let mut file = create_file(&scratch.path().join("upgrade.json"))?;
    serde_json::to_writer_pretty(&mut file, &receipt)?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    File::open(scratch.path())?.sync_all()?;
    publish(scratch.path(), output)?;
    let _ = scratch.keep();
    parent.sync_all()?;
    Ok(receipt)
}
