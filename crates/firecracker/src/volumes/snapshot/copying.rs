//! Anonymous independent copies. An owning coordinator must hold the original
//! source lease, freeze receipt and positive VMM pause throughout capture.
//! No returned draft is a published snapshot or an admitted runtime volume.
use super::*;
use crate::{
    fileio,
    lifecycle::{Result, invalid},
};
use std::{
    fs::{File, OpenOptions, Permissions},
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    time::{Duration, Instant, UNIX_EPOCH},
};

#[derive(Debug, Clone, Copy)]
pub struct VolumeSnapshotCopyPolicy {
    pub max_bytes: u64,
    pub timeout: Duration,
}

impl VolumeSnapshotCopyPolicy {
    fn deadline(self) -> Result<Deadline> {
        if self.max_bytes == 0
            || self.max_bytes > MAX_VOLUME_SNAPSHOT_BYTES
            || self.timeout.is_zero()
            || self.timeout > Duration::from_secs(900)
        {
            return Err(invalid("volume snapshot copy policy exceeds bounds").into());
        }
        Ok(Deadline(Instant::now() + self.timeout))
    }
}

struct Deadline(Instant);
impl Deadline {
    fn check(&self) -> io::Result<()> {
        if Instant::now() >= self.0 {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "volume snapshot copy deadline",
            ));
        }
        Ok(())
    }
}

#[derive(PartialEq, Eq)]
struct Stamp {
    ctime: i64,
    ctime_ns: i64,
    mtime: i64,
    mtime_ns: i64,
}

fn read_only(file: &File) -> Result<()> {
    // SAFETY: F_GETFL has no output pointer and the descriptor is live.
    let kind = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
    if kind < 0 {
        return Err(io::Error::last_os_error().into());
    }
    if kind & (libc::O_ACCMODE | libc::O_PATH) != libc::O_RDONLY {
        return Err(invalid("volume snapshot input needs an ordinary read-only descriptor").into());
    }
    Ok(())
}

fn source_stamp(file: &File, slot: &VolumeSnapshotSlot) -> Result<Stamp> {
    read_only(file)?;
    let m = file.metadata()?;
    let birth = m.created()?.duration_since(UNIX_EPOCH)?;
    let expected = &slot.backing.backing;
    if !m.is_file()
        || m.uid() != 0
        || m.gid() != 10000
        || m.mode() & 0o7777 != 0o660
        || m.nlink() != 1
        || m.len() != slot.backing.capacity_bytes
        || m.dev() != expected.device
        || m.ino() != expected.inode
        || birth.as_secs() != expected.birth_seconds
        || birth.subsec_nanos() != expected.birth_nanoseconds
    {
        return Err(invalid("volume snapshot source is not its bound native backing").into());
    }
    Ok(Stamp {
        ctime: m.ctime(),
        ctime_ns: m.ctime_nsec(),
        mtime: m.mtime(),
        mtime_ns: m.mtime_nsec(),
    })
}

fn directory(file: &File) -> Result<()> {
    let metadata = file.metadata()?;
    if !metadata.is_dir()
        || metadata.uid() != 0
        || metadata.gid() != 0
        || metadata.mode() & 0o7777 != 0o700
    {
        return Err(
            invalid("volume snapshot output requires a protected directory descriptor").into(),
        );
    }
    Ok(())
}

fn anonymous(directory: &File) -> Result<File> {
    // SAFETY: a pinned directory and static single-component path are live.
    let fd = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            c".".as_ptr(),
            libc::O_TMPFILE | libc::O_RDWR | libc::O_CLOEXEC,
            0o600,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error().into());
    }
    // SAFETY: openat returned a new owned descriptor.
    let file = unsafe { File::from_raw_fd(fd) };
    let m = file.metadata()?;
    if !m.is_file() || m.uid() != 0 || m.gid() != 0 || m.nlink() != 0 || m.mode() & 0o7777 != 0o600
    {
        return Err(invalid("volume snapshot output is not a fresh private inode").into());
    }
    Ok(file)
}

fn reopen(file: &File) -> Result<File> {
    // Unlike try_clone(), reopening the special PID-local descriptor gives
    // each reader its own cursor, including concurrent restores of one set.
    let new = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
    let original = file.metadata()?;
    let observed = new.metadata()?;
    if (original.dev(), original.ino()) != (observed.dev(), observed.ino()) {
        return Err(invalid("reopened volume input inode differs").into());
    }
    read_only(&new)?;
    Ok(new)
}

fn snapshot_input(file: &File, bytes: u64) -> Result<()> {
    read_only(file)?;
    let m = file.metadata()?;
    if !m.is_file()
        || m.uid() != 0
        || m.gid() != 0
        || m.mode() & 0o7777 != 0o400
        || m.nlink() > 1
        || m.len() != bytes
    {
        return Err(invalid("volume snapshot artifact backing or length differs").into());
    }
    Ok(())
}

/// Complete unpublished set. Unnamed outputs are collected automatically if
/// capture fails or this draft is dropped before the durable owner links them.
pub struct VolumeSnapshotDraft {
    manifest: VolumeSnapshotManifest,
    artifacts: Vec<File>,
}

impl VolumeSnapshotDraft {
    pub fn capture(
        intent: VolumeSnapshotIntent,
        frozen: GuestVolumeBarrierInfo,
        sources: &[File],
        destination: &File,
        policy: VolumeSnapshotCopyPolicy,
    ) -> Result<Self> {
        let deadline = policy.deadline()?;
        intent.validate(policy.max_bytes)?;
        frozen
            .validate(&intent.original, intent.barrier)
            .map_err(invalid)?;
        if frozen.phase != GuestBarrierPhase::Quiesced || sources.len() != intent.slots.len() {
            return Err(invalid("volume snapshot requires all original frozen inputs").into());
        }
        directory(destination)?;
        // Every original descriptor is checked before the first new inode.
        let originals = sources
            .iter()
            .zip(&intent.slots)
            .map(|(source, slot)| source_stamp(source, slot))
            .collect::<Result<Vec<_>>>()?;
        let mut objects = Vec::with_capacity(sources.len());
        let mut artifacts = Vec::with_capacity(sources.len());
        for (source, slot) in sources.iter().zip(&intent.slots) {
            let bytes = slot.backing.capacity_bytes;
            deadline.check()?;
            source.sync_all()?;
            deadline.check()?;
            let (output, sha256) = fileio::copy_checked(
                reopen(source)?,
                anonymous(destination)?,
                None,
                bytes,
                || deadline.check(),
            )?;
            output.set_permissions(Permissions::from_mode(0o400))?;
            output.sync_all()?;
            let sealed = reopen(&output)?;
            snapshot_input(&sealed, bytes)?;
            artifacts.push(sealed);
            objects.push(VolumeSnapshotArtifact {
                id: slot.artifact,
                sha256,
                size_bytes: bytes,
            });
        }
        for ((source, slot), expected) in sources.iter().zip(&intent.slots).zip(originals) {
            if source_stamp(source, slot)? != expected {
                return Err(invalid("original volume changed during group copy").into());
            }
        }
        deadline.check()?;
        let manifest = VolumeSnapshotManifest {
            format: 1,
            intent,
            frozen,
            artifacts: objects,
        };
        // Validate the complete group, never a prefix of its slots.
        manifest.reference()?;
        Ok(Self {
            manifest,
            artifacts,
        })
    }

    pub fn manifest(&self) -> &VolumeSnapshotManifest {
        &self.manifest
    }

    /// The durable snapshot store owns publication of these exact read-only
    /// descriptors, without accepting a user-supplied disk path.
    pub fn into_parts(self) -> (VolumeSnapshotManifest, Vec<File>) {
        (self.manifest, self.artifacts)
    }
}

/// A restore has private writable inodes with captured ext4 UUID lineage. The
/// caller separately reserves and publishes new volume and attachment IDs.
pub struct VolumeSnapshotRestoreDraft {
    reference: VolumeSnapshotReference,
    files: Vec<File>,
}

impl VolumeSnapshotRestoreDraft {
    pub fn materialize(
        manifest: &VolumeSnapshotManifest,
        original: &VolumeSnapshotReference,
        sources: &[File],
        destination: &File,
        policy: VolumeSnapshotCopyPolicy,
    ) -> Result<Self> {
        let deadline = policy.deadline()?;
        manifest.admit(original, policy.max_bytes)?;
        if sources.len() != manifest.artifacts.len() {
            return Err(invalid("volume restore source set is incomplete").into());
        }
        directory(destination)?;
        for (source, object) in sources.iter().zip(&manifest.artifacts) {
            snapshot_input(source, object.size_bytes)?;
        }
        let mut files = Vec::with_capacity(sources.len());
        for (source, object) in sources.iter().zip(&manifest.artifacts) {
            deadline.check()?;
            let (output, _) = fileio::copy_checked(
                reopen(source)?,
                anonymous(destination)?,
                Some(&object.sha256),
                object.size_bytes,
                || deadline.check(),
            )?;
            files.push(output);
        }
        deadline.check()?;
        Ok(Self {
            reference: original.clone(),
            files,
        })
    }

    pub fn into_parts(self) -> (VolumeSnapshotReference, Vec<File>) {
        (self.reference, self.files)
    }
}

#[cfg(test)]
pub(crate) mod tests;
