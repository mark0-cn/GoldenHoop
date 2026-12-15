//! A verified root-owned memory image can be mapped privately by multiple VMMs.
//! Admission still hashes all retained objects. No page is faulted into guest RAM by this code.
//! We never share a writable disk, a vmstate file, or a source checkpoint descriptor.
use super::*;
use crate::checkpoint::CheckpointContent;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::MetadataExt;

fn open_pinned(path: &Path) -> io::Result<File> {
    #[repr(C)]
    struct How {
        flags: u64,
        mode: u64,
        resolve: u64,
    }
    let path = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())?;
    let how = How {
        flags: (libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK) as u64,
        mode: 0,
        resolve: 0x04,
    }; // RESOLVE_NO_SYMLINKS
    // SAFETY: Both arguments are live for the synchronous syscall. The returned descriptor
    // is owned only on success. Never follow intermediate links into another VM's directory.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            libc::AT_FDCWD,
            path.as_ptr(),
            &how,
            std::mem::size_of::<How>(),
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat2 returned a fresh valid descriptor and no other owner exists.
    Ok(unsafe { File::from_raw_fd(fd as i32) })
}

fn pin(source: &Path, dest: &Path, content: &CheckpointContent) -> Result<bool> {
    let f = match open_pinned(source) {
        Ok(f) => f,
        Err(err) if matches!(err.raw_os_error(), Some(libc::ENOENT | libc::ENOSYS)) => {
            return Ok(false);
        }
        Err(err) => return Err(err.into()),
    };
    let m = f.metadata()?;
    if !m.is_file()
        || m.uid() != 0
        || m.mode() & 0o7777 != 0o444
        || m.len() != content.size_bytes
        || m.nlink() == 0
        || m.nlink() > 64
        || digest(f.try_clone()?)? != (content.sha256.clone(), content.size_bytes)
    {
        return Err(invalid("untrusted sibling memory backing").into());
    }
    let dest = std::ffi::CString::new(dest.as_os_str().as_encoded_bytes())?;
    // SAFETY: linkat takes the already verified open file, a static empty C string and a
    // live destination string. It never replaces an existing name.
    let rc = unsafe {
        libc::linkat(
            f.as_raw_fd(),
            c"".as_ptr(),
            libc::AT_FDCWD,
            dest.as_ptr(),
            libc::AT_EMPTY_PATH,
        )
    };
    if rc != 0 {
        let error = io::Error::last_os_error();
        if matches!(
            error.raw_os_error(),
            Some(libc::ENOENT | libc::EXDEV | libc::EPERM | libc::EOPNOTSUPP)
        ) {
            return Ok(false);
        }
        return Err(error.into());
    }
    Ok(true)
}

pub(super) fn stage(
    session: &RestoreSession,
    memory: File,
    dest: &Path,
    content: &CheckpointContent,
) -> Result<()> {
    let mut shared = false;
    for path in session.sibling_backings() {
        if pin(&path, dest, content)? {
            shared = true;
            break;
        }
    }
    if !shared {
        crate::fileio::copy(memory, dest, &content.sha256, content.size_bytes, 0o444)?;
    }
    let f = open_pinned(dest)?;
    f.sync_all()?;
    if !shared {
        // SAFETY: f owns a regular, already synced file. The advice evicts staging cache
        // without populating the mapping or touching a sibling's hot pages.
        let rc = unsafe { libc::posix_fadvise(f.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc).into());
        }
    }
    Ok(())
}

/// Confirm that the actual VMM mapped the selected inode with writable, private
/// file-backed pages. Linux resolves missing guest pages on first access.
pub(super) fn confirm(pid: u32, path: &Path, content: &CheckpointContent) -> Result<()> {
    let file = open_pinned(path)?;
    let m = file.metadata()?;
    let maps = std::fs::read_to_string(format!("/proc/{pid}/maps"))?;
    let mut mapped = 0u64;
    for line in maps.lines() {
        let mut it = line.split_ascii_whitespace();
        let (Some(span), Some(perms), Some(offset), Some(device), Some(inode)) =
            (it.next(), it.next(), it.next(), it.next(), it.next())
        else {
            continue;
        };
        if !perms.starts_with("rw")
            || !perms.ends_with('p')
            || inode.parse::<u64>().ok() != Some(m.ino())
        {
            continue;
        }
        let Some((major, minor)) = device.split_once(':') else {
            continue;
        };
        if u64::from_str_radix(major, 16).ok() != Some(libc::major(m.dev()) as u64)
            || u64::from_str_radix(minor, 16).ok() != Some(libc::minor(m.dev()) as u64)
        {
            continue;
        }
        let (lo, hi) = span
            .split_once('-')
            .ok_or_else(|| invalid("invalid RAM mapping"))?;
        let len = u64::from_str_radix(hi, 16)?
            .checked_sub(u64::from_str_radix(lo, 16)?)
            .ok_or_else(|| invalid("invalid RAM extent"))?;
        if u64::from_str_radix(offset, 16)?
            .checked_add(len)
            .is_none_or(|n| n > content.size_bytes)
        {
            return Err(invalid("RAM mapping outside image").into());
        }
        mapped = mapped
            .checked_add(len)
            .ok_or_else(|| invalid("RAM mapping overflow"))?;
    }
    if mapped != content.size_bytes {
        return Err(invalid("private demand-paged RAM mapping not confirmed").into());
    }
    eprintln!(
        "goldenhoop: verified demand-paged guest memory bytes={mapped} shared_backing={}",
        m.nlink() > 1
    );
    Ok(())
}
