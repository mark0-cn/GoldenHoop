//! Linux disk operations shared by system volume and microVM copies.
use std::{
    fs::File,
    io,
    os::{fd::AsRawFd, unix::fs::MetadataExt},
};

/// Clone data extents into a new inode when the local filesystem supports
/// copy-on-write. Never share an inode, path, file permissions or write handle.
pub fn clone_extents(input: &File, output: &File) -> io::Result<bool> {
    let source = input.metadata()?;
    let target = output.metadata()?;
    if source.dev() != target.dev() {
        return Ok(false);
    }
    if source.ino() == target.ino() || !source.is_file() || !target.is_file() || target.len() != 0 {
        return Err(io::Error::other(
            "extent clone requires distinct regular files and an empty destination",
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

/// Test whether a complete range is a sparse hole. The caller must use
/// positional I/O because the kernel moves the seek position. Filesystems
/// without extent discovery continue to use verified reads.
pub fn is_hole(input: &File, offset: u64, length: usize) -> io::Result<bool> {
    let start: i64 = offset
        .try_into()
        .map_err(|_| io::Error::other("disk offset exceeds seek range"))?;
    let last = offset
        .checked_add(length as u64)
        .ok_or_else(|| io::Error::other("disk offset overflow"))?;
    // SAFETY: input is open across this synchronous call. Neither the
    // offset nor the return value is interpreted as a memory address.
    let pos = unsafe { libc::lseek(input.as_raw_fd(), start, libc::SEEK_DATA) };
    if pos >= 0 {
        return Ok(pos as u64 >= last);
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::ENXIO) => Ok(input.metadata()?.len() >= last),
        Some(libc::EINVAL | libc::EOPNOTSUPP | libc::ENOSYS) => Ok(false),
        _ => Err(error),
    }
}
