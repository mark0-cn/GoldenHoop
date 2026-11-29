//! Assemble a bounded anonymous host tree without a temporary directory or
//! descriptor export. Named publication needs the original VM/alias journal.
use super::*;
use crate::control::volume_boot::{
    GuestVolumeBoot, GuestVolumeDevice, MAX_BOOT_VOLUMES, firecracker_file_serial,
};
use prepared::{MountContext, require_flags, unique_mount, unsupported, verify_mount};
use std::{
    ffi::{CStr, CString},
    os::fd::FromRawFd,
};

pub(super) fn slot(index: usize) -> Result<String> {
    if index >= MAX_BOOT_VOLUMES {
        return Err(invalid("native volume slot exceeds bound").into());
    }
    Ok(format!("disk-{index}.ext4"))
}
fn syscall_file(raw: libc::c_long) -> Result<File> {
    if raw < 0 {
        let error = io::Error::last_os_error();
        if matches!(
            error.raw_os_error(),
            Some(libc::ENOSYS | libc::EPERM | libc::EOPNOTSUPP)
        ) {
            return Err(unsupported(
                "native anonymous volume mount trees are unavailable in this host context",
            ));
        }
        return Err(error.into());
    }
    Ok(unsafe { File::from_raw_fd(raw as i32) })
}
fn configure(context: &File, key: &CStr, value: &CStr) -> Result<()> {
    // Linux mount UAPI FSCONFIG_SET_STRING=1; aux must be zero.
    if unsafe {
        libc::syscall(
            libc::SYS_fsconfig,
            context.as_raw_fd(),
            1u32,
            key.as_ptr(),
            value.as_ptr(),
            0i32,
        )
    } != 0
    {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}
fn anonymous_tree() -> Result<File> {
    let context =
        syscall_file(unsafe { libc::syscall(libc::SYS_fsopen, c"tmpfs".as_ptr(), 1u32) })?;
    for (key, value) in [
        (c"size", c"65536"),
        (c"nr_inodes", c"32"),
        (c"mode", c"0750"),
        (c"uid", c"0"),
        (c"gid", c"10000"),
    ] {
        configure(&context, key, value)?;
    }
    // Linux mount UAPI FSCONFIG_CMD_CREATE=6. Neither syscall exposes a name.
    if unsafe {
        libc::syscall(
            libc::SYS_fsconfig,
            context.as_raw_fd(),
            6u32,
            std::ptr::null::<libc::c_char>(),
            std::ptr::null::<libc::c_void>(),
            0i32,
        )
    } != 0
    {
        return Err(io::Error::last_os_error().into());
    }
    syscall_file(unsafe {
        libc::syscall(
            libc::SYS_fsmount,
            context.as_raw_fd(),
            1u32,
            (libc::MOUNT_ATTR_NOSUID | libc::MOUNT_ATTR_NODEV | libc::MOUNT_ATTR_NOEXEC) as u32,
        )
    })
}
pub(super) fn child(parent: &File, name: &str, flags: i32) -> Result<File> {
    if name.is_empty() || name == ".." || name.contains('/') || name.as_bytes().contains(&0) {
        return Err(invalid("native mount tree component differs").into());
    }
    let name = CString::new(name)?;
    let raw = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
        )
    };
    if raw < 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(unsafe { File::from_raw_fd(raw) })
}
pub(super) fn move_into(mount: &File, parent: &File, name: &str) -> Result<()> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') {
        return Err(invalid("native mount target differs").into());
    }
    let name = CString::new(name)?;
    if unsafe {
        libc::syscall(
            libc::SYS_move_mount,
            mount.as_raw_fd(),
            c"".as_ptr(),
            parent.as_raw_fd(),
            name.as_ptr(),
            0x00000004u32,
        )
    } != 0
    {
        // MOVE_MOUNT_F_EMPTY_PATH, no symlink/automount following.
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}
fn seal(anchor: &File) -> Result<()> {
    let directory = child(anchor, ".", libc::O_RDONLY | libc::O_DIRECTORY)?;
    directory.set_permissions(std::fs::Permissions::from_mode(0o550))?;
    let mut attributes: libc::mount_attr = unsafe { std::mem::zeroed() };
    attributes.attr_set = libc::MOUNT_ATTR_RDONLY
        | libc::MOUNT_ATTR_NOSUID
        | libc::MOUNT_ATTR_NODEV
        | libc::MOUNT_ATTR_NOEXEC;
    attributes.propagation = libc::MS_PRIVATE;
    if unsafe {
        libc::syscall(
            libc::SYS_mount_setattr,
            anchor.as_raw_fd(),
            c"".as_ptr(),
            libc::AT_EMPTY_PATH,
            &attributes as *const libc::mount_attr,
            std::mem::size_of_val(&attributes),
        )
    } != 0
    {
        return Err(io::Error::last_os_error().into());
    }
    require_flags(anchor, true)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Node {
    pub device: u64,
    pub inode: u64,
}
impl Node {
    pub(super) fn of(file: &File) -> Result<Self> {
        let metadata = file.metadata()?;
        if metadata.ino() == 0 {
            return Err(invalid("native mount node identity absent").into());
        }
        Ok(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Link {
    pub request: ManagedVolumeAttachment,
    pub reference: NativeVolumeReference,
    pub slot: String,
    pub mount_unique_id: u64,
    pub placeholder: Node,
    pub serial: String,
}
#[derive(Clone, Debug, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NativeVolumeBootPreparationObservation {
    context: MountContext,
    anchor_mount_unique_id: u64,
    anchor: Node,
    links: Vec<Link>,
    read_only_anchor: bool,
    named_alias_dispatched: bool,
    descriptor_exported: bool,
}

pub struct NativePreparedVolumeBoot {
    // All file/tree descriptors close before any original lease guard.
    pub(super) files: Vec<File>,
    pub(super) anchor: File,
    pub(super) leases: Vec<File>,
    pub(super) context: MountContext,
    pub(super) anchor_id: u64,
    pub(super) anchor_node: Node,
    pub(super) links: Vec<Link>,
}
impl NativePreparedVolumeBoot {
    pub fn observe(&self) -> Result<NativeVolumeBootPreparationObservation> {
        if MountContext::current()? != self.context
            || unique_mount(&self.anchor)? != self.anchor_id
            || Node::of(&self.anchor)? != self.anchor_node
            || self.files.len() != self.links.len()
            || self.leases.len() != self.links.len()
        {
            return Err(invalid("original anonymous volume mount tree differs").into());
        }
        require_flags(&self.anchor, true)?;
        let metadata = self.anchor.metadata()?;
        if !metadata.is_dir()
            || metadata.uid() != 0
            || metadata.gid() != VMM_GROUP
            || metadata.mode() & 0o7777 != 0o550
        {
            return Err(invalid("anonymous volume anchor ownership differs").into());
        }
        for (file, link) in self.files.iter().zip(&self.links) {
            verify_mount(file, &link.request, &link.reference)?;
            let named = child(&self.anchor, &link.slot, libc::O_PATH)?;
            if unique_mount(&named)? != link.mount_unique_id
                || unique_mount(file)? != link.mount_unique_id
                || BackingIdentity::of(&named)? != link.reference.backing
            {
                return Err(invalid("original anonymous volume file mount differs").into());
            }
        }
        Ok(NativeVolumeBootPreparationObservation {
            context: self.context.clone(),
            anchor_mount_unique_id: self.anchor_id,
            anchor: self.anchor_node.clone(),
            links: self.links.clone(),
            read_only_anchor: true,
            named_alias_dispatched: false,
            descriptor_exported: false,
        })
    }
    /// Descriptive boot data only; the VM owner must freshly obtain the root
    /// serial from its actual original rootfs file before named publication.
    pub fn guest_plan(&self, generation: Uuid, root_serial: String) -> Result<GuestVolumeBoot> {
        self.observe()?;
        let plan = GuestVolumeBoot {
            format: 1,
            generation,
            root_serial,
            devices: self
                .links
                .iter()
                .map(|link| GuestVolumeDevice {
                    mount_name: link.request.mount_name.clone(),
                    serial: link.serial.clone(),
                    filesystem_uuid: link.reference.filesystem_uuid,
                    capacity_bytes: link.reference.capacity_bytes,
                    read_only: link.request.read_only,
                })
                .collect(),
        };
        plan.encode(generation).map_err(invalid)?;
        Ok(plan)
    }
}

impl NativeVolumeStore {
    /// Assemble only an anonymous bounded tree for existing original leases.
    /// This cannot publish a VMM name or mint an attachment/guest mount ACK.
    pub fn prepare_boot_mounts(
        &self,
        requests: &[ManagedVolumeAttachment],
    ) -> Result<NativePreparedVolumeBoot> {
        self.prepare_boot_mounts_for(requests, None)
    }
    pub(super) fn prepare_boot_mounts_for(
        &self,
        requests: &[ManagedVolumeAttachment],
        alias: Option<Uuid>,
    ) -> Result<NativePreparedVolumeBoot> {
        self.root.current()?;
        if self.root.version() != 2 || requests.is_empty() || requests.len() > MAX_BOOT_VOLUMES {
            return Err(invalid(
                "native volume boot needs upgraded format2 and bounded attachments",
            )
            .into());
        }
        let target = requests[0].target;
        let mut volumes = std::collections::BTreeSet::new();
        let mut attachments = std::collections::BTreeSet::new();
        for (index, request) in requests.iter().enumerate() {
            request.validate()?;
            self.request(&request.volume)?;
            if request.target != target
                || !volumes.insert(request.volume.volume)
                || !attachments.insert(request.attachment)
                || index > 0
                    && requests[index - 1].mount_name.as_str() >= request.mount_name.as_str()
            {
                return Err(invalid(
                    "native volume boot target, order or attachment identity differs",
                )
                .into());
            }
        }
        let context = MountContext::current()?;
        let anchor = anonymous_tree()?;
        let anchor_id = unique_mount(&anchor)?;
        let anchor_node = Node::of(&anchor)?;
        let mut result = NativePreparedVolumeBoot {
            files: Vec::new(),
            anchor,
            leases: Vec::new(),
            context,
            anchor_id,
            anchor_node,
            links: Vec::new(),
        };
        for (index, request) in requests.iter().enumerate() {
            let prepared = self.prepare_attachment_for(request, alias)?;
            prepared.observe()?;
            let NativePreparedAttachment {
                mount,
                _original_lease,
                request,
                reference,
                ..
            } = prepared;
            // Transfer ownership into drop-ordered fields before every fallible
            // composition step, retaining each original attachment guard.
            result.files.push(mount);
            result.leases.push(_original_lease);
            let name = slot(index)?;
            let raw = unsafe {
                libc::openat(
                    result.anchor.as_raw_fd(),
                    CString::new(name.as_str())?.as_ptr(),
                    libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_RDONLY
                        | libc::O_CLOEXEC
                        | libc::O_NOFOLLOW,
                    0o440,
                )
            };
            if raw < 0 {
                return Err(io::Error::last_os_error().into());
            }
            let placeholder = unsafe { File::from_raw_fd(raw) };
            if unsafe { libc::fchown(placeholder.as_raw_fd(), 0, VMM_GROUP) } != 0 {
                return Err(io::Error::last_os_error().into());
            }
            let node = Node::of(&placeholder)?;
            let file = result.files.last().expect("inserted original mount");
            let identity = file.metadata()?;
            let serial = firecracker_file_serial(identity.dev(), identity.rdev(), identity.ino());
            let mount_unique_id = unique_mount(file)?;
            move_into(file, &result.anchor, &name)?;
            result.links.push(Link {
                request,
                reference,
                slot: name,
                mount_unique_id,
                placeholder: node,
                serial,
            });
        }
        seal(&result.anchor)?;
        result.observe()?;
        Ok(result)
    }
}
