//! Local KVM volumes on the installation's registered PVC. Only the worker
//! may attach a file. The API grants a single workspace lease, and cleanup
//! releases it only after Kubernetes has removed the original launcher.
use super::*;
use goldenhoop_protocol::CreateSandbox;
mod boot;
use super::desktop::{Operation, Reply, Request, Slot, Target};
use super::registry::{atomic, lock, read};
pub(super) use boot::Boot;
use goldenhoop_protocol::capacity::MIB;
use goldenhoop_runtime::RuntimeHandle;
use std::fs::{self, File};

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Retain {
    Project,
    Memory,
}
#[derive(Clone, Serialize, Deserialize, Debug)]
pub(super) struct Layer {
    pub(super) project: Uuid,
    pub(super) actor: Uuid,
    pub(super) image: Uuid,
    reference: String,
    pub(super) mode: Retain,
    pub(super) bytes: u64,
    pub(super) ram_mib: u64,
    cpu: u32,
    serial: Uuid,
    lease: Uuid,
    holder: Option<Uuid>,
    initialized: bool,
    point: Option<Uuid>,
    saving: Option<Uuid>,
    #[serde(default)]
    previous: Option<Uuid>,
    web: bool,
}
#[derive(Clone, Copy)]
pub struct Reservation {
    pub project: Uuid,
    pub actor: Uuid,
    pub lease: Uuid,
    pub mode: Retain,
    pub size_mib: Option<u32>,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Claim {
    pub(super) project: Uuid,
    pub(super) lease: Uuid,
}
pub(super) fn claim(r: &CreateSandbox) -> Result<Option<Claim>> {
    let Some(v) = r.metadata.get(WINDOWS_LAYER) else {
        return Ok(None);
    };
    let fail = || invalid("Invalid Windows volume lease");
    let (a, b) = v.split_once('/').ok_or_else(fail)?;
    let project = Uuid::parse_str(a).map_err(|_| fail())?;
    let lease = Uuid::parse_str(b).map_err(|_| fail())?;
    if project.is_nil()
        || lease.is_nil()
        || *v != format!("{project}/{lease}")
        || r.metadata.contains_key(DISK)
        || [ADMIN_TRIAL, WEB_WORKSPACE]
            .iter()
            .any(|&k| r.metadata.get(k).is_some_and(|s| s != a))
    {
        return Err(fail());
    }
    Ok(Some(Claim { project, lease }))
}
pub(super) fn layer_changed() -> ApiError {
    conflict("The Windows volume or its owner changed")
}
impl Layer {
    pub(super) fn charge(&self) -> u64 {
        self.bytes.div_ceil(MIB).saturating_add(self.ram_mib)
    }
    pub(super) fn unallocated(&self, registry: &Registry) -> Result<u64> {
        let used = match registry.file_path(self.serial).metadata() {
            Ok(m) if m.is_file() => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    m.blocks().saturating_mul(512)
                }
                #[cfg(not(unix))]
                {
                    m.len()
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
            _ => return Err(layer_changed()),
        };
        Ok(self.charge().saturating_mul(MIB).saturating_sub(used))
    }
}
impl Registry {
    fn layer_path(&self, project: Uuid) -> PathBuf {
        self.root().join(format!("volume-{project}.json"))
    }
    pub(super) fn file_path(&self, serial: Uuid) -> PathBuf {
        self.root().join(format!("private-{serial}.qcow2"))
    }
    fn layer(&self, id: Uuid) -> Result<Layer> {
        let v: Layer = read(&self.layer_path(id))?;
        if v.project != id
            || v.serial.is_nil()
            || v.actor.is_nil()
            || v.bytes == 0
            || v.mode == Retain::Project && v.ram_mib != 0
        {
            return Err(layer_changed());
        }
        Ok(v)
    }
    pub(super) fn retained_layers(&self) -> Result<Vec<Layer>> {
        let mut all = Vec::new();
        for entry in fs::read_dir(self.root()).map_err(io)? {
            let path = entry.map_err(io)?.file_name();
            if let Some(id) = path
                .to_str()
                .and_then(|s| s.strip_prefix("volume-"))
                .and_then(|s| s.strip_suffix(".json"))
            {
                all.push(self.layer(id.parse().map_err(|_| layer_changed())?)?);
            }
        }
        Ok(all)
    }
    pub(super) fn private_growth(&self) -> Result<u64> {
        self.retained_layers()?
            .iter()
            .try_fold(0u64, |a, v| Ok(a.saturating_add(v.unallocated(self)?)))
    }
    /// Check disk and snapshot quota before requesting compute. Existing
    /// volumes must match the owner, exact image digest and retention mode.
    pub fn reserve_windows(
        &self,
        req: Reservation,
        image: &Image,
        spec: &mut CreateSandbox,
    ) -> Result<()> {
        if !self.windows_layers()
            || image.spec.os != Guest::Windows
            || image.spec.managed
            || [req.actor, req.project, req.lease].iter().any(Uuid::is_nil)
            || spec.image != image.reference()?
            || spec.profile != CONSOLE
            || spec.metadata.contains_key(DISK)
        {
            return Err(invalid("Windows storage is not enabled for this template"));
        }
        let ram = spec.resources.memory_bytes.div_ceil(MIB);
        let bytes = match req.mode {
            Retain::Project => {
                let size = req.size_mib.unwrap_or(16384);
                if !(256..2 * 1024 * 1024).contains(&size) {
                    return Err(invalid("Select a project volume between 256 MiB and 2 TiB"));
                }
                u64::from(size) * MIB
            }
            Retain::Memory => image.virtual_bytes.ok_or_else(missing)?,
        };
        let web = spec.metadata.contains_key(WEB_WORKSPACE);
        let _guard = lock(&self.root().join("registry.lock"))?;
        let path = self.layer_path(req.project);
        let layer = if path.try_exists().map_err(io)? {
            let mut d = self.layer(req.project)?;
            if d.actor != req.actor
                || d.image != image.id
                || d.reference != spec.image
                || d.bytes != bytes
                || d.mode != req.mode
                || d.holder.is_some() && d.lease != req.lease
                || d.saving.is_some()
                || d.mode == Retain::Memory
                    && (d.cpu != spec.resources.cpu_millis
                        || d.ram_mib != ram
                        || d.web != web
                        || d.lease != req.lease && d.point.is_none())
            {
                return Err(layer_changed());
            }
            d.lease = req.lease;
            d
        } else {
            let v = Layer {
                project: req.project,
                actor: req.actor,
                image: image.id,
                reference: spec.image.clone(),
                mode: req.mode,
                bytes,
                ram_mib: if req.mode == Retain::Memory { ram } else { 0 },
                cpu: spec.resources.cpu_millis,
                serial: Uuid::new_v4(),
                lease: req.lease,
                holder: None,
                initialized: false,
                point: None,
                saving: None,
                previous: None,
                web,
            };
            self.admit_layer(&v)?;
            v
        };
        atomic(&path, &layer)?;
        spec.metadata.insert(
            WINDOWS_LAYER.into(),
            format!("{}/{}", req.project, req.lease),
        );
        Ok(())
    }
    pub(super) fn bind_lease(
        &self,
        c: Claim,
        id: Uuid,
        image: &Image,
        r: &CreateSandbox,
    ) -> Result<Layer> {
        let _guard = lock(&self.root().join("registry.lock"))?;
        let mut d = self.layer(c.project)?;
        if d.lease != c.lease
            || d.reference != r.image
            || d.image != image.id
            || d.holder.is_some_and(|sid| sid != id)
            || d.mode == Retain::Memory
                && (d.ram_mib != r.resources.memory_bytes.div_ceil(MIB)
                    || d.cpu != r.resources.cpu_millis
                    || d.web != r.metadata.contains_key(WEB_WORKSPACE))
        {
            return Err(layer_changed());
        }
        d.holder = Some(id);
        atomic(&self.layer_path(c.project), &d)?;
        Ok(d)
    }
    fn owned_layer(&self, c: Claim, sid: Uuid) -> Result<Layer> {
        let d = self.layer(c.project)?;
        if d.lease != c.lease || d.holder != Some(sid) {
            return Err(layer_changed());
        }
        Ok(d)
    }
    /// Match a running workspace, account, image, and lease before asking
    /// the node to inspect the volume. Never accept a disk ID from the UI.
    pub fn drive_serial(
        &self,
        project: Uuid,
        actor: Uuid,
        sid: Uuid,
        request: &CreateSandbox,
    ) -> Result<Uuid> {
        let c = claim(request)?
            .filter(|c| c.project == project)
            .ok_or_else(layer_changed)?;
        let _guard = lock(&self.root().join("registry.lock"))?;
        let d = self.owned_layer(c, sid)?;
        if !d.initialized
            || d.mode != Retain::Project
            || d.actor != actor
            || d.reference != request.image
            || d.saving.is_some()
            || d.point.is_some()
        {
            return Err(layer_changed());
        }
        Ok(d.serial)
    }
    pub(super) fn retire_layer(&self, c: Claim, sid: Uuid) -> Result<()> {
        let _guard = lock(&self.root().join("registry.lock"))?;
        let path = self.layer_path(c.project);
        if !path.try_exists().map_err(io)? {
            return Ok(());
        }
        let mut layer = self.layer(c.project)?;
        if layer.lease != c.lease || layer.holder.is_none() {
            return Ok(());
        }
        if layer.holder != Some(sid) {
            return Err(layer_changed());
        }
        layer.holder = None;
        layer.saving = None;
        if layer.mode == Retain::Memory && layer.point.is_none() {
            return self.remove_retained(&layer);
        }
        atomic(&path, &layer)
    }
    fn remove_retained(&self, layer: &Layer) -> Result<()> {
        self.drop_file(layer.serial)?;
        fs::remove_file(self.layer_path(layer.project)).map_err(io)?;
        self.sync_layer_root()
    }
    fn sync_layer_root(&self) -> Result<()> {
        #[cfg(unix)]
        File::open(self.root())
            .and_then(|f| f.sync_all())
            .map_err(io)?;
        Ok(())
    }
    /// Only delete the originally enrolled user's detached private layer.
    pub fn delete_windows(&self, project: Uuid, actor: Uuid) -> Result<()> {
        let _guard = lock(&self.root().join("registry.lock"))?;
        if !self.layer_path(project).try_exists().map_err(io)? {
            return Ok(());
        }
        let d = self.layer(project)?;
        if d.actor != actor || d.holder.is_some() {
            return Err(layer_changed());
        }
        self.remove_retained(&d)
    }
    pub fn suspended(&self, project: Uuid, actor: Uuid) -> Result<bool> {
        if !self.layer_path(project).try_exists().map_err(io)? {
            return Ok(false);
        }
        let d = self.layer(project)?;
        if d.actor != actor {
            return Err(layer_changed());
        }
        Ok(d.point.is_some() && d.mode == Retain::Memory)
    }
    pub(super) fn drop_file(&self, id: Uuid) -> Result<()> {
        let path = self.file_path(id);
        match path.symlink_metadata() {
            Ok(m) if m.is_file() => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    if m.nlink() != 1 || m.uid() != self.root().metadata().map_err(io)?.uid() {
                        return Err(layer_changed());
                    }
                }
                fs::remove_file(path).map_err(io)?;
                self.sync_layer_root()
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            _ => Err(layer_changed()),
        }
    }
}
