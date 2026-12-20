//! Project-only checkpoints. Never unpack an archive on a control node.
use super::*;
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use sha2::{Digest, Sha256};
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::Path;

const CHUNK: usize = 4 * 1024 * 1024;
const MAX: usize = 256 * 1024 * 1024;
const MAX_CONTENT: u64 = 2 * 1024 * 1024 * 1024;
fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
fn safe(path: &Path) -> io::Result<fs::Metadata> {
    let m = path.symlink_metadata()?;
    if m.file_attributes() & 0x400 != 0 {
        return Err(invalid());
    }
    Ok(m)
}
fn clean(root: &Path, prefix: &str) -> io::Result<()> {
    let files = (0..=MAX / CHUNK)
        .map(|i| format!("{prefix}.{i:03}"))
        .chain([format!("{prefix}.size")]);
    for file in files {
        let p = root.join(file);
        if p.try_exists()? {
            if !safe(&p)?.is_file() {
                return Err(invalid());
            }
            fs::remove_file(p)?;
        }
    }
    Ok(())
}
fn snapshot(root: &Path, prefix: &str) -> io::Result<()> {
    let mut archive = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    archive.follow_symlinks(false);
    let mut queue = vec![PathBuf::from("project")];
    let mut total = 0u64;
    let mut count = 0usize;
    while let Some(relative) = queue.pop() {
        count += 1;
        if count > 65536 {
            return Err(invalid());
        }
        let path = root.join(&relative);
        let m = safe(&path)?;
        if m.is_dir() {
            archive.append_dir(&relative, &path)?;
            for child in fs::read_dir(path)? {
                queue.push(relative.join(child?.file_name()))
            }
        } else if m.is_file() {
            total = total.checked_add(m.len()).ok_or_else(invalid)?;
            if total > MAX_CONTENT {
                return Err(invalid());
            }
            archive.append_path_with_name(&path, &relative)?;
            let after = safe(&path)?;
            if after.len() != m.len() || after.modified()? != m.modified()? {
                return Err(invalid());
            }
        } else {
            return Err(invalid());
        }
        if archive.get_ref().get_ref().len() > MAX {
            return Err(invalid());
        }
    }
    let mut bytes = archive.into_inner()?.finish()?;
    if bytes.len() > MAX {
        return Err(invalid());
    }
    let sum = Sha256::digest(&bytes);
    bytes.extend_from_slice(b"GHWS1");
    bytes.extend_from_slice(&sum);
    for (i, part) in bytes.chunks(CHUNK).enumerate() {
        let mut f = fs::File::create_new(root.join(format!("{prefix}.{i:03}")))?;
        f.write_all(part)?;
        f.sync_all()?;
    }
    let mut receipt = fs::File::create_new(root.join(format!("{prefix}.size")))?;
    receipt.write_all(bytes.len().to_string().as_bytes())?;
    receipt.sync_all()
}
fn restore(root: &Path, prefix: &str, sum: &str) -> io::Result<()> {
    let marker = root.join(format!(".{prefix}.ready"));
    let dest = root.join("project");
    if marker.try_exists()?
        && safe(&marker)?.len() < 100
        && fs::read_to_string(&marker)? == sum
        && safe(&dest)?.is_dir()
    {
        return clean(root, prefix);
    }
    if sum == "empty" {
        fs::create_dir_all(&dest)?;
        if !safe(&dest)?.is_dir() {
            return Err(invalid());
        }
    } else {
        if !qemu::digest(sum) {
            return Err(invalid());
        }
        let mut bytes = Vec::new();
        for i in 0..MAX / CHUNK {
            let part = root.join(format!("{prefix}.{i:03}"));
            if !part.try_exists()? {
                break;
            }
            if !safe(&part)?.is_file() {
                return Err(invalid());
            }
            let n = fs::File::open(part)?
                .take(CHUNK as u64 + 1)
                .read_to_end(&mut bytes)?;
            if n > CHUNK {
                return Err(invalid());
            }
            if n < CHUNK {
                break;
            }
        }
        if format!("{:x}", Sha256::digest(&bytes)) != sum {
            return Err(invalid());
        }
        let stage = tempfile::Builder::new()
            .prefix("gh-restore-")
            .tempdir_in(root)?;
        let mut archive = tar::Archive::new(GzDecoder::new(bytes.as_slice()));
        let mut total = 0u64;
        for (count, entry) in archive.entries()?.enumerate() {
            let mut entry = entry?;
            let name = entry.path()?.into_owned();
            if !name.starts_with("project")
                || name
                    .components()
                    .any(|c| !matches!(c, std::path::Component::Normal(_)))
                || name.to_str().is_none_or(|v| {
                    v.contains(':') || v.split(['\\', '/']).any(|n| n.ends_with(['.', ' ']))
                })
                || !matches!(
                    entry.header().entry_type(),
                    tar::EntryType::Regular | tar::EntryType::Directory
                )
                || count >= 65536
            {
                return Err(invalid());
            }
            total = total.checked_add(entry.size()).ok_or_else(invalid)?;
            if total > MAX_CONTENT || !entry.unpack_in(stage.path())? {
                return Err(invalid());
            }
        }
        if !safe(&stage.path().join("project"))?.is_dir() {
            return Err(invalid());
        }
        if dest.try_exists()? {
            if !safe(&dest)?.is_dir() || fs::read_dir(&dest)?.next().is_some() {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            fs::remove_dir(&dest)?;
        }
        fs::rename(stage.path().join("project"), dest)?;
    }
    fs::File::create_new(marker)?.write_all(sum.as_bytes())?;
    clean(root, prefix)
}
pub(super) fn operate(root: &Path, argv: &[String]) -> io::Result<()> {
    let prefix = argv.get(2).ok_or_else(invalid)?;
    if prefix
        .strip_prefix("gh-")
        .is_none_or(|s| s.len() != 32 || Uuid::parse_str(s).is_err())
    {
        return Err(invalid());
    }
    match argv.get(1).map(String::as_str) {
        Some("prepare") => restore(root, prefix, argv.get(3).ok_or_else(invalid)?),
        Some("save") => snapshot(root, prefix),
        Some("clean") => clean(root, prefix),
        _ => Err(invalid()),
    }
}
#[test]
fn project_archive_roundtrip_and_reject_overwrite() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    fs::create_dir(a.path().join("project")).unwrap();
    fs::write(a.path().join("project/hello.txt"), b"test").unwrap();
    let prefix = format!("gh-{}", Uuid::new_v4().simple());
    snapshot(a.path(), &prefix).unwrap();
    let mut bytes = fs::read(a.path().join(format!("{prefix}.000"))).unwrap();
    bytes.truncate(bytes.len() - 37);
    let sum = format!("{:x}", Sha256::digest(&bytes));
    fs::write(b.path().join(format!("{prefix}.000")), &bytes).unwrap();
    assert!(restore(b.path(), &prefix, &"a".repeat(64)).is_err());
    restore(b.path(), &prefix, &sum).unwrap();
    assert_eq!(
        fs::read(b.path().join("project/hello.txt")).unwrap(),
        b"test"
    );
    let second = format!("gh-{}", Uuid::new_v4().simple());
    fs::write(b.path().join(format!("{second}.000")), &bytes).unwrap();
    assert!(restore(b.path(), &second, &sum).is_err());
}
