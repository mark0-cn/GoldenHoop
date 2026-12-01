//! Persistent native alias ownership. A VM root and fresh physical VM collection
//! proof are required; saved observations and administrator path strings are not.
use super::*;
use crate::control::volume_boot::{GuestVolumeBoot, MAX_BOOT_VOLUMES};
use crate::lifecycle::root::{VolumeTarget, VolumeTargetIdentity};
use crate::machine::VolumeVmGone;
use boot::{Link, Node, child, move_into, slot};
use prepared::{MountContext, require_flags, unique_mount};
use std::ffi::CString;

fn mutex_name(id: Uuid) -> String {
    format!("alias-{id}.lock")
}
fn record_name(id: Uuid) -> String {
    format!("alias-{id}.json")
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct VolumeBootBinding {
    pub store: Uuid,
    pub requests: Vec<ManagedVolumeAttachment>,
    pub guest: Option<GuestVolumeBoot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restored_references: Option<Vec<NativeVolumeReference>>,
}
impl VolumeBootBinding {
    pub(crate) fn validate(&self, installation: Uuid, target: Uuid) -> Result<()> {
        if self.store.is_nil() || self.requests.is_empty() || self.requests.len() > MAX_BOOT_VOLUMES
        {
            return Err(invalid("native VM volume binding exceeds bounds").into());
        }
        let mut volumes = std::collections::BTreeSet::new();
        let mut attachments = std::collections::BTreeSet::new();
        for (index, request) in self.requests.iter().enumerate() {
            request.validate()?;
            if request.volume.installation != installation
                || request.target != target
                || !volumes.insert(request.volume.volume)
                || !attachments.insert(request.attachment)
                || index > 0
                    && self.requests[index - 1].mount_name.as_str() >= request.mount_name.as_str()
            {
                return Err(invalid("native VM original volume intent differs").into());
            }
        }
        if let Some(originals) = &self.restored_references {
            if originals.len() != self.requests.len()
                || !originals.iter().any(|r| r.restored.is_some())
            {
                return Err(
                    invalid("native restored volume set differs from original requests").into(),
                );
            }
            for (reference, request) in originals.iter().zip(&self.requests) {
                reference.validate_for(&request.volume)?;
                if reference.store != self.store
                    || reference.fingerprint()? != request.reference_sha256
                    || reference
                        .restored
                        .as_ref()
                        .is_some_and(|origin| origin.read_only != request.read_only)
                {
                    return Err(
                        invalid("native restored volume identity or access mode differs").into(),
                    );
                }
            }
        }
        if let Some(guest) = &self.guest {
            guest.validate(guest.generation).map_err(invalid)?;
            if guest.devices.len() != self.requests.len()
                || guest.devices.iter().zip(&self.requests).enumerate().any(
                    |(slot, (device, request))| {
                        let uuid = self
                            .restored_references
                            .as_ref()
                            .map_or(request.volume.generation, |originals| {
                                originals[slot].filesystem_uuid
                            });
                        device.mount_name != request.mount_name
                            || device.read_only != request.read_only
                            || device.filesystem_uuid != uuid
                            || device.capacity_bytes != request.volume.spec.capacity_bytes
                    },
                )
            {
                return Err(
                    invalid("native VM guest volume plan differs from original requests").into(),
                );
            }
        }
        Ok(())
    }
    pub(crate) fn same_intent(&self, other: &Self) -> bool {
        self.store == other.store
            && self.requests == other.requests
            && self.restored_references == other.restored_references
    }
    pub(crate) fn digest(&self, base: &str) -> Result<String> {
        if !sha(base) {
            return Err(invalid("native VM base request digest differs").into());
        }
        let mut hash = Sha256::new();
        if let Some(originals) = &self.restored_references {
            hash.update(b"goldenhoop.native-volume-vm.v2\0");
            hash.update(base.as_bytes());
            hash.update(serde_json::to_vec(&(
                self.store,
                &self.requests,
                originals,
            ))?);
        } else {
            hash.update(b"goldenhoop.native-volume-vm.v1\0");
            hash.update(base.as_bytes());
            hash.update(serde_json::to_vec(&(self.store, &self.requests))?);
        }
        Ok(format!("{:x}", hash.finalize()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    format: u16,
    store: Uuid,
    target: VolumeTargetIdentity,
    requests: Vec<ManagedVolumeAttachment>,
    producer: Actor,
    context: MountContext,
}
impl Header {
    fn key(&self) -> Uuid {
        self.target.owner.generation
    }
    fn validate(&self, root: &Root) -> Result<()> {
        self.target.validate()?;
        self.producer.validate()?;
        VolumeBootBinding {
            store: self.store,
            requests: self.requests.clone(),
            guest: None,
            restored_references: None,
        }
        .validate(root.installation(), self.target.owner.sandbox_id)?;
        if self.format != 1
            || root.version() != 2
            || self.store != root.store()
            || self.target.owner.installation_id != root.installation()
            || self.producer.process != self.target.root.producer
        {
            return Err(invalid("native alias original header differs").into());
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MountState {
    placeholder: BackingIdentity,
    parent_mount_id: u64,
    anchor_id: u64,
    anchor: Node,
    links: Vec<Link>,
    guest: GuestVolumeBoot,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Planned,
    Prepared,
    Publishing,
    Published,
    Collecting,
    Collected,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AliasRecord {
    header: Header,
    mutex: BackingIdentity,
    state: Option<MountState>,
    phase: Phase,
    closed: bool,
}
impl AliasRecord {
    fn validate(&self, root: &Root) -> Result<()> {
        self.header.validate(root)?;
        if matches!(self.phase, Phase::Collecting | Phase::Collected) && !self.closed
            || !matches!(
                self.phase,
                Phase::Planned | Phase::Collecting | Phase::Collected
            ) && self.state.is_none()
        {
            return Err(invalid("native alias phase or closure differs").into());
        }
        if let Some(state) = &self.state {
            state.guest.validate(self.header.key()).map_err(invalid)?;
            if state.links.len() != self.header.requests.len()
                || state.guest.devices.len() != state.links.len()
                || state.anchor_id == 0
                || state.parent_mount_id == 0
            {
                return Err(invalid("native alias mount inventory differs").into());
            }
            let mut ids = std::collections::BTreeSet::from([state.anchor_id]);
            for (index, ((link, request), device)) in state
                .links
                .iter()
                .zip(&self.header.requests)
                .zip(&state.guest.devices)
                .enumerate()
            {
                link.reference.validate_for(&request.volume)?;
                if link.request != *request
                    || link.reference.store != root.store()
                    || link.slot != slot(index)?
                    || link.reference.fingerprint()? != request.reference_sha256
                    || link
                        .reference
                        .restored
                        .as_ref()
                        .is_some_and(|origin| origin.read_only != request.read_only)
                    || link.mount_unique_id == 0
                    || !ids.insert(link.mount_unique_id)
                    || link.placeholder.inode == 0
                    || link.serial
                        != crate::control::volume_boot::firecracker_file_serial(
                            link.reference.backing.device,
                            0,
                            link.reference.backing.inode,
                        )
                    || device.mount_name != request.mount_name
                    || device.serial != link.serial
                    || device.filesystem_uuid != link.reference.filesystem_uuid
                    || device.capacity_bytes != link.reference.capacity_bytes
                    || device.read_only != request.read_only
                {
                    return Err(invalid("native alias original file mount identity differs").into());
                }
            }
        }
        Ok(())
    }
}

// Linux6.8 statmount UAPI VER0. Query only basic fields: no variable strings or
// newer namespace/FD extensions. Native jailed VMs are Linux x86_64 only.
#[repr(C)]
struct MountRequest {
    size: u32,
    spare: u32,
    id: u64,
    mask: u64,
}
#[repr(C)]
struct MountStatus {
    size: u32,
    spare: u32,
    mask: u64,
    dev_major: u32,
    dev_minor: u32,
    magic: u64,
    sb_flags: u32,
    fs_type: u32,
    id: u64,
    parent: u64,
    old_id: u32,
    old_parent: u32,
    attributes: u64,
    propagation: u64,
    peer: u64,
    master: u64,
    propagate_from: u64,
    root: u32,
    point: u32,
    reserved: [u64; 50],
}
fn status(id: u64) -> Result<Option<MountStatus>> {
    if !cfg!(target_arch = "x86_64") {
        return Err(prepared::unsupported(
            "native alias mount identity requires the configured x86_64 host",
        ));
    }
    let request = MountRequest {
        size: 24,
        spare: 0,
        id,
        mask: 2,
    };
    let mut output: MountStatus = unsafe { std::mem::zeroed() };
    let result = unsafe {
        libc::syscall(
            457 as libc::c_long,
            &request as *const MountRequest,
            &mut output as *mut MountStatus,
            std::mem::size_of::<MountStatus>(),
            0u32,
        )
    };
    if result < 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ENOENT) {
            return Ok(None);
        }
        if matches!(
            error.raw_os_error(),
            Some(libc::ENOSYS | libc::EPERM | libc::EINVAL | libc::EOPNOTSUPP)
        ) {
            return Err(prepared::unsupported(
                "native aliases require original unique-ID statmount observations",
            ));
        }
        return Err(error.into());
    }
    if output.mask & 2 == 0
        || output.id != id
        || output.size as usize > std::mem::size_of::<MountStatus>()
        || output.size < 112
    {
        return Err(invalid("native kernel mount status differs").into());
    }
    Ok(Some(output))
}
fn private_status(id: u64) -> Result<()> {
    let value = status(id)?.ok_or_else(|| invalid("original named mount absent"))?;
    if value.propagation != libc::MS_PRIVATE {
        return Err(invalid("native alias mount propagation differs").into());
    }
    Ok(())
}
fn private_destination(target: &VolumeTarget) -> Result<()> {
    let value = status(unique_mount(&target.jail)?)?
        .ok_or_else(|| invalid("native alias destination mount is absent"))?;
    if value.propagation != libc::MS_PRIVATE {
        return Err(prepared::unsupported(
            "native volume publication requires a private destination mount; run the installation in an independently held private mount namespace",
        ));
    }
    Ok(())
}

/// Bind a verified volume probe to the actual installation destination mount
/// and to its current propagation, not just to textual configuration paths.
pub(crate) fn volume_probe_mount_identity(data_root: &Path) -> Result<String> {
    let root = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_CLOEXEC)
        .open(data_root)?;
    let id = unique_mount(&root)?;
    private_status(id)?;
    let binding = (MountContext::current()?, id, BackingIdentity::of(&root)?);
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&binding)?)
    ))
}
fn placeholder(
    target: &VolumeTarget,
    identity: &BackingIdentity,
    parent_mount_id: u64,
) -> Result<()> {
    target.verify()?;
    let file = child(&target.jail, "volumes", libc::O_RDONLY | libc::O_DIRECTORY)?;
    let metadata = file.metadata()?;
    if unique_mount(&target.jail)? != parent_mount_id
        || unique_mount(&file)? != parent_mount_id
        || BackingIdentity::of(&file)? != *identity
        || !metadata.is_dir()
        || metadata.uid() != 0
        || metadata.gid() != 0
        || metadata.mode() & 0o7777 != 0o550
    {
        return Err(invalid("original native alias target placeholder differs").into());
    }
    Ok(())
}
fn observed_tree(target: &VolumeTarget, header: &Header, state: &MountState) -> Result<()> {
    target.verify()?;
    if target.identity != header.target || MountContext::current()? != header.context {
        return Err(invalid("native alias VM or namespace differs").into());
    }
    let anchor = child(&target.jail, "volumes", libc::O_RDONLY | libc::O_DIRECTORY)?;
    if unique_mount(&anchor)? != state.anchor_id || Node::of(&anchor)? != state.anchor {
        return Err(invalid("original native alias anchor differs").into());
    }
    require_flags(&anchor, true)?;
    private_status(state.anchor_id)?;
    let metadata = anchor.metadata()?;
    if metadata.uid() != 0 || metadata.gid() != VMM_GROUP || metadata.mode() & 0o7777 != 0o550 {
        return Err(invalid("native alias anchor owner differs").into());
    }
    for link in &state.links {
        let file = child(&anchor, &link.slot, libc::O_PATH)?;
        if unique_mount(&file)? != link.mount_unique_id
            || BackingIdentity::of(&file)? != link.reference.backing
        {
            return Err(invalid("original native alias file differs").into());
        }
        require_flags(&file, link.request.read_only)?;
        private_status(link.mount_unique_id)?;
    }
    Ok(())
}
fn unmount(parent: &File, name: &str, id: u64) -> Result<()> {
    {
        let original = child(parent, name, libc::O_PATH)?;
        if unique_mount(&original)? != id {
            return Err(invalid("foreign native mount is preserved").into());
        }
        private_status(id)?;
    }
    // Own target FDs must close before non-lazy unmount. The held parent and
    // original private read-only namespace boundary protect this component.
    let name = CString::new(format!("/proc/self/fd/{}/{name}", parent.as_raw_fd()))?;
    if unsafe { libc::umount2(name.as_ptr(), libc::UMOUNT_NOFOLLOW) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    if status(id)?.is_some() {
        return Err(invalid("original native mount remains present").into());
    }
    Ok(())
}

pub(crate) struct NativeNamedVolumeBoot {
    pub boot: NativePreparedVolumeBoot,
    _group: File,
    header: Header,
    state: MountState,
}
impl NativeNamedVolumeBoot {
    pub(crate) fn guest(&self) -> &GuestVolumeBoot {
        &self.state.guest
    }
    pub(crate) fn verify(&self, target: &VolumeTarget) -> Result<()> {
        observed_tree(target, &self.header, &self.state)
    }
    pub(crate) fn drives(&self) -> Result<Vec<crate::models::DataDrive>> {
        self.state
            .links
            .iter()
            .enumerate()
            .map(|(i, link)| {
                crate::models::DataDrive::new(i, link.request.read_only).map_err(Into::into)
            })
            .collect()
    }
}

impl NativeVolumeStore {
    /// Recheck the entire installation, including tombstones for older VM
    /// generations no longer named by their sandbox journal.
    pub(crate) fn namespace_drain_inventory(&self) -> Result<(usize, usize)> {
        let _quota = self.root.quota(true)?;
        let mut aliases = std::collections::BTreeSet::new();
        for scope in self.root.scopes()? {
            for (prefix, json, lock) in [
                (
                    "alias-",
                    record_name as fn(Uuid) -> String,
                    mutex_name as fn(Uuid) -> String,
                ),
                ("lease-", lease_record, lease_mutex),
            ] {
                let ids = scope.names(prefix, ".lock")?;
                for id in scope.names(prefix, ".json")? {
                    if !scope.exists(&lock(id))? {
                        return Err(
                            invalid("native mount or lease journal has no original mutex").into(),
                        );
                    }
                }
                for id in ids {
                    self.recover(&scope, &[&lock(id), &json(id)])?;
                    if prefix == "lease-" {
                        continue;
                    }
                    if aliases.len() >= MAX_LEASES || !aliases.insert(id) {
                        return Err(invalid(
                            "native alias history exceeds bounds or repeats an identity",
                        )
                        .into());
                    }
                    let header: Header = scope.read(&lock(id))?.ok_or_else(|| {
                        invalid("native alias header disappeared during installed drain")
                    })?;
                    header.validate(&self.root)?;
                    let record = self
                        .alias_load(&scope, &header)?
                        .ok_or_else(|| invalid("native alias settlement is missing"))?;
                    if !scope.contains(id)
                        || header.key() != id
                        || header.context != MountContext::current()?
                        || !record.closed
                        || record.phase != Phase::Collected
                        || scope.identity(&lock(id))? != record.mutex
                    {
                        return Err(invalid(
                            "original native alias collection remains unconfirmed",
                        )
                        .into());
                    }
                    header.producer.stopped_or_current()?;
                    if let Some(state) = record.state {
                        if status(state.anchor_id)?.is_some() {
                            return Err(
                                invalid("original native alias anchor remains mounted").into()
                            );
                        }
                        for link in state.links {
                            if status(link.mount_unique_id)?.is_some() {
                                return Err(
                                    invalid("original native file alias remains mounted").into()
                                );
                            }
                        }
                    }
                }
            }
        }
        let leases = self.lease_headers()?;
        if leases.iter().any(|(_, lease)| {
            lease.as_ref().is_none_or(|lease| {
                !lease.closed || lease.alias.is_some_and(|id| !aliases.contains(&id))
            })
        }) {
            return Err(
                invalid("original native attachment lease collection remains unconfirmed").into(),
            );
        }
        Ok((aliases.len(), leases.len()))
    }

    pub(crate) fn has_alias_header(&self, generation: Uuid) -> Result<bool> {
        let _quota = self.root.quota(true)?;
        self.recover_all_headers()?;
        let scope = self.root.scope(generation)?;
        let header: Option<Header> = scope.read(&mutex_name(generation))?;
        if let Some(header) = &header {
            header.validate(&self.root)?;
            if header.key() != generation {
                return Err(invalid("original alias header generation differs").into());
            }
        }
        Ok(header.is_some())
    }
    pub(crate) fn verify_aliases(
        &self,
        target: &VolumeTarget,
        binding: &VolumeBootBinding,
    ) -> Result<()> {
        let _quota = self.root.quota(false)?;
        self.observed_aliases(target, binding)?;
        Ok(())
    }

    fn observed_aliases(
        &self,
        target: &VolumeTarget,
        binding: &VolumeBootBinding,
    ) -> Result<MountState> {
        binding.validate(self.root.installation(), target.identity.owner.sandbox_id)?;
        if binding.store != self.root.store() {
            return Err(invalid("native observed VM volume store differs").into());
        }
        let scope = self.root.scope(target.identity.owner.generation)?;
        let header: Header = scope
            .read(&mutex_name(target.identity.owner.generation))?
            .ok_or_else(|| invalid("native VM alias header absent"))?;
        header.validate(&self.root)?;
        if header.target != target.identity || header.requests != binding.requests {
            return Err(invalid("native observed VM alias intent differs").into());
        }
        let record = self
            .alias_load(&scope, &header)?
            .ok_or_else(|| invalid("native observed VM alias journal absent"))?;
        let state = record
            .state
            .as_ref()
            .ok_or_else(|| invalid("native VM aliases remain unconfirmed"))?;
        if record.closed
            || record.phase != Phase::Published
            || binding.guest.as_ref() != Some(&state.guest)
            || scope.identity(&mutex_name(header.key()))? != record.mutex
        {
            return Err(invalid("native VM alias publication differs").into());
        }
        for request in &header.requests {
            let lease_scope = self.root.scope(request.attachment)?;
            let lease: LeaseRecord = lease_scope
                .read(&lease_record(request.attachment))?
                .ok_or_else(|| invalid("native VM original volume lease absent"))?;
            lease.validate(&self.root)?;
            if lease.request != *request
                || lease.closed
                || !lease.dispatched
                || lease.alias != Some(header.key())
                || lease_scope.identity(&lease_mutex(request.attachment))? != lease.mutex
            {
                return Err(invalid("native VM original volume lease differs").into());
            }
        }
        observed_tree(target, &header, state)?;
        Ok(state.clone())
    }

    /// An owning VM operation retains its exact lifecycle hold during use of
    /// these read-only descriptors. No request path or reconstructed file is used.
    pub(crate) fn snapshot_sources(
        &self,
        target: &VolumeTarget,
        binding: &VolumeBootBinding,
    ) -> Result<Vec<(NativeVolumeReference, File)>> {
        let _quota = self.root.quota(false)?;
        let state = self.observed_aliases(target, binding)?;
        let anchor = child(&target.jail, "volumes", libc::O_RDONLY | libc::O_DIRECTORY)?;
        if unique_mount(&anchor)? != state.anchor_id || Node::of(&anchor)? != state.anchor {
            return Err(invalid("original data volume snapshot anchor changed").into());
        }
        let mut inputs = Vec::with_capacity(state.links.len());
        for link in &state.links {
            let file = child(&anchor, &link.slot, libc::O_RDONLY)?;
            if unique_mount(&file)? != link.mount_unique_id
                || BackingIdentity::of(&file)? != link.reference.backing
            {
                return Err(invalid("original data volume snapshot source changed").into());
            }
            require_flags(&file, link.request.read_only)?;
            inputs.push((link.reference.clone(), file));
        }
        Ok(inputs)
    }
    pub(crate) fn aliases_collected(
        &self,
        owner: &crate::lifecycle::VmOwner,
        root: Option<&crate::lifecycle::root::Receipt>,
        binding: &VolumeBootBinding,
    ) -> Result<bool> {
        binding.validate(self.root.installation(), owner.sandbox_id)?;
        if binding.store != self.root.store() {
            return Err(invalid("native collected VM volume store differs").into());
        }
        let _quota = self.root.quota(false)?;
        let scope = self.root.scope(owner.generation)?;
        let Some(header) = scope.read::<Header>(&mutex_name(owner.generation))? else {
            return Ok(true);
        };
        header.validate(&self.root)?;
        if header.target.owner != *owner
            || Some(&header.target.root) != root
            || header.requests != binding.requests
            || MountContext::current()? != header.context
        {
            return Err(invalid("native collected VM alias identity differs").into());
        }
        let Some(record) = self.alias_load(&scope, &header)? else {
            return Ok(false);
        };
        if !record.closed || record.phase != Phase::Collected {
            return Ok(false);
        }
        if scope.identity(&mutex_name(header.key()))? != record.mutex {
            return Err(invalid("native collected VM alias mutex changed").into());
        }
        if let Some(state) = &record.state {
            if status(state.anchor_id)?.is_some() {
                return Ok(false);
            }
            for link in &state.links {
                if status(link.mount_unique_id)?.is_some() {
                    return Ok(false);
                }
            }
        }
        for request in &header.requests {
            let scope = self.root.scope(request.attachment)?;
            if let Some(lease) = scope.read::<LeaseRecord>(&lease_record(request.attachment))? {
                lease.validate(&self.root)?;
                if lease.request != *request || lease.alias.is_some_and(|id| id != header.key()) {
                    return Err(invalid("native collected VM original lease differs").into());
                }
                if !lease.closed {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
    pub(super) fn validate_alias_pending(
        &self,
        scope: &Scope,
        name: &str,
        bytes: &[u8],
    ) -> Result<()> {
        let header = if name.ends_with(".lock") {
            serde_json::from_slice::<Header>(bytes)?
        } else {
            let record: AliasRecord = serde_json::from_slice(bytes)?;
            record.validate(&self.root)?;
            record.header
        };
        header.validate(&self.root)?;
        if !scope.contains(header.key())
            || name
                != if name.ends_with(".lock") {
                    mutex_name(header.key())
                } else {
                    record_name(header.key())
                }
        {
            return Err(invalid("native alias metadata filename differs").into());
        }
        Ok(())
    }
    fn alias_load(&self, scope: &Scope, header: &Header) -> Result<Option<AliasRecord>> {
        let value: Option<AliasRecord> = scope.read(&record_name(header.key()))?;
        if let Some(record) = &value {
            record.validate(&self.root)?;
            if record.header != *header {
                return Err(invalid("native alias original intent differs").into());
            }
        }
        Ok(value)
    }
    fn alias_save(&self, scope: &Scope, record: &AliasRecord, replace: bool) -> Result<()> {
        record.validate(&self.root)?;
        self.root.current()?;
        scope.write(&record_name(record.header.key()), record, replace)
    }
    pub(crate) fn publish_aliases(
        &self,
        target: &VolumeTarget,
        binding: &VolumeBootBinding,
        root_serial: String,
        before_publication: impl FnOnce(&GuestVolumeBoot) -> Result<()>,
    ) -> Result<NativeNamedVolumeBoot> {
        target.require_publisher()?;
        // Linux turns an attached tree shared when its destination is shared,
        // even if the detached tree was sealed private. Refuse before claims,
        // alias journals or mounts; never change the operator's host mounts.
        private_destination(target)?;
        binding.validate(self.root.installation(), target.identity.owner.sandbox_id)?;
        if binding.store != self.root.store() {
            return Err(invalid("native VM refers to another volume store").into());
        }
        let header = Header {
            format: 1,
            store: self.root.store(),
            target: target.identity.clone(),
            requests: binding.requests.clone(),
            producer: Actor::current()?,
            context: MountContext::current()?,
        };
        header.validate(&self.root)?;
        let scope = self.root.scope(header.key())?;
        let (group, mutex) = {
            let _quota = self.root.quota(true)?;
            self.recover_all_headers()?;
            let mut count = 0;
            for shard in self.root.scopes()? {
                for id in shard.names("alias-", ".lock")? {
                    count += 1;
                    if count >= MAX_LEASES {
                        return Err(invalid("native alias history exceeds bound").into());
                    }
                    let old: Header = shard
                        .read(&mutex_name(id))?
                        .ok_or_else(|| invalid("native alias header absent"))?;
                    old.validate(&self.root)?;
                    if old.target.owner.sandbox_id == header.target.owner.sandbox_id {
                        return Err(invalid("native VM alias identity is already spent; inspect or collect the original").into());
                    }
                }
            }
            let (group, mutex) = scope.mutex(&mutex_name(header.key()), &header, None)?;
            self.alias_save(
                &scope,
                &AliasRecord {
                    header: header.clone(),
                    mutex: mutex.clone(),
                    state: None,
                    phase: Phase::Planned,
                    closed: false,
                },
                false,
            )?;
            (group, mutex)
        };
        for request in &binding.requests {
            self.claim_alias(request, header.key())?;
        }
        let boot = self.prepare_boot_mounts_for(&binding.requests, Some(header.key()))?;
        let guest = boot.guest_plan(header.key(), root_serial)?;
        target.require_publisher()?;
        if unsafe { libc::mkdirat(target.jail.as_raw_fd(), c"volumes".as_ptr(), 0o550) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
        let target_file = child(&target.jail, "volumes", libc::O_RDONLY | libc::O_DIRECTORY)?;
        if unsafe { libc::fchown(target_file.as_raw_fd(), 0, 0) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
        target_file.set_permissions(std::fs::Permissions::from_mode(0o550))?;
        target.jail.sync_all()?;
        let state = MountState {
            placeholder: BackingIdentity::of(&target_file)?,
            parent_mount_id: unique_mount(&target.jail)?,
            anchor_id: boot.anchor_id,
            anchor: boot.anchor_node.clone(),
            links: boot.links.clone(),
            guest,
        };
        drop(target_file);
        {
            let _quota = self.root.quota(true)?;
            let mut record = self
                .alias_load(&scope, &header)?
                .ok_or_else(|| invalid("native alias plan disappeared"))?;
            if record.closed || record.mutex != mutex || record.phase != Phase::Planned {
                return Err(invalid("native alias admission is closed").into());
            }
            record.state = Some(state.clone());
            record.phase = Phase::Prepared;
            self.alias_save(&scope, &record, true)?;
        }
        before_publication(&state.guest)?;
        {
            let _quota = self.root.quota(true)?;
            target.require_publisher()?;
            self.root.sync_named_admission()?;
            let mut record = self
                .alias_load(&scope, &header)?
                .ok_or_else(|| invalid("native alias plan disappeared"))?;
            if record.closed || record.mutex != mutex || record.phase != Phase::Prepared {
                return Err(invalid("native alias publication is closed").into());
            }
            for link in &state.links {
                let volume_scope = self.root.scope(link.request.volume.volume)?;
                let volume = self
                    .load(&volume_scope, &link.request.volume)?
                    .ok_or_else(|| invalid("native backing disappeared"))?;
                self.ready(&volume_scope, &volume)?;
                if volume.reference.as_ref() != Some(&link.reference) {
                    return Err(invalid("native alias backing reference changed").into());
                }
                let lease_scope = self.root.scope(link.request.attachment)?;
                let mut lease: LeaseRecord = lease_scope
                    .read(&lease_record(link.request.attachment))?
                    .ok_or_else(|| invalid("native alias lease absent"))?;
                lease.validate(&self.root)?;
                if lease.request != link.request
                    || lease.closed
                    || lease.dispatched
                    || lease.alias != Some(header.key())
                {
                    return Err(invalid("native alias lease is closed or crossed").into());
                }
                lease.dispatched = true;
                lease_scope.write(&lease_record(link.request.attachment), &lease, true)?;
            }
            record.phase = Phase::Publishing;
            self.alias_save(&scope, &record, true)?;
            target.require_publisher()?;
            placeholder(target, &state.placeholder, state.parent_mount_id)?;
            private_destination(target)?;
            move_into(&boot.anchor, &target.jail, "volumes")?;
            observed_tree(target, &header, &state)?;
            record.phase = Phase::Published;
            self.alias_save(&scope, &record, true)?;
        }
        Ok(NativeNamedVolumeBoot {
            boot,
            _group: group,
            header,
            state,
        })
    }
    pub(crate) fn collect_aliases(
        &self,
        gone: &VolumeVmGone,
        target: Option<&VolumeTarget>,
        held: Option<NativeNamedVolumeBoot>,
        binding: &VolumeBootBinding,
    ) -> Result<()> {
        gone.verify()?;
        binding.validate(self.root.installation(), gone.owner().sandbox_id)?;
        if binding.store != self.root.store() {
            return Err(invalid("original VM volume store changed").into());
        }
        // Closing these private descriptors is safe only after positive original
        // VMM/cgroup collection. Retain the group mutex until collection ends.
        let held_group = held.map(|named| {
            let NativeNamedVolumeBoot {
                boot,
                _group,
                header: _,
                state: _,
            } = named;
            drop(boot);
            _group
        });
        let _quota = self.root.quota(true)?;
        self.recover_all_headers()?;
        let scope = self.root.scope(gone.owner().generation)?;
        self.recover(
            &scope,
            &[
                &mutex_name(gone.owner().generation),
                &record_name(gone.owner().generation),
            ],
        )?;
        let Some(header) = scope.read::<Header>(&mutex_name(gone.owner().generation))? else {
            return Ok(());
        };
        header.validate(&self.root)?;
        if &header.target.owner != gone.owner()
            || Some(&header.target.root) != gone.root()
            || header.requests != binding.requests
            || MountContext::current()? != header.context
        {
            return Err(invalid("original alias VM owner or observer context differs").into());
        }
        header.producer.stopped_or_current()?;
        let old = self.alias_load(&scope, &header)?;
        let mutex = scope.identity(&mutex_name(header.key()))?;
        if old.as_ref().is_some_and(|record| record.mutex != mutex) {
            return Err(invalid("native alias permanent mutex changed").into());
        }
        let _group = if let Some(group) = held_group {
            if BackingIdentity::of(&group)? != mutex {
                return Err(invalid("native alias original guard changed").into());
            }
            group
        } else {
            scope
                .mutex(&mutex_name(header.key()), &header, Some(&mutex))?
                .0
        };
        let mut record = old.unwrap_or(AliasRecord {
            header: header.clone(),
            mutex,
            state: None,
            phase: Phase::Planned,
            closed: false,
        });
        let replace = scope.exists(&record_name(header.key()))?;
        record.closed = true;
        record.phase = Phase::Collecting;
        self.alias_save(&scope, &record, replace)?;
        if let Some(state) = &record.state {
            if let Some(target) = target {
                if target.identity != header.target {
                    return Err(invalid("original alias jail changed").into());
                }
                let anchor = child(&target.jail, "volumes", libc::O_RDONLY | libc::O_DIRECTORY)?;
                let id = unique_mount(&anchor)?;
                if id == state.anchor_id {
                    if Node::of(&anchor)? != state.anchor {
                        return Err(invalid("original alias anchor inode changed").into());
                    }
                    require_flags(&anchor, true)?;
                    private_status(id)?;
                    for link in &state.links {
                        let file = child(&anchor, &link.slot, libc::O_PATH)?;
                        let current = unique_mount(&file)?;
                        if current == link.mount_unique_id {
                            if BackingIdentity::of(&file)? != link.reference.backing {
                                return Err(
                                    invalid("original alias backing identity changed").into()
                                );
                            }
                            drop(file);
                            unmount(&anchor, &link.slot, link.mount_unique_id)?;
                        } else if current != state.anchor_id
                            || Node::of(&file)? != link.placeholder
                            || status(link.mount_unique_id)?.is_some()
                        {
                            return Err(invalid("foreign alias file mount is preserved").into());
                        }
                    }
                    drop(anchor);
                    unmount(&target.jail, "volumes", state.anchor_id)?;
                    placeholder(target, &state.placeholder, state.parent_mount_id)?;
                } else {
                    drop(anchor);
                    placeholder(target, &state.placeholder, state.parent_mount_id)?;
                    if status(state.anchor_id)?.is_some() {
                        return Err(invalid("original alias moved or remains present").into());
                    }
                }
            } else if status(state.anchor_id)?.is_some() {
                return Err(invalid("original alias mount remains without its VM root").into());
            }
            for link in &state.links {
                if status(link.mount_unique_id)?.is_some() {
                    return Err(invalid("original alias file remains present").into());
                }
            }
        }
        gone.verify()?;
        for request in &header.requests {
            let scope = self.root.scope(request.attachment)?;
            self.recover(
                &scope,
                &[
                    &lease_mutex(request.attachment),
                    &lease_record(request.attachment),
                ],
            )?;
            let Some(mut lease) = scope.read::<LeaseRecord>(&lease_record(request.attachment))?
            else {
                continue;
            };
            lease.validate(&self.root)?;
            if lease.request != *request || lease.alias.is_some_and(|id| id != header.key()) {
                return Err(invalid("original alias lease belongs to another VM").into());
            }
            let h = LeaseHeader {
                format: 1,
                store: self.root.store(),
                request: request.clone(),
            };
            let _lease = scope.mutex(&lease_mutex(request.attachment), &h, Some(&lease.mutex))?;
            lease.closed = true;
            scope.write(&lease_record(request.attachment), &lease, true)?;
        }
        record.phase = Phase::Collected;
        self.alias_save(&scope, &record, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vm_digest_binds_attachments_but_readiness_progress_cannot_change_original_intent() {
        let installation = Uuid::new_v4();
        let target = Uuid::new_v4();
        let request = ManagedVolumeAttachment {
            attachment: Uuid::new_v4(),
            volume: ManagedVolumeRequest {
                installation,
                volume: Uuid::new_v4(),
                generation: Uuid::new_v4(),
                creation: Uuid::new_v4(),
                spec: goldenhoop_runtime::volumes::ManagedVolumeSpec {
                    profile: "local-firecracker".into(),
                    capacity_bytes: 4 * 1024 * 1024,
                },
            },
            reference_sha256: "b".repeat(64),
            target,
            mount_name: "data".into(),
            read_only: false,
        };
        let mut binding = VolumeBootBinding {
            store: Uuid::new_v4(),
            requests: vec![request],
            guest: None,
            restored_references: None,
        };
        binding.validate(installation, target).unwrap();
        let base = "a".repeat(64);
        let original = binding.clone();
        let digest = binding.digest(&base).unwrap();
        assert_ne!(digest, base);
        binding.guest = Some(GuestVolumeBoot {
            format: 1,
            generation: Uuid::new_v4(),
            root_serial: "123".into(),
            devices: vec![crate::control::volume_boot::GuestVolumeDevice {
                mount_name: "data".into(),
                serial: "456".into(),
                filesystem_uuid: binding.requests[0].volume.generation,
                capacity_bytes: 4 * 1024 * 1024,
                read_only: false,
            }],
        });
        binding.validate(installation, target).unwrap();
        assert!(binding.same_intent(&original));
        assert_eq!(binding.digest(&base).unwrap(), digest);
        for field in [
            "store",
            "target",
            "attachment",
            "reference",
            "name",
            "readonly",
        ] {
            let mut changed = original.clone();
            match field {
                "store" => changed.store = Uuid::new_v4(),
                "target" => changed.requests[0].target = Uuid::new_v4(),
                "attachment" => changed.requests[0].attachment = Uuid::new_v4(),
                "reference" => changed.requests[0].reference_sha256 = "c".repeat(64),
                "name" => changed.requests[0].mount_name = "other".into(),
                "readonly" => changed.requests[0].read_only = true,
                _ => unreachable!(),
            }
            assert!(!changed.same_intent(&original));
            assert_ne!(changed.digest(&base).unwrap(), digest, "{field}");
        }
        binding.guest.as_mut().unwrap().devices[0].filesystem_uuid = Uuid::new_v4();
        assert!(binding.validate(installation, target).is_err());
        assert!(original.digest("unknown").is_err());
    }
    #[test]
    fn statmount_ver0_layout_matches_linux_uapi() {
        assert_eq!(std::mem::size_of::<MountRequest>(), 24);
        assert_eq!(std::mem::size_of::<MountStatus>(), 512);
        assert_eq!(std::mem::offset_of!(MountStatus, id), 40);
        assert_eq!(std::mem::offset_of!(MountStatus, propagation), 72);
    }
}
