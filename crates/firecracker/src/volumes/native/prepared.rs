//! Detached file mounts only. The opaque handle exports neither a descriptor nor
//! a VMM path and cannot dispatch a named alias in store format1. Its original
//! lease mutex stays held for this opaque handle's lifetime. The recovery gate
//! observes original process death before closing its formerly held lease.
use super::*;
use std::os::fd::FromRawFd;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct MountContext {
    boot: Uuid,
    namespace_device: u64,
    namespace_inode: u64,
}
impl MountContext {
    pub(super) fn current() -> Result<Self> {
        let namespace = std::fs::metadata("/proc/thread-self/ns/mnt")?;
        let boot =
            Uuid::parse_str(std::fs::read_to_string("/proc/sys/kernel/random/boot_id")?.trim())?;
        if boot.is_nil() || namespace.ino() == 0 {
            return Err(invalid("native mount context is unconfirmed").into());
        }
        Ok(Self {
            boot,
            namespace_device: namespace.dev(),
            namespace_inode: namespace.ino(),
        })
    }
}

/// Descriptive kernel observations, not a named alias/guest mount or attach ACK.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NativeMountPreparationObservation {
    format: u16,
    store: Uuid,
    request_sha256: String,
    reference_sha256: String,
    context: MountContext,
    source_mount_unique_id: u64,
    detached_mount_unique_id: u64,
    backing: BackingIdentity,
    read_only: bool,
    no_suid: bool,
    no_device: bool,
    no_exec: bool,
    private_propagation_requested: bool,
    alias_dispatched: bool,
    descriptor_exported: bool,
}

/// Fields intentionally stay private. In particular there is no AsRawFd,
/// IntoRawFd, descriptor duplication, serialization or VMM publication method.
/// Named exposure will require an upgraded persistent store format first.
pub struct NativePreparedAttachment {
    // Rust drops fields in declaration order: no mount survives guard release.
    pub(super) mount: File,
    pub(super) _original_lease: File,
    pub(super) request: ManagedVolumeAttachment,
    pub(super) reference: NativeVolumeReference,
    observation: NativeMountPreparationObservation,
}
impl NativePreparedAttachment {
    pub fn observe(&self) -> Result<NativeMountPreparationObservation> {
        if self.observation.context != MountContext::current()?
            || self.observation.detached_mount_unique_id != unique_mount(&self.mount)?
        {
            return Err(invalid("original detached mount or namespace differs").into());
        }
        verify_mount(&self.mount, &self.request, &self.reference)?;
        Ok(self.observation.clone())
    }
}

pub(super) fn verify_mount(
    mount: &File,
    request: &ManagedVolumeAttachment,
    reference: &NativeVolumeReference,
) -> Result<()> {
    let metadata = mount.metadata()?;
    if BackingIdentity::of(mount)? != reference.backing
        || !metadata.is_file()
        || metadata.uid() != 0
        || metadata.gid() != VMM_GROUP
        || metadata.mode() & 0o7777 != 0o660
        || metadata.nlink() != 1
        || metadata.len() != request.volume.spec.capacity_bytes
    {
        return Err(
            invalid("detached mount original backing identity, owner or extent differs").into(),
        );
    }
    require_flags(mount, request.read_only)?;
    let flags = unsafe { libc::fcntl(mount.as_raw_fd(), libc::F_GETFD) };
    if flags < 0 || flags & libc::FD_CLOEXEC == 0 {
        return Err(invalid("detached mount descriptor inheritance differs").into());
    }
    // Observe actual write access through this mount, without writing a byte
    // and without returning that temporary descriptor to the caller.
    let opened = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(format!("/proc/self/fd/{}", mount.as_raw_fd()));
    match (request.read_only, opened) {
        (true, Err(error)) if error.raw_os_error() == Some(libc::EROFS) => (),
        (false, Ok(file)) => {
            if BackingIdentity::of(&file)? != reference.backing {
                return Err(invalid("mount write probe opened another inode").into());
            }
        }
        (_, Err(error)) => return Err(error.into()),
        (true, Ok(_)) => {
            return Err(invalid("read-only detached mount allowed a writable open").into());
        }
    }
    Ok(())
}

pub(super) fn unsupported(message: &str) -> Box<dyn std::error::Error + Send + Sync> {
    goldenhoop_protocol::ApiError::new(
        goldenhoop_protocol::ErrorCode::UnsupportedCapability,
        message,
    )
    .into()
}
pub(super) fn unique_mount(file: &File) -> Result<u64> {
    let mut value = std::mem::MaybeUninit::<libc::statx>::zeroed();
    let result = unsafe {
        libc::statx(
            file.as_raw_fd(),
            c"".as_ptr(),
            libc::AT_EMPTY_PATH | libc::AT_NO_AUTOMOUNT,
            libc::STATX_MNT_ID_UNIQUE,
            value.as_mut_ptr(),
        )
    };
    if result != 0 {
        let error = io::Error::last_os_error();
        if matches!(
            error.raw_os_error(),
            Some(libc::ENOSYS | libc::EINVAL | libc::EOPNOTSUPP)
        ) {
            return Err(unsupported(
                "native detached mounts require kernel unique mount identity support",
            ));
        }
        return Err(error.into());
    }
    let value = unsafe { value.assume_init() };
    if value.stx_mask & libc::STATX_MNT_ID_UNIQUE == 0 || value.stx_mnt_id == 0 {
        return Err(unsupported(
            "native detached mounts require unique, non-reused mount IDs; no legacy ID fallback",
        ));
    }
    Ok(value.stx_mnt_id)
}
pub(super) fn mount_flags(file: &File) -> Result<libc::c_ulong> {
    let mut value = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    if unsafe { libc::fstatvfs(file.as_raw_fd(), value.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(unsafe { value.assume_init() }.f_flag)
}
pub(super) fn require_flags(file: &File, read_only: bool) -> Result<()> {
    let flags = mount_flags(file)?;
    for (bit, expected) in [
        (libc::ST_RDONLY, read_only),
        (libc::ST_NOSUID, true),
        (libc::ST_NODEV, true),
        (libc::ST_NOEXEC, true),
    ] {
        if (flags & bit != 0) != expected {
            return Err(invalid("original detached mount protections differ").into());
        }
    }
    Ok(())
}
fn detached(file: &File, read_only: bool) -> Result<File> {
    let source_id = unique_mount(file)?; // Feature refusal precedes mount creation.
    if !read_only && mount_flags(file)? & libc::ST_RDONLY != 0 {
        return Err(
            invalid("native writable backing unexpectedly resides on a read-only mount").into(),
        );
    }
    let raw = unsafe {
        libc::syscall(
            libc::SYS_open_tree,
            file.as_raw_fd(),
            c"".as_ptr(),
            libc::AT_EMPTY_PATH as libc::c_uint | libc::OPEN_TREE_CLONE | libc::OPEN_TREE_CLOEXEC,
        )
    };
    if raw < 0 {
        let error = io::Error::last_os_error();
        if matches!(
            error.raw_os_error(),
            Some(libc::ENOSYS | libc::EPERM | libc::EOPNOTSUPP)
        ) {
            return Err(unsupported(
                "native detached mount creation is unavailable in this host context",
            ));
        }
        return Err(error.into());
    }
    let mount = unsafe { File::from_raw_fd(raw as i32) };
    let mut attributes: libc::mount_attr = unsafe { std::mem::zeroed() };
    attributes.attr_set =
        libc::MOUNT_ATTR_NOSUID | libc::MOUNT_ATTR_NODEV | libc::MOUNT_ATTR_NOEXEC;
    if read_only {
        attributes.attr_set |= libc::MOUNT_ATTR_RDONLY;
    }
    attributes.propagation = libc::MS_PRIVATE;
    if unsafe {
        libc::syscall(
            libc::SYS_mount_setattr,
            mount.as_raw_fd(),
            c"".as_ptr(),
            libc::AT_EMPTY_PATH,
            &attributes as *const libc::mount_attr,
            std::mem::size_of_val(&attributes),
        )
    } != 0
    {
        return Err(io::Error::last_os_error().into());
    }
    if unique_mount(&mount)? == source_id {
        return Err(
            invalid("mount preparation did not create an independent kernel object").into(),
        );
    }
    require_flags(&mount, read_only)?;
    Ok(mount)
}

impl NativeVolumeStore {
    /// Prepare only an opaque detached kernel object for an already reserved
    /// original lease. No filesystem name, VMM path or attach ACK is published.
    pub fn prepare_attachment(
        &self,
        request: &ManagedVolumeAttachment,
    ) -> Result<NativePreparedAttachment> {
        self.prepare_attachment_for(request, None)
    }
    pub(super) fn prepare_attachment_for(
        &self,
        request: &ManagedVolumeAttachment,
        alias: Option<Uuid>,
    ) -> Result<NativePreparedAttachment> {
        request.validate()?;
        self.request(&request.volume)?;
        let _quota = self.root.quota(true)?;
        self.recover_all_headers()?;
        let scope = self.root.scope(request.volume.volume)?;
        self.recover(
            &scope,
            &[
                &volume_record(request.volume.volume),
                &volume_mutex(request.volume.volume),
            ],
        )?;
        let record = self
            .load(&scope, &request.volume)?
            .ok_or_else(|| invalid("original native volume absent"))?;
        let (_volume, record) = self.locked_record(&scope, &request.volume, record)?;
        self.ready(&scope, &record)?;
        let reference = record.reference.as_ref().expect("ready reference");
        if reference.fingerprint()? != request.reference_sha256
            || reference
                .restored
                .as_ref()
                .is_some_and(|origin| origin.read_only != request.read_only)
        {
            return Err(invalid("mount preparation refers to another backing").into());
        }
        let lease_scope = self.root.scope(request.attachment)?;
        self.recover(
            &lease_scope,
            &[
                &lease_mutex(request.attachment),
                &lease_record(request.attachment),
            ],
        )?;
        let lease: LeaseRecord = lease_scope
            .read(&lease_record(request.attachment))?
            .ok_or_else(|| invalid("original attachment reservation absent"))?;
        lease.validate(&self.root)?;
        if lease.request != *request || lease.closed || lease.dispatched || lease.alias != alias {
            return Err(invalid("original mount reservation is closed or differs").into());
        }
        let header = LeaseHeader {
            format: 1,
            store: self.root.store(),
            request: request.clone(),
        };
        let (guard, _) = lease_scope.mutex(
            &lease_mutex(request.attachment),
            &header,
            Some(&lease.mutex),
        )?;
        let backing = scope
            .owned(record.disk.as_ref().expect("ready receipt"), false)?
            .ok_or_else(|| invalid("original native backing absent"))?;
        let context = MountContext::current()?;
        let source_mount_unique_id = unique_mount(&backing)?;
        let mount = detached(&backing, request.read_only)?;
        let observation = NativeMountPreparationObservation {
            format: 1,
            store: self.root.store(),
            request_sha256: request.fingerprint()?,
            reference_sha256: reference.fingerprint()?,
            context,
            source_mount_unique_id,
            detached_mount_unique_id: unique_mount(&mount)?,
            backing: reference.backing.clone(),
            read_only: request.read_only,
            no_suid: true,
            no_device: true,
            no_exec: true,
            private_propagation_requested: true,
            alias_dispatched: false,
            descriptor_exported: false,
        };
        let prepared = NativePreparedAttachment {
            mount,
            _original_lease: guard,
            request: request.clone(),
            reference: reference.clone(),
            observation,
        };
        prepared.observe()?;
        Ok(prepared)
    }
}
