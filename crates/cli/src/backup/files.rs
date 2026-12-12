//! Files are identified relative to a protected staging root. Recovery
//! traverses actual directories, never paths supplied by a manifest.
use super::*;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

pub(super) type Inventory = BTreeMap<String, Entry>;

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Entry {
    length: u64,
    pub(super) sha256: Option<String>,
    #[cfg(unix)]
    mode: u32,
}

pub(super) fn valid_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

pub(super) fn private_root(path: &Path) -> CliResult<()> {
    let info = fs::symlink_metadata(path)?;
    if !path.is_absolute() || !info.is_dir() {
        return Err("use an absolute path to a private recovery repository".into());
    }
    #[cfg(unix)]
    if info.permissions().mode() & 0o077 != 0 {
        return Err("recovery repository permissions must exclude other users (0700)".into());
    }
    Ok(())
}

pub(super) fn disjoint(left: &Path, right: &Path) -> CliResult<()> {
    if !left.is_absolute() || !left.symlink_metadata()?.is_dir() {
        return Err("backup sources must be absolute directories without symbolic links".into());
    }
    let a = left.canonicalize()?;
    let b = right.canonicalize()?;
    if a.starts_with(&b) || b.starts_with(&a) {
        return Err("overlapping repository and recovery paths".into());
    }
    Ok(())
}

pub(super) fn open(path: &Path) -> CliResult<File> {
    if !path.symlink_metadata()?.is_file() {
        return Err("expected a regular file, not a link or special file".into());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    let input = options.open(path)?;
    if !input.metadata()?.is_file() {
        return Err("source changed file type".into());
    }
    Ok(input)
}

pub(super) fn bounded(path: &Path, max: u64) -> CliResult<Vec<u8>> {
    let mut bytes = Vec::new();
    open(path)?.take(max + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err("recovery metadata exceeds size limit".into());
    }
    Ok(bytes)
}

pub(super) fn write(path: &Path, data: &[u8]) -> CliResult<()> {
    if data.len() > 64 * 1024 * 1024 {
        return Err("manifest exceeds 64 MiB".into());
    }
    let mut file = File::create_new(path)?;
    file.write_all(data)?;
    file.sync_all()?;
    Ok(())
}

pub(super) fn digest(path: &Path) -> CliResult<String> {
    let mut hash = Sha256::new();
    std::io::copy(&mut open(path)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

pub(super) fn copy_file(source: &Path, destination: &Path) -> CliResult<()> {
    let mut input = open(source)?;
    let meta = input.metadata()?;
    let mut out = File::create_new(destination)?;
    if std::io::copy(&mut input, &mut out)? != meta.len() {
        return Err("file changed during backup".into());
    }
    #[cfg(unix)]
    out.set_permissions(fs::Permissions::from_mode(
        meta.permissions().mode() & 0o777,
    ))?;
    out.sync_all()?;
    Ok(())
}

fn visit(root: &Path, relative: &Path, dest: Option<&Path>, list: &mut Inventory) -> CliResult<()> {
    let directory = root.join(relative);
    if !directory.symlink_metadata()?.is_dir() || relative.components().count() > 128 {
        return Err("invalid or excessively nested recovery directory".into());
    }
    if let Some(dest) = dest {
        fs::create_dir_all(dest.join(relative))?;
    }
    for child in fs::read_dir(&directory)? {
        let child = child?;
        let key = relative.join(child.file_name());
        let from = child.path();
        let metadata = fs::symlink_metadata(&from)?;
        if metadata.is_dir() {
            visit(root, &key, dest, list)?;
        } else if !metadata.is_file() {
            return Err(format!("unsupported link or special file: {}", key.display()).into());
        }
        if let Some(dest) = dest {
            let to = dest.join(&key);
            if metadata.is_file() {
                copy_file(&from, &to)?;
            }
        } else {
            let name = key
                .to_str()
                .ok_or("non-UTF8 recovery path")?
                .replace(std::path::MAIN_SEPARATOR, "/");
            if list.len() >= 250_000 {
                return Err("backup has too many files".into());
            }
            list.insert(
                name,
                Entry {
                    length: if metadata.is_file() {
                        metadata.len()
                    } else {
                        0
                    },
                    sha256: if metadata.is_file() {
                        Some(digest(&from)?)
                    } else {
                        None
                    },
                    #[cfg(unix)]
                    mode: metadata.permissions().mode() & 0o777,
                },
            );
        }
    }
    #[cfg(unix)]
    if let Some(dest) = dest {
        let target = File::open(dest.join(relative))?;
        target.set_permissions(fs::Permissions::from_mode(
            directory.metadata()?.permissions().mode() & 0o777,
        ))?;
        target.sync_all()?;
    }
    Ok(())
}

pub(super) fn inventory(root: &Path) -> CliResult<Inventory> {
    let mut list = Inventory::new();
    visit(root, Path::new(""), None, &mut list)?;
    Ok(list)
}

pub(super) fn copy(root: &Path, destination: &Path) -> CliResult<()> {
    if destination.try_exists()? {
        return Err("recovery target exists".into());
    }
    visit(
        root,
        Path::new(""),
        Some(destination),
        &mut Inventory::new(),
    )
}

pub(super) fn stage(parent: &Path, prefix: &str) -> CliResult<tempfile::TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(prefix);
    #[cfg(unix)]
    builder.permissions(fs::Permissions::from_mode(0o700));
    Ok(builder.tempdir_in(parent)?)
}

pub(super) fn publish(stage: tempfile::TempDir, target: &Path) -> CliResult<()> {
    #[cfg(unix)]
    File::open(stage.path())?.sync_all()?;
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::ffi::OsStrExt;
        let from = std::ffi::CString::new(stage.path().as_os_str().as_bytes())?;
        let to = std::ffi::CString::new(target.as_os_str().as_bytes())?;
        // SAFETY: both path buffers are live, absolute, NUL-terminated strings.
        // RENAME_NOREPLACE makes publishing fail if another writer won the race.
        if unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                libc::AT_FDCWD,
                from.as_ptr(),
                libc::AT_FDCWD,
                to.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        } != 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        if target.try_exists()? {
            return Err("recovery destination already exists".into());
        }
        fs::rename(stage.path(), target)?;
    }
    let _ = stage.keep();
    #[cfg(unix)]
    File::open(target.parent().ok_or("missing publication directory")?)?.sync_all()?;
    Ok(())
}
