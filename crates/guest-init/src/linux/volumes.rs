//! PID1-only device-bound mounts. No host paths or workload mount commands.
use super::{invalid, mount};
use goldenhoop_firecracker::control::volume_boot::{
    GuestVolumeBoot, GuestVolumeDevice, GuestVolumeMount, GuestVolumeMountReport,
};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{FileExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};
use uuid::Uuid;

const ANCHOR: &str = "/workspace/volumes";

fn small_string(path: &Path, limit: u64) -> io::Result<String> {
    let mut value = String::new();
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
        .open(path)?
        .take(limit + 1)
        .read_to_string(&mut value)?;
    if value.len() as u64 > limit {
        return Err(invalid("guest block observation exceeds bound"));
    }
    Ok(value)
}

fn serial(major: u32, minor: u32) -> io::Result<String> {
    let value = small_string(
        &PathBuf::from(format!("/sys/dev/block/{major}:{minor}/serial")),
        32,
    )?;
    let value = value.trim_end_matches('\n');
    if value.is_empty() || value.len() > 20 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid("guest virtio block serial is absent or invalid"));
    }
    Ok(value.into())
}

struct Block {
    file: File,
    major: u32,
    minor: u32,
}
impl Block {
    fn observe(&self, expected: &GuestVolumeDevice) -> io::Result<GuestVolumeDevice> {
        let metadata = self.file.metadata()?;
        if !metadata.file_type().is_block_device()
            || libc::major(metadata.rdev()) != self.major
            || libc::minor(metadata.rdev()) != self.minor
        {
            return Err(invalid("original guest block device differs"));
        }
        let mut capacity: u64 = 0;
        let mut read_only: libc::c_int = -1;
        // SAFETY: both block ioctls receive correctly sized live output values.
        if unsafe {
            libc::ioctl(
                self.file.as_raw_fd(),
                // Linux UAPI: _IOR(0x12, 114, size_t), output is u64.
                libc::_IOR::<libc::size_t>(0x12, 114) as _,
                &mut capacity,
            )
        } != 0
            || unsafe {
                libc::ioctl(
                    self.file.as_raw_fd(),
                    libc::_IO(0x12, 94) as _,
                    &mut read_only,
                )
            } != 0
        {
            return Err(io::Error::last_os_error());
        }
        if capacity != expected.capacity_bytes || read_only != i32::from(expected.read_only) {
            return Err(invalid("guest block capacity or read-only drive differs"));
        }
        let mut superblock = [0u8; 1024];
        self.file.read_exact_at(&mut superblock, 1024)?;
        let filesystem_uuid = superblock_identity(&superblock, capacity, expected.read_only)?;
        let observed = GuestVolumeDevice {
            mount_name: expected.mount_name.clone(),
            serial: serial(self.major, self.minor)?,
            filesystem_uuid,
            capacity_bytes: capacity,
            read_only: read_only == 1,
        };
        if observed != *expected {
            return Err(invalid("guest block serial or filesystem UUID differs"));
        }
        Ok(observed)
    }
}

fn superblock_identity(bytes: &[u8; 1024], capacity: u64, read_only: bool) -> io::Result<Uuid> {
    let word =
        |offset| u32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("fixed field"));
    let state = u16::from_le_bytes([bytes[0x3a], bytes[0x3b]]);
    let incompatible = word(0x60);
    let blocks = u64::from(word(0x04)) | (u64::from(word(0x150)) << 32);
    if bytes[0x38..0x3a] != [0x53, 0xef]
        || word(0x18) != 2 // Native formatter uses 4096-byte ext4 blocks.
        || blocks.checked_mul(4096) != Some(capacity)
        || state & 2 != 0
        || read_only && (state & 1 == 0 || incompatible & 4 != 0)
    {
        return Err(invalid(
            "guest ext4 geometry/state differs; read-only mounts require a clean filesystem",
        ));
    }
    let uuid = Uuid::from_bytes(bytes[0x68..0x78].try_into().expect("fixed UUID"));
    if uuid.is_nil() {
        return Err(invalid("guest volume filesystem UUID is absent"));
    }
    Ok(uuid)
}

fn discover(plan: &GuestVolumeBoot) -> io::Result<Vec<Block>> {
    let root = std::fs::metadata("/")?;
    if serial(libc::major(root.dev()), libc::minor(root.dev()))? != plan.root_serial {
        return Err(invalid(
            "guest root drive serial differs from original boot",
        ));
    }
    let mut candidates = Vec::new();
    for (index, entry) in std::fs::read_dir("/sys/block")?.enumerate() {
        if index >= 128 {
            return Err(invalid("guest block inventory exceeds bound"));
        }
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            return Err(invalid("invalid guest block name"));
        };
        if !name.starts_with("vd")
            || name.len() > 16
            || !name.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            continue;
        }
        let path = PathBuf::from("/dev").join(name);
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        let metadata = file.metadata()?;
        if !metadata.file_type().is_block_device() {
            return Err(invalid("guest virtio device is not a block device"));
        }
        let block = Block {
            file,
            major: libc::major(metadata.rdev()),
            minor: libc::minor(metadata.rdev()),
        };
        let value = serial(block.major, block.minor)?;
        candidates.push((value, block));
    }
    let mut devices = Vec::new();
    for expected in &plan.devices {
        let found: Vec<_> = candidates
            .iter()
            .enumerate()
            .filter(|(_, (value, _))| value == &expected.serial)
            .collect();
        if found.len() != 1 {
            return Err(invalid(
                "guest volume serial does not identify exactly one device",
            ));
        }
        let index = found[0].0;
        let block = &candidates[index].1;
        if block.file.metadata()?.rdev() == root.dev() {
            return Err(invalid("guest data volume resolves to the root device"));
        }
        block.observe(expected)?;
        devices.push(Block {
            file: block.file.try_clone()?,
            major: block.major,
            minor: block.minor,
        });
    }
    Ok(devices)
}

fn directory(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW)
        .open(path)
}
fn mount_id(file: &File) -> io::Result<u64> {
    let mut value = std::mem::MaybeUninit::<libc::statx>::uninit();
    if unsafe {
        libc::statx(
            file.as_raw_fd(),
            c"".as_ptr(),
            libc::AT_EMPTY_PATH | libc::AT_NO_AUTOMOUNT,
            libc::STATX_MNT_ID,
            value.as_mut_ptr(),
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    let value = unsafe { value.assume_init() };
    if value.stx_mask & libc::STATX_MNT_ID == 0 || value.stx_mnt_id == 0 {
        return Err(invalid("guest kernel mount identity is unavailable"));
    }
    Ok(value.stx_mnt_id)
}
fn flags(file: &File) -> io::Result<libc::c_ulong> {
    let mut value = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    if unsafe { libc::fstatvfs(file.as_raw_fd(), value.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { value.assume_init() }.f_flag)
}

pub(super) struct MountedVolumes {
    plan: GuestVolumeBoot,
    anchor: File,
    mounted: Vec<File>,
    blocks: Vec<Block>,
}
impl MountedVolumes {
    /// Open ordinary directory descriptors from PID1's original O_PATH pins.
    /// The request never supplies a host or guest pathname for a freeze ioctl.
    pub(super) fn writable_snapshot_mounts(
        &self,
        original: &GuestVolumeMountReport,
    ) -> io::Result<Vec<Option<File>>> {
        if !crate::is_guest_init_context() || &self.observe()? != original {
            return Err(invalid(
                "volume freeze requires the original PID1 mount set",
            ));
        }
        self.mounted
            .iter()
            .zip(&original.mounts)
            .map(|(held, mount)| {
                if mount.device.read_only {
                    return Ok(None);
                }
                // SAFETY: the pinned mount descriptor and static name are valid.
                let fd = unsafe {
                    libc::openat(
                        held.as_raw_fd(),
                        c".".as_ptr(),
                        libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                    )
                };
                if fd < 0 {
                    return Err(io::Error::last_os_error());
                }
                // SAFETY: successful openat returns a new owned descriptor.
                let file = unsafe { File::from_raw_fd(fd) };
                let pinned = held.metadata()?;
                let new = file.metadata()?;
                let mut filesystem = std::mem::MaybeUninit::<libc::statfs>::uninit();
                // SAFETY: the live descriptor and output allocation are valid.
                if unsafe { libc::fstatfs(file.as_raw_fd(), filesystem.as_mut_ptr()) } != 0 {
                    return Err(io::Error::last_os_error());
                }
                let filesystem = unsafe { filesystem.assume_init() };
                if mount_id(&file)? != mount.mount_id
                    || (new.dev(), new.ino()) != (pinned.dev(), pinned.ino())
                    || i128::from(filesystem.f_type) != 0xef53
                    || flags(&file)? & libc::ST_RDONLY != 0
                {
                    return Err(invalid(
                        "volume freeze descriptor is not the original writable ext4 mount",
                    ));
                }
                Ok(Some(file))
            })
            .collect()
    }

    pub(super) fn observe(&self) -> io::Result<GuestVolumeMountReport> {
        // Holding each original mount FD prevents legacy mount-ID reuse during
        // this PID1 lifetime. No persisted report grants host mount authority.
        let anchor = directory(Path::new(ANCHOR))?;
        let anchor_id = mount_id(&self.anchor)?;
        if mount_id(&anchor)? != anchor_id {
            return Err(invalid("original guest volume anchor was replaced"));
        }
        let anchor_flags = flags(&anchor)?;
        let mut mounts = Vec::new();
        for ((expected, block), held) in self
            .plan
            .devices
            .iter()
            .zip(&self.blocks)
            .zip(&self.mounted)
        {
            let device = block.observe(expected)?;
            let named = directory(&Path::new(ANCHOR).join(&expected.mount_name))?;
            let identity = held.metadata()?;
            let current = named.metadata()?;
            if mount_id(&named)? != mount_id(held)?
                || current.dev() != identity.dev()
                || current.ino() != identity.ino()
                || current.dev() != block.file.metadata()?.rdev()
            {
                return Err(invalid("original guest data mount or device was replaced"));
            }
            let observed = flags(&named)?;
            if (observed & libc::ST_RDONLY != 0) != expected.read_only {
                return Err(invalid(
                    "guest data filesystem read-only protection differs",
                ));
            }
            let block_read_only = device.read_only;
            mounts.push(GuestVolumeMount {
                device,
                major: block.major,
                minor: block.minor,
                mount_id: mount_id(&named)?,
                block_read_only,
                no_suid: observed & libc::ST_NOSUID != 0,
                no_device: observed & libc::ST_NODEV != 0,
            });
        }
        let report = GuestVolumeMountReport {
            plan: self.plan.clone(),
            anchor_mount_id: anchor_id,
            anchor_read_only: anchor_flags & libc::ST_RDONLY != 0,
            anchor_no_suid: anchor_flags & libc::ST_NOSUID != 0,
            anchor_no_device: anchor_flags & libc::ST_NODEV != 0,
            anchor_no_exec: anchor_flags & libc::ST_NOEXEC != 0,
            mounts,
        };
        report.validate(&self.plan).map_err(invalid)?;
        Ok(report)
    }
}

pub(super) fn prepare(plan: &GuestVolumeBoot) -> io::Result<MountedVolumes> {
    if !crate::is_guest_init_context() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "volume mounting requires guest root PID1",
        ));
    }
    plan.validate(plan.generation).map_err(invalid)?;
    let blocks = discover(plan)?; // All identities precede the first mount effect.
    let parent = std::fs::symlink_metadata("/workspace")?;
    let root = std::fs::metadata("/")?;
    if !parent.is_dir()
        || parent.file_type().is_symlink()
        || root.uid() != 0
        || root.mode() & 0o022 != 0
    {
        return Err(invalid("guest workspace volume boundary is not protected"));
    }
    std::fs::create_dir(ANCHOR)?; // A pre-existing name grants no mount authority.
    for device in &plan.devices {
        std::fs::create_dir(Path::new(ANCHOR).join(&device.mount_name))?;
    }
    std::fs::set_permissions(ANCHOR, std::fs::Permissions::from_mode(0o555))?;
    mount(ANCHOR, ANCHOR, "none", libc::MS_BIND, "")?;
    mount("none", ANCHOR, "none", libc::MS_PRIVATE, "")?;
    let mut mounted = Vec::new();
    for (expected, block) in plan.devices.iter().zip(&blocks) {
        let source = format!("/proc/self/fd/{}", block.file.as_raw_fd());
        let target = format!("{ANCHOR}/{}", expected.mount_name);
        let flags = libc::MS_NOSUID
            | libc::MS_NODEV
            | if expected.read_only {
                libc::MS_RDONLY
            } else {
                0
            };
        mount(&source, &target, "ext4", flags, "errors=remount-ro")?;
        mounted.push(directory(Path::new(&target))?);
    }
    mount(
        ANCHOR,
        ANCHOR,
        "none",
        libc::MS_BIND
            | libc::MS_REMOUNT
            | libc::MS_RDONLY
            | libc::MS_NOSUID
            | libc::MS_NODEV
            | libc::MS_NOEXEC,
        "",
    )?;
    let mounts = MountedVolumes {
        plan: plan.clone(),
        anchor: directory(Path::new(ANCHOR))?,
        mounted,
        blocks,
    };
    mounts.observe()?;
    Ok(mounts)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn superblock() -> ([u8; 1024], Uuid) {
        let uuid = Uuid::new_v4();
        let mut bytes = [0; 1024];
        bytes[4..8].copy_from_slice(&1024u32.to_le_bytes());
        bytes[0x18..0x1c].copy_from_slice(&2u32.to_le_bytes());
        bytes[0x38..0x3a].copy_from_slice(&[0x53, 0xef]);
        bytes[0x3a..0x3c].copy_from_slice(&1u16.to_le_bytes());
        bytes[0x68..0x78].copy_from_slice(uuid.as_bytes());
        (bytes, uuid)
    }
    #[test]
    fn dirty_read_only_filesystems_refuse_replay_and_geometry_is_checked_before_mount() {
        let (mut bytes, uuid) = superblock();
        assert_eq!(
            superblock_identity(&bytes, 4 * 1024 * 1024, true).unwrap(),
            uuid
        );
        bytes[0x60..0x64].copy_from_slice(&4u32.to_le_bytes());
        assert!(superblock_identity(&bytes, 4 * 1024 * 1024, true).is_err());
        assert_eq!(
            superblock_identity(&bytes, 4 * 1024 * 1024, false).unwrap(),
            uuid
        );
        assert!(superblock_identity(&bytes, 8 * 1024 * 1024, false).is_err());
        bytes[0x3a..0x3c].copy_from_slice(&2u16.to_le_bytes());
        assert!(superblock_identity(&bytes, 4 * 1024 * 1024, false).is_err());
    }
    #[test]
    fn host_process_never_mounts_a_guest_volume() {
        if crate::is_guest_init_context() {
            return;
        }
        let plan = GuestVolumeBoot {
            format: 1,
            generation: Uuid::new_v4(),
            root_serial: "1".into(),
            devices: vec![],
        };
        assert!(
            matches!(prepare(&plan), Err(error) if error.kind()==io::ErrorKind::PermissionDenied)
        );
    }
}
