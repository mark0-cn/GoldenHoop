//! Descriptor-bound, verified file transfer with bounded cache windows. A
//! small userspace buffer alone does not bound cgroup-charged dirty/file cache.
use ring::digest::{Context, SHA256};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::Path,
};

const WINDOW: u64 = 1024 * 1024;
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn advise(file: &File, offset: u64, length: u64, advice: libc::c_int) -> io::Result<()> {
    let offset = offset
        .try_into()
        .map_err(|_| invalid("file advice offset exceeds ABI"))?;
    let length = length
        .try_into()
        .map_err(|_| invalid("file advice length exceeds ABI"))?;
    let error = unsafe { libc::posix_fadvise(file.as_raw_fd(), offset, length, advice) };
    if error != 0 {
        return Err(io::Error::from_raw_os_error(error));
    }
    Ok(())
}
fn discard(file: &File, offset: u64, length: u64) -> io::Result<()> {
    if length != 0 {
        advise(file, offset, length, libc::POSIX_FADV_DONTNEED)?;
    }
    Ok(())
}

// Request only the next bounded window. Automatic readahead stays disabled
// so a long scan cannot grow an uncontrolled cgroup-charged cache. This is
// a hint only. The same descriptor is always read, hashed and length-checked.
fn prefetch(input: &File, offset: u64, remaining: Option<u64>) {
    let len = remaining.unwrap_or(WINDOW).min(WINDOW);
    if len > 0 {
        let _ = advise(input, offset, len, libc::POSIX_FADV_WILLNEED);
    }
}

pub(crate) fn digest(input: File) -> io::Result<(String, u64)> {
    digest_inner(input, None, || Ok(()))
}

pub(crate) fn digest_exact(input: File, expected_size: u64) -> io::Result<(String, u64)> {
    digest_exact_guarded(input, expected_size, || Ok(()))
}

pub(crate) fn digest_exact_guarded(
    input: File,
    expected_size: u64,
    guard: impl FnMut() -> io::Result<()>,
) -> io::Result<(String, u64)> {
    digest_inner(input, Some(expected_size), guard)
}

fn digest_inner(
    mut input: File,
    expected_size: Option<u64>,
    mut guard: impl FnMut() -> io::Result<()>,
) -> io::Result<(String, u64)> {
    // Disable speculative readahead on this descriptor. DONTNEED remains a
    // kernel hint; the actual memory boundary still needs the native gate.
    advise(&input, 0, 0, libc::POSIX_FADV_RANDOM)?;
    let start = input.stream_position()?;
    prefetch(&input, start, expected_size);
    let mut window = 0u64;
    let mut hash = Context::new(&SHA256);
    let mut count = 0u64;
    let mut buffer = [0u8; 65536];
    loop {
        guard()?;
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        count = count
            .checked_add(read as u64)
            .ok_or_else(|| invalid("file hash length overflow"))?;
        if expected_size.is_some_and(|size| count > size) {
            return Err(invalid("file exceeds its reserved hash length"));
        }
        hash.update(&buffer[..read]);
        if count - window >= WINDOW {
            prefetch(
                &input,
                start + count,
                expected_size.map(|length| length - count),
            );
            discard(&input, start + window, count - window)?;
            window = count;
        }
    }
    discard(&input, start + window, count - window)?;
    if expected_size.is_some_and(|size| count != size) {
        return Err(invalid("file hash length differs"));
    }
    guard()?;
    Ok((hex::encode(hash.finish()), count))
}

pub(crate) fn copy(
    input: File,
    destination: &Path,
    expected_sha: &str,
    expected_size: u64,
    mode: u32,
) -> io::Result<()> {
    if input.metadata()?.len() != expected_size {
        return Err(invalid("artifact length mismatch"));
    }
    let output = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(destination)?;
    copy_to(input, output, expected_sha, expected_size)?;
    Ok(())
}

/// The caller owns the destination descriptor and its publication/collection.
/// A fresh unnamed output can be dropped on failure without a named partial.
pub(crate) fn copy_to(
    input: File,
    output: File,
    expected_sha: &str,
    expected_size: u64,
) -> io::Result<File> {
    copy_checked(input, output, Some(expected_sha), expected_size, || Ok(())).map(|(file, _)| file)
}

/// Clone data extents into a new inode when the local filesystem supports
/// copy-on-write. Never share an inode, path, file permissions or write handle.
fn clone_extents(input: &File, output: &File) -> io::Result<bool> {
    let source = input.metadata()?;
    let target = output.metadata()?;
    if source.dev() != target.dev() {
        return Ok(false);
    }
    if source.ino() == target.ino() || !source.is_file() || !target.is_file() || target.len() != 0 {
        return Err(invalid(
            "extent clone requires distinct files and an empty destination",
        ));
    }
    // SAFETY: FICLONE takes an integer source fd, not a pointer. Both files
    // are borrowed for the duration of this synchronous descriptor-only call.
    if unsafe { libc::ioctl(output.as_raw_fd(), libc::FICLONE, input.as_raw_fd()) } == 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if matches!(
        error.raw_os_error(),
        Some(libc::EXDEV | libc::ENOTTY | libc::EOPNOTSUPP | libc::ENOSYS | libc::EINVAL)
    ) && output.metadata()?.len() == 0
    {
        return Ok(false);
    }
    Err(error)
}

/// A frozen producer hashes its source. Restore supplies an independently
/// pinned digest. Both modes read back and verify the exact independent
/// output. The caller owns publication and collection on all failure paths.
pub(crate) fn copy_checked(
    mut input: File,
    mut output: File,
    expected_sha: Option<&str>,
    expected_size: u64,
    mut guard: impl FnMut() -> io::Result<()>,
) -> io::Result<(File, String)> {
    guard()?;
    if input.metadata()?.len() != expected_size || output.metadata()?.len() != 0 {
        return Err(invalid("artifact input length or fresh output differs"));
    }
    input.rewind()?;
    output.rewind()?;
    if expected_size >= WINDOW && clone_extents(&input, &output)? {
        guard()?;
        output.sync_all()?;
        // A successful whole-file clone snapshots the source atomically. For
        // pinned images verify those bytes directly on the new inode. When
        // capturing a frozen producer, still compare two independent reads.
        let (sha, _) = digest_exact_guarded(output.try_clone()?, expected_size, &mut guard)?;
        let matches = match expected_sha {
            Some(expected) => sha == expected,
            None => digest_exact_guarded(input, expected_size, &mut guard)?.0 == sha,
        };
        if !matches {
            return Err(invalid("cloned artifact digest mismatch"));
        }
        guard()?;
        output.rewind()?;
        return Ok((output, sha));
    }
    advise(&input, 0, 0, libc::POSIX_FADV_RANDOM)?;
    let mut hash = Context::new(&SHA256);
    let mut count = 0u64;
    let mut window = 0u64;
    prefetch(&input, 0, Some(expected_size));
    let mut dirty = false;
    let mut buffer = [0u8; 65536];
    loop {
        guard()?;
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        count = count
            .checked_add(read as u64)
            .ok_or_else(|| invalid("artifact size overflow"))?;
        if count > expected_size {
            return Err(invalid("artifact changed while copying"));
        }
        hash.update(&buffer[..read]);
        if buffer[..read].iter().all(|byte| *byte == 0) {
            // Preserve zero regions as independent sparse holes, including the
            // trailing hole, whose logical size is set explicitly below.
            output.seek(SeekFrom::Current(read as i64))?;
        } else {
            output.write_all(&buffer[..read])?;
            dirty = true;
        }
        if count - window >= WINDOW {
            prefetch(&input, count, Some(expected_size - count));
            if dirty {
                output.sync_data()?;
                discard(&output, window, count - window)?;
                dirty = false;
            }
            discard(&input, window, count - window)?;
            window = count;
        }
    }
    let sha256 = hex::encode(hash.finish());
    if count != expected_size || expected_sha.is_some_and(|expected| expected != sha256) {
        return Err(invalid("artifact digest mismatch"));
    }
    guard()?;
    output.set_len(count)?;
    output.sync_all()?;
    discard(&output, window, count - window)?;
    discard(&input, window, count - window)?;
    output.rewind()?;
    let (written_sha, written_size) =
        digest_inner(output.try_clone()?, Some(expected_size), &mut guard)?;
    if written_sha != sha256 || written_size != expected_size {
        return Err(invalid("copied artifact digest mismatch"));
    }
    output.rewind()?;
    Ok((output, sha256))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn verify_hashes_from_nonzero_offsets_across_cache_windows() {
        for length in [0, 1, WINDOW - 1, WINDOW, WINDOW + 1, 2 * WINDOW + 7] {
            let mut file = tempfile::tempfile().unwrap();
            file.write_all(b"skip").unwrap();
            let bytes = vec![0x59; length as usize];
            file.write_all(&bytes).unwrap();
            file.seek(SeekFrom::Start(4)).unwrap();
            let expected = format!("{:x}", Sha256::digest(&bytes));
            assert_eq!(digest_exact(file, length).unwrap(), (expected, length));
        }
    }

    #[test]
    fn clone_or_stream_keeps_distinct_inodes_and_obeys_source_and_cancellation_fences() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("frozen");
        let output = root.path().join("captured");
        let body = vec![0x27u8; 2 * WINDOW as usize];
        std::fs::write(&source, &body).unwrap();
        let create = || {
            OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&output)
                .unwrap()
        };
        let (mut captured, hash) = copy_checked(
            File::open(&source).unwrap(),
            create(),
            None,
            body.len() as u64,
            || Ok(()),
        )
        .unwrap();
        assert_eq!(hash, format!("{:x}", Sha256::digest(&body)));
        assert_ne!(
            captured.metadata().unwrap().ino(),
            source.metadata().unwrap().ino()
        );
        assert_eq!(captured.stream_position().unwrap(), 0);
        std::fs::write(&source, b"subsequent write").unwrap();
        assert_eq!(digest(captured).unwrap(), (hash.clone(), body.len() as u64));
        let mut checks = 0;
        let mut stopped = || {
            checks += 1;
            if checks > 1 {
                Err(io::Error::other("capture cancelled"))
            } else {
                Ok(())
            }
        };
        let mut target = tempfile::tempfile_in(root.path()).unwrap();
        assert!(
            copy_checked(
                File::open(&output).unwrap(),
                target.try_clone().unwrap(),
                Some(&hash),
                body.len() as u64,
                &mut stopped,
            )
            .is_err()
        );
        target.set_len(0).unwrap();
        target.rewind().unwrap();
        assert!(
            copy_checked(
                File::open(&output).unwrap(),
                target,
                Some(&"0".repeat(64)),
                body.len() as u64,
                || Ok(()),
            )
            .is_err()
        );
    }

    #[test]
    fn sparse_copy_has_exact_bytes_length_independent_mutation_and_no_overwrite() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().to_owned();
        let source = root.join("source");
        let target = root.join("target");
        let size = 16 * WINDOW + 17;
        let mut file = File::create(&source).unwrap();
        file.set_len(size).unwrap();
        file.write_all(b"start").unwrap();
        file.seek(SeekFrom::Start(8 * WINDOW + 7)).unwrap();
        file.write_all(b"middle").unwrap();
        file.seek(SeekFrom::Start(size - 3)).unwrap();
        file.write_all(b"end").unwrap();
        file.sync_all().unwrap();
        drop(file);
        let expected = format!("{:x}", Sha256::digest(std::fs::read(&source).unwrap()));
        assert_eq!(
            digest_exact(File::open(&source).unwrap(), size).unwrap(),
            (expected.clone(), size)
        );
        assert!(digest_exact(File::open(&source).unwrap(), size - 1).is_err());
        assert!(digest_exact(File::open(&source).unwrap(), size + 1).is_err());
        copy(
            File::open(&source).unwrap(),
            &target,
            &expected,
            size,
            0o600,
        )
        .unwrap();
        assert_eq!(
            std::fs::read(&source).unwrap(),
            std::fs::read(&target).unwrap()
        );
        assert_eq!(target.metadata().unwrap().len(), size);
        assert!(target.metadata().unwrap().blocks() * 512 < size / 2);
        {
            let mut changed = OpenOptions::new().write(true).open(&target).unwrap();
            changed.write_all(b"local").unwrap();
            changed.sync_all().unwrap();
        }
        assert_eq!(
            digest(File::open(&source).unwrap()).unwrap(),
            (expected.clone(), size)
        );
        let changed = std::fs::read(&target).unwrap();
        assert!(
            copy(
                File::open(&source).unwrap(),
                &target,
                &expected,
                size,
                0o600
            )
            .is_err()
        );
        assert_eq!(std::fs::read(&target).unwrap(), changed);
        let bad = root.join("bad");
        assert!(
            copy(
                File::open(&source).unwrap(),
                &bad,
                &"0".repeat(64),
                size,
                0o600
            )
            .is_err()
        );
        let short = root.join("short");
        assert!(
            copy(
                File::open(&source).unwrap(),
                &short,
                &expected,
                size - 1,
                0o600
            )
            .is_err()
        );
        assert!(!short.exists());
        directory.close().unwrap();
        assert!(!root.exists());
    }
}
