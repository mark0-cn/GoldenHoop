//! A single Kubernetes worker can serve managed and display-only QEMU
//! profiles. VMIs are owned by a durable, per-submission random intent.
use super::*;
mod peer;
mod readiness;
use super::{
    cluster::{PVC, VMI, uid},
    registry::{atomic, lock, read},
};
use async_trait::async_trait;
use chrono::Utc;
use goldenhoop_protocol::*;
use goldenhoop_runtime::*;
use readiness::Probe;
use std::collections::{BTreeSet, HashMap};
use tokio::sync::Mutex;

type Channel = Arc<Mutex<Option<(Uuid, Uuid, super::wire::Socket)>>>;
type LeaseLocks = Arc<Mutex<HashMap<Uuid, Channel>>>;
pub struct Driver {
    registry: Registry,
    managed: bool,
    locks: LeaseLocks,
}
#[derive(Clone, Serialize, Deserialize)]
struct Binding {
    id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    web_workspace: Option<Uuid>,
    intent: Uuid,
    image: String,
    profile: String,
    vmi: Option<Uuid>,
    disk: Option<(Uuid, Uuid)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    windows: Option<layers::Boot>,
    #[serde(default)]
    provisioned: bool,
    #[serde(default)]
    released: bool,
    #[serde(default)]
    boot: Uuid,
    #[serde(default)]
    probe: Option<Probe>,
    #[serde(default)]
    display_verified: bool,
}
#[derive(Serialize, Deserialize)]
pub(super) struct PrivateDisk {
    pub(super) project: Uuid,
    pub(super) image: Uuid,
    pub(super) intent: Uuid,
    pub(super) pvc: Option<Uuid>,
    pub(super) holder: Option<Uuid>,
    pub(super) lease: Uuid,
    #[serde(default)]
    pub(super) copied: bool,
    #[serde(default)]
    pub(super) bytes: Option<u64>,
}

pub(super) struct Hardware<'a> {
    pub(super) image: &'a Image,
    pub(super) source: &'a str,
    pub(super) writable: bool,
    pub(super) cpu: u32,
    pub(super) mib: u64,
}
impl Cluster {
    pub(super) fn plan(&self, name: &str, owner: Uuid, intent: Uuid, hw: Hardware<'_>) -> Value {
        let spec = &hw.image.spec;
        let volume = if hw.writable {
            json!({"name":"system","persistentVolumeClaim":{"claimName":hw.source}})
        } else {
            json!({"name":"system","ephemeral":{"persistentVolumeClaim":{"claimName":hw.source,"readOnly":true}}})
        };
        let mut v = json!({
            "apiVersion":"kubevirt.io/v1","kind":"VirtualMachineInstance",
            "metadata":self.meta(name,owner,intent),
            "spec":{
                "terminationGracePeriodSeconds":cluster::GUEST_SHUTDOWN.as_secs(),
                "nodeSelector":{"kubernetes.io/arch":"amd64","kubevirt.io/schedulable":"true"},
                "domain":{"cpu":{"cores":hw.cpu},
                    "resources":{"requests":{"cpu":hw.cpu.to_string(),"memory":format!("{}Mi",hw.mib)},
                                 "limits":{"cpu":hw.cpu.to_string(),"memory":format!("{}Mi",hw.mib)}},
                    "features":{"acpi":{}},
                    "devices":{"autoattachPodInterface":false,"autoattachGraphicsDevice":true,
                               "autoattachSerialConsole":spec.managed,
                               "disks":[{"name":"system","disk":{"bus":spec.bus}}]}},
                "volumes":[volume]
            }
        });
        if spec.firmware == Firmware::Uefi {
            v["spec"]["domain"]["firmware"] = json!({"bootloader":{"efi":{"secureBoot":false}}})
        }
        if spec.os == Guest::Windows {
            v["metadata"]["labels"]["kubevirt.io/os"] = json!("windows");
            // VNC supplies absolute framebuffer coordinates. A relative PS/2
            // mouse alone drifts with guest acceleration, scale and clipping.
            v["spec"]["domain"]["devices"]["inputs"] =
                json!([{"type":"tablet","bus":"usb","name":"pointer"}]);
        }
        v
    }
    pub(super) async fn provision(&self, plan: &Value, owner: Uuid, intent: Uuid) -> Result<Uuid> {
        self.namespace().await?;
        let mut selected;
        let plan = if plan["metadata"]["labels"]["kubevirt.io/os"] == "windows"
            && self.config.windows_optimizations != windows::Policy::Off
        {
            selected = plan.clone();
            self.config
                .windows_optimizations
                .apply(&mut selected, &self.ready_nodes().await?)?;
            &selected
        } else {
            plan
        };
        let name = plan["metadata"]["name"].as_str().ok_or_else(missing)?;
        let preview = self
            .send(
                reqwest::Method::POST,
                &format!("{}?dryRun=All", self.path(VMI)),
                Some(plan),
            )
            .await;
        match preview {
            Ok(Some(test)) => validate_plan(plan, &test)?,
            Err(e) if e.code == ErrorCode::Conflict => (),
            _ => return Err(unavailable("KubeVirt dry run failed")),
        }
        let actual = self.ensure(VMI, plan, owner, intent).await?;
        self.verify(&actual, name, owner, intent)?;
        validate_plan(plan, &actual)?;
        uid(&actual)
    }
}
pub(super) fn validate_plan(plan: &Value, actual: &Value) -> Result<()> {
    let expected = &plan["spec"];
    let s = &actual["spec"];
    let volumes = &s["volumes"];
    let devices = &s["domain"]["devices"];
    let before = &expected["volumes"][0];
    let count = expected["volumes"].as_array().map_or(0, Vec::len);
    if s["startStrategy"] != expected["startStrategy"]
        || s["terminationGracePeriodSeconds"] != expected["terminationGracePeriodSeconds"]
        || !(1..=2).contains(&count)
        || (expected["startStrategy"] == "Paused"
            && s["nodeSelector"]["kubernetes.io/hostname"]
                != expected["nodeSelector"]["kubernetes.io/hostname"])
        || (expected["domain"]["firmware"]["uuid"].is_string()
            && s["domain"]["firmware"]["uuid"] != expected["domain"]["firmware"]["uuid"])
        || count == 2
            && (volumes[1]["name"] != "project"
                || !volumes[1]["emptyDisk"].is_object()
                || devices["disks"][1]["name"] != "project"
                || devices["disks"][1]["disk"]["bus"] != "sata"
                || devices["disks"][1]["serial"]
                    != expected["domain"]["devices"]["disks"][1]["serial"]
                || !volumes[1]["persistentVolumeClaim"].is_null()
                || !project_bytes(&volumes[1])
                    .is_some_and(|n| Some(n) == project_bytes(&expected["volumes"][1])))
    {
        return Err(conflict("Admission changed the Windows boot configuration"));
    }
    let disk = &volumes[0];
    let key = if before["ephemeral"].is_null() {
        "persistentVolumeClaim"
    } else {
        "ephemeral"
    };
    if !windows::admitted(plan, actual)
        || (expected["domain"]["devices"]["inputs"].is_array()
            && devices["inputs"] != expected["domain"]["devices"]["inputs"])
        || !web::admitted(plan, actual)
        || volumes.as_array().is_none_or(|a| a.len() != count)
        || disk["name"] != "system"
        || (key == "ephemeral"
            && (!disk["persistentVolumeClaim"].is_null()
                || disk["ephemeral"]["persistentVolumeClaim"]["readOnly"] == false))
        || (key == "persistentVolumeClaim" && !disk["ephemeral"].is_null())
        || devices["disks"].as_array().is_none_or(|a| a.len() != count)
        || devices["disks"][0]["name"] != "system"
        || devices["disks"][0]["disk"]["bus"]
            != expected["domain"]["devices"]["disks"][0]["disk"]["bus"]
        || s["domain"]["cpu"]["cores"] != expected["domain"]["cpu"]["cores"]
        || (key == "ephemeral"
            && disk["ephemeral"]["persistentVolumeClaim"]["claimName"]
                != before["ephemeral"]["persistentVolumeClaim"]["claimName"])
        || (key == "persistentVolumeClaim"
            && disk["persistentVolumeClaim"]["claimName"]
                != before["persistentVolumeClaim"]["claimName"])
    {
        return Err(conflict("Admission changed QEMU disk, CPU or isolation"));
    }
    Ok(())
}

fn project_bytes(v: &Value) -> Option<u64> {
    let q = v["emptyDisk"]["capacity"].as_str()?;
    for (suffix, factor) in [("Gi", GIB), ("Mi", 1 << 20), ("Ki", 1024), ("", 1)] {
        if let Some(n) = q.strip_suffix(suffix) {
            return n.parse::<u64>().ok()?.checked_mul(factor);
        }
    }
    None
}
impl Registry {
    /// Count per-image private overlays from the same durable receipts that
    /// drive recovery. This includes in-progress launches, not allocated bytes.
    /// Unknown ownership fails closed. No second counter survives collection.
    pub fn layer_counts(&self, images: &[Image]) -> Result<HashMap<Uuid, u64>> {
        self.active_layers(images, false)
    }
    pub(super) fn active_layers(
        &self,
        images: &[Image],
        exclude_charged: bool,
    ) -> Result<HashMap<Uuid, u64>> {
        let mut counts = HashMap::new();
        let sources: HashMap<String, Uuid> = images
            .iter()
            .filter(|im| im.selectable(true) || im.phase == Phase::Retired)
            .map(|im| Ok((im.reference()?, im.id)))
            .collect::<Result<_>>()?;
        for entry in std::fs::read_dir(self.root()).map_err(io)? {
            let entry = entry.map_err(io)?;
            let Some(id) = entry
                .file_name()
                .to_str()
                .and_then(|s| s.strip_prefix("run-"))
                .and_then(|s| s.strip_suffix(".json"))
                .and_then(|s| s.parse::<Uuid>().ok())
            else {
                continue;
            };
            let binding: Binding = read(&self.binding_path(id))?;
            if binding.id != id {
                return Err(conflict("Unexpected QEMU binding owner"));
            }
            // The release bit is set only after KubeVirt confirms collection.
            // Retained disks have their own PVC and do not use an overlay.
            if !binding.released
                && binding.disk.is_none()
                && !(exclude_charged
                    && binding
                        .windows
                        .as_ref()
                        .is_some_and(layers::Boot::retained_system))
            {
                let image = *sources.get(&binding.image).ok_or_else(missing)?;
                *counts.entry(image).or_default() += 1;
            }
        }
        Ok(counts)
    }

    fn check_layer(&self, image: &Image) -> Result<()> {
        if self.cluster.config.local_free_reserve_gib.is_none() {
            return Ok(());
        }
        let images = self.list()?;
        if let Some(free) = self.local_budget(&images)?
            && free < self.layer_limit(image)
        {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "Insufficient disk headroom for another private VM overlay",
            ));
        }
        Ok(())
    }

    pub(super) fn disk_path(&self, id: Uuid) -> PathBuf {
        self.root().join(format!("disk-{id}.json"))
    }
    fn binding_path(&self, id: Uuid) -> PathBuf {
        self.root().join(format!("run-{id}.json"))
    }
    /// Issue a private disk attachment for one workspace incarnation. The
    /// request is durably tied to the workspace before sandbox admission.
    pub fn reserve_system(
        &self,
        project: Uuid,
        lease: Uuid,
        image: Uuid,
        request: &mut CreateSandbox,
    ) -> Result<()> {
        let path = self.disk_path(project);
        let _lock = lock(&path.with_extension("lock"))?;
        self.check_disk_idle(project)?;
        let disk = if path.try_exists().map_err(io)? {
            let mut d: PrivateDisk = read(&path)?;
            if d.project != project || d.image != image || (d.holder.is_some() && d.lease != lease)
            {
                return Err(conflict("System disk is still attached"));
            }
            if request.metadata.contains_key(ADMIN_TRIAL) && (!d.copied || d.pvc.is_none()) {
                return Err(conflict("Prepare the workspace disk first"));
            }
            d.lease = lease;
            d
        } else {
            if !self.clones_enabled() || request.metadata.contains_key(ADMIN_TRIAL) {
                return Err(conflict("No approved retained system disk"));
            }
            PrivateDisk {
                copied: false,
                bytes: None,
                project,
                lease,
                image,
                intent: Uuid::new_v4(),
                pvc: None,
                holder: None,
            }
        };
        atomic(&path, &disk)?;
        request
            .metadata
            .insert(DISK.into(), format!("{project}/{lease}"));
        Ok(())
    }
    pub async fn delete_system(&self, project: Uuid) -> Result<()> {
        let path = self.disk_path(project);
        let _lock = lock(&path.with_extension("lock"))?;
        self.check_disk_idle(project)?;
        if !path.try_exists().map_err(io)? {
            return Ok(());
        }
        let disk: PrivateDisk = read(&path)?;
        if disk.project != project || disk.holder.is_some() {
            return Err(conflict("System disk is still attached"));
        }
        self.cluster
            .remove(
                PVC,
                &format!("gh-system-{project}"),
                project,
                disk.intent,
                disk.pvc,
            )
            .await?;
        std::fs::remove_file(&path).map_err(io)
    }
    async fn clone_disk(
        &self,
        b: &Binding,
        project: Uuid,
        lease: Uuid,
        image: &Image,
        source: &str,
    ) -> Result<String> {
        let path = self.disk_path(project);
        let _lock = lock(&path.with_extension("lock"))?;
        let mut d: PrivateDisk = read(&path)?;
        self.check_disk_idle(project)?;
        if lease.is_nil()
            || (d.copied && d.pvc.is_none())
            || d.project != project
            || d.image != image.id
            || d.lease != lease
            || d.holder.is_some_and(|id| id != b.id)
        {
            return Err(conflict("Mismatched or busy private disk"));
        }
        d.holder = Some(b.id);
        atomic(&path, &d)?;
        let name = format!("gh-system-{project}");
        let c = &self.cluster;
        let v = if d.pvc.is_some() {
            c.get(PVC, &name)
                .await?
                .ok_or_else(|| conflict("Retained system disk is missing"))?
        } else {
            let source_claim = c.get(PVC, source).await?.ok_or_else(missing)?;
            let capacity = source_claim["spec"]["resources"]["requests"]["storage"]
                .as_str()
                .ok_or_else(missing)?;
            let plan = json!({"apiVersion":"v1","kind":"PersistentVolumeClaim","metadata":c.meta(&name,project,d.intent),
                "spec":{"accessModes":["ReadWriteOnce"],"storageClassName":c.config.storage_class,"volumeMode":"Filesystem",
                    "dataSource":{"kind":"PersistentVolumeClaim","name":source},
                    "resources":{"requests":{"storage":capacity}}}});
            c.ensure(PVC, &plan, project, d.intent).await?
        };
        let seen = c.verify(&v, &name, project, d.intent)?;
        if d.pvc.is_some_and(|id| id != seen)
            || if d.copied {
                !v["spec"]["dataSource"].is_null()
                    || !v["spec"]["dataSourceRef"].is_null()
                    || v["spec"]["volumeMode"] != "Filesystem"
                    || v["spec"]["storageClassName"] != c.config.storage_class
                    || v["status"]["phase"] != "Bound"
            } else {
                v["spec"]["dataSource"]["name"] != source
            }
            || !v["metadata"]["deletionTimestamp"].is_null()
        {
            return Err(conflict("Retained system disk changed"));
        }
        d.pvc = Some(seen);
        atomic(&path, &d)?;
        Ok(name)
    }
}
fn name(id: Uuid) -> String {
    format!("gh-run-{id}")
}
impl Driver {
    async fn boot_windows(&self, h: &RuntimeHandle) -> Result<()> {
        let r = &self.registry;
        let path = r.binding_path(h.sandbox_id);
        let _lock = lock(&path.with_extension("lock"))?;
        let mut b = self.binding(h)?;
        if b.released {
            return Err(missing());
        }
        let mut boot = b.windows.clone().ok_or_else(missing)?;
        if boot.ready {
            return Ok(());
        }
        let t = r.desktop_target(h).await?;
        boot.initialize(r, t).await?;
        b.windows = Some(boot.clone());
        atomic(&path, &b)?;
        boot.start(r, t).await?;
        b.windows = Some(boot);
        atomic(&path, &b)
    }
    pub(crate) fn copies(&self) -> Option<&Registry> {
        (!self.managed && self.registry.copies_enabled()).then_some(&self.registry)
    }
    pub fn new(registry: Registry, managed: bool) -> Self {
        Self {
            registry,
            managed,
            locks: Default::default(),
        }
    }
    pub fn profile(&self) -> &'static str {
        if self.managed { MANAGED } else { CONSOLE }
    }
    fn advertised(&self, error: Option<ApiError>) -> RuntimeProfile {
        let mut caps = BTreeSet::from([Capability::WarmPool, Capability::NetworkIsolation]);
        if self.managed {
            caps.extend([
                Capability::Files,
                Capability::Commands,
                Capability::ShellSessions,
                Capability::Pty,
            ])
        }
        RuntimeProfile {
            id: self.profile().into(),
            placement: Placement::Kubernetes,
            isolation: Isolation::Qemu,
            availability: if error.is_some() {
                Availability::Unavailable
            } else {
                Availability::Available
            },
            capabilities: caps,
            code_languages: Default::default(),
            max_resources: ResourceLimits {
                cpu_millis: 8000,
                memory_bytes: 16 * GIB,
                pids: 256,
            },
            max_ttl_seconds: 86400,
            reason: error.map(|e| e.message),
        }
    }
    pub fn validate(&self, r: &CreateSandbox) -> Result<Image> {
        let (env, _) = r.image.split_once('@').ok_or_else(missing)?;
        let review = r.metadata.contains_key(ADMIN_TRIAL);
        let online = r.metadata.get(WEB_WORKSPACE);
        let image = self.registry.selected(env, review)?;
        let volume = layers::claim(r)?;
        if volume.is_some()
            && (!self.registry.windows_layers() || self.managed || image.spec.os != Guest::Windows)
        {
            return Err(invalid("Windows private disks unavailable"));
        }
        if let Some(owner) = online {
            let workspace = owner
                .parse::<Uuid>()
                .map_err(|_| invalid("Invalid VM web workspace"))?;
            if self.managed
                || !self.registry.web_configured()
                || workspace.is_nil()
                || workspace.to_string() != *owner
                || (review && owner != &r.metadata[ADMIN_TRIAL])
                || r.metadata
                    .get(DISK)
                    .is_some_and(|s| s.split_once('/').is_none_or(|(p, _)| p != owner))
            {
                return Err(invalid("Invalid desktop network binding"));
            }
        }
        if image.admin_only != review
            || (review
                && (r.metadata.len()
                    != 1 + usize::from(r.metadata.contains_key(DISK))
                        + usize::from(online.is_some())
                        + usize::from(volume.is_some())
                    || r.metadata[ADMIN_TRIAL].parse::<Uuid>().is_err()
                    || r.metadata.get(DISK).is_some_and(|token| {
                        token
                            .split_once('/')
                            .is_none_or(|(id, _)| id != r.metadata[ADMIN_TRIAL])
                    })))
        {
            return Err(invalid("Invalid private review binding"));
        }
        if r.profile != self.profile()
            || image.profile() != self.profile()
            || image.reference()? != r.image
            || r.network != NetworkPolicy::default()
            || r.child_budget.is_some()
            || r.gpu_count.is_some()
            || r.feature_limit.is_some()
            || !r.volumes.is_empty()
            || !r.resources.cpu_millis.is_multiple_of(1000)
            || !r.resources.memory_bytes.is_multiple_of(1 << 20)
            || r.resources.memory_bytes < 256 << 20
            || r.resources.pids != 256
            || r.metadata.keys().any(|k| {
                k.starts_with("goldenhoop.qemu.")
                    && k != DISK
                    && k != ADMIN_TRIAL
                    && k != WEB_WORKSPACE
                    && k != WINDOWS_LAYER
            })
        {
            return Err(invalid(
                "Use a published QEMU version, whole CPU cores and an isolated disk",
            ));
        }
        Ok(image)
    }
    pub fn warm(&self, r: &CreateSandbox) -> Result<()> {
        self.validate(r)?;
        if r.metadata.contains_key(DISK)
            || r.metadata.contains_key(WINDOWS_LAYER)
            || r.metadata.contains_key(ADMIN_TRIAL)
            || r.metadata.contains_key(WEB_WORKSPACE)
        {
            return Err(invalid("Retained or review disks cannot join a warm pool"));
        }
        Ok(())
    }
    /// Recheck an exited VM against the original VMI UID. KubeVirt reports
    /// a normal guest power-off as Succeeded. Absence, a deletion request,
    /// or a Failed VMI cannot serve as that confirmation.
    pub(crate) async fn confirmed_shutdown(&self, h: &RuntimeHandle) -> Result<bool> {
        let b = self.binding(h)?;
        if b.released || !b.provisioned {
            return Ok(false);
        }
        let c = &self.registry.cluster;
        let Some(vm) = c.get(VMI, &name(b.id)).await? else {
            return Ok(false);
        };
        let found = c.verify(&vm, &name(b.id), b.id, b.intent)?;
        if b.vmi != Some(found) {
            return Err(conflict("QEMU instance changed before shutdown"));
        }
        Ok(vm["status"]["phase"] == "Succeeded" && vm["metadata"]["deletionTimestamp"].is_null())
    }
    fn binding(&self, h: &RuntimeHandle) -> Result<Binding> {
        let b: Binding = read(&self.registry.binding_path(h.sandbox_id))?;
        if b.id != h.sandbox_id
            || b.profile != h.profile
            || h.profile != self.profile()
            || b.intent.to_string() != h.backend_ref
        {
            return Err(conflict("QEMU runtime receipt mismatch"));
        }
        Ok(b)
    }
    pub fn recover(&self, id: Uuid) -> Result<Option<RuntimeHandle>> {
        let p = self.registry.binding_path(id);
        if !p.try_exists().map_err(io)? {
            return Ok(None);
        }
        let b: Binding = read(&p)?;
        if b.id != id || b.profile != self.profile() {
            return Err(conflict("Unexpected QEMU owner"));
        }
        if b.released {
            return Ok(None);
        }
        Ok(Some(RuntimeHandle {
            sandbox_id: id,
            profile: b.profile,
            backend_ref: b.intent.to_string(),
        }))
    }
    pub async fn vnc(&self, handle: &RuntimeHandle) -> Result<tokio::io::DuplexStream> {
        let b = self.binding(handle)?;
        if b.released {
            return Err(missing());
        }
        let stream = self
            .registry
            .cluster
            .display(&name(b.id), b.vmi.ok_or_else(missing)?)
            .await?;
        self.registry.mark_display(&b)?;
        Ok(stream)
    }
}

#[async_trait]
impl RuntimeDriver for Driver {
    async fn probe(&self) -> RuntimeProfile {
        self.advertised(self.registry.cluster.ready().await.err())
    }
    async fn create(&self, s: &Sandbox, r: &CreateSandbox) -> Result<RuntimeHandle> {
        let image = self.validate(r)?;
        if s.id.is_nil()
            || s.image != r.image
            || s.profile != r.profile
            || s.resources != r.resources
        {
            return Err(conflict("Unexpected QEMU admission"));
        }
        let id = s.id;
        let store = &self.registry;
        let web_workspace = r
            .metadata
            .get(WEB_WORKSPACE)
            .map(|v| v.parse::<Uuid>().map_err(|_| missing()))
            .transpose()?;
        if s.metadata.get(WEB_WORKSPACE) != r.metadata.get(WEB_WORKSPACE) {
            return Err(conflict("Desktop network intent changed"));
        }
        let path = store.binding_path(id);
        let _l = lock(&path.with_extension("lock"))?;
        let disk = if let Some(ticket) = r.metadata.get(DISK) {
            let (p, k) = ticket.split_once('/').ok_or_else(missing)?;
            Some((
                p.parse().map_err(|_| missing())?,
                k.parse().map_err(|_| missing())?,
            ))
        } else {
            None
        };
        let mut b: Binding = if path.try_exists().map_err(io)? {
            read(&path)?
        } else {
            let b = Binding {
                id,
                windows: layers::Boot::plan(store, &image, r)?,
                web_workspace,
                intent: Uuid::new_v4(),
                image: r.image.clone(),
                profile: r.profile.clone(),
                vmi: None,
                disk,
                provisioned: false,
                released: false,
                boot: Uuid::nil(),
                probe: None,
                display_verified: false,
            };
            if disk.is_none() && store.cluster.config.local_free_reserve_gib.is_some() {
                // Serialize only the capacity check and receipt commit. A second
                // launch waits off the executor, never for the other VM's boot.
                let registry = store.clone();
                let reserved = b.clone();
                let destination = path.clone();
                let template = image.clone();
                tokio::task::spawn_blocking(move || {
                    let _budget = super::registry::try_lock(
                        &registry.root().join("registry.lock"),
                        Duration::from_secs(5),
                    )?;
                    if !reserved
                        .windows
                        .as_ref()
                        .is_some_and(layers::Boot::retained_system)
                    {
                        registry.check_layer(&template)?;
                    }
                    atomic(&destination, &reserved)
                })
                .await
                .map_err(|_| unavailable("VM allocation interrupted"))??;
            } else {
                atomic(&path, &b)?;
            }
            b
        };
        if b.id != id
            || b.windows.as_ref().and_then(|v| v.claim) != layers::claim(r)?
            || s.metadata.get(WINDOWS_LAYER) != r.metadata.get(WINDOWS_LAYER)
            || b.image != s.image
            || b.profile != s.profile
            || b.released
            || b.disk != disk
            || b.web_workspace != web_workspace
        {
            return Err(conflict("QEMU dispatch changed after reservation"));
        }
        let c = &store.cluster;
        let source = store.verified_source(&store.record(image.id)?).await?;
        let source = if let Some((p, l)) = disk {
            store.clone_disk(&b, p, l, &image, &source).await?
        } else {
            source
        };
        let mut plan = c.plan(
            &name(id),
            id,
            b.intent,
            Hardware {
                image: &image,
                source: &source,
                writable: disk.is_some(),
                cpu: s.resources.cpu_millis / 1000,
                mib: s.resources.memory_bytes >> 20,
            },
        );
        if web_workspace.is_some() {
            let address = store
                .web_gateway()
                .await?
                .ok_or_else(|| unavailable("Missing desktop web gateway"))?;
            web::attach(
                &mut plan,
                c.config.web.as_ref().ok_or_else(missing)?,
                address,
            );
        }
        if let Some(boot) = &b.windows {
            let volume = boot
                .claim
                .map(|c| store.bind_lease(c, id, &image, r))
                .transpose()?;
            boot.configure(store, volume.as_ref(), &mut plan)?;
        }
        if b.provisioned {
            let v = c
                .get(VMI, &name(id))
                .await?
                .ok_or_else(|| conflict("Original VM was removed"))?;
            if b.vmi != Some(c.verify(&v, &name(id), id, b.intent)?) {
                return Err(conflict("QEMU VM identity changed"));
            }
            validate_plan(&plan, &v)?;
        } else {
            b.vmi = Some(c.provision(&plan, id, b.intent).await?);
            b.provisioned = true;
            atomic(&path, &b)?;
        }
        Ok(RuntimeHandle {
            sandbox_id: id,
            profile: s.profile.clone(),
            backend_ref: b.intent.to_string(),
        })
    }
    async fn inspect(&self, h: &RuntimeHandle) -> Result<RuntimeObservation> {
        let b = self.binding(h)?;
        let state = if b.released {
            ObservedState::Missing
        } else if let Some(vm) = self.registry.cluster.get(VMI, &name(b.id)).await? {
            let found = self
                .registry
                .cluster
                .verify(&vm, &name(b.id), b.id, b.intent)?;
            if b.vmi != Some(found) {
                return Err(conflict("QEMU instance changed"));
            }
            match vm["status"]["phase"].as_str() {
                Some("Running") if vm["metadata"]["deletionTimestamp"].is_null() => {
                    if !self.registry.cluster.accelerated(&vm).await? {
                        self.registry.observe(
                            &b,
                            MachineStatus::Starting,
                            GuestStatus::Unverified,
                        )?;
                        ObservedState::Starting
                    } else if b.windows.as_ref().is_some_and(|w| !w.ready) {
                        self.boot_windows(h).await?;
                        ObservedState::Starting
                    } else {
                        let acknowledged = self.managed
                            && matches!(tokio::time::timeout(Duration::from_secs(7),self.rpc(h,&AgentRequest::Ping)).await,
                            Ok(Ok(AgentResponse::Pong{version})) if version==AGENT_WIRE_ID);
                        let guest = readiness::guest(&vm, self.managed, acknowledged);
                        self.registry.observe(&b, MachineStatus::Running, guest)?;
                        if !self.managed || acknowledged {
                            ObservedState::Running
                        } else {
                            ObservedState::Starting
                        }
                    }
                }
                Some("Failed" | "Succeeded") => ObservedState::Exited,
                _ => {
                    self.registry
                        .observe(&b, MachineStatus::Starting, GuestStatus::Unverified)?;
                    ObservedState::Starting
                }
            }
        } else {
            ObservedState::Missing
        };
        Ok(RuntimeObservation {
            state,
            exit_code: None,
            oom_killed: None,
            observed_at: Utc::now(),
        })
    }
    async fn remove(&self, h: &RuntimeHandle) -> Result<()> {
        let store = &self.registry;
        let path = store.binding_path(h.sandbox_id);
        let _l = lock(&path.with_extension("lock"))?;
        let mut b = self.binding(h)?;
        if b.released {
            return store.clear_native(b.id);
        }
        store
            .cluster
            .remove(VMI, &name(b.id), b.id, b.intent, b.vmi)
            .await?;
        if let Some(boot) = &b.windows {
            boot.retire(store, b.id)?
        }
        if let Some((project, lease)) = b.disk {
            let p = store.disk_path(project);
            let _l = lock(&p.with_extension("lock"))?;
            if p.try_exists().map_err(io)? {
                let mut d: PrivateDisk = read(&p)?;
                if d.project == project && d.lease == lease && d.holder == Some(b.id) {
                    d.holder = None;
                    d.lease = Uuid::nil();
                    atomic(&p, &d)?;
                }
            }
        }
        b.released = true;
        b.probe = None;
        b.display_verified = false;
        atomic(&path, &b)?;
        self.locks.lock().await.remove(&b.id);
        store.clear_native(b.id)
    }
    async fn discover(&self) -> Result<Vec<RuntimeHandle>> {
        let mut out = vec![];
        for file in std::fs::read_dir(self.registry.root()).map_err(io)? {
            let entry = file.map_err(io)?;
            let filename = entry.file_name();
            let Some(id) = filename
                .to_str()
                .and_then(|s| s.strip_prefix("run-"))
                .and_then(|s| s.strip_suffix(".json"))
                .and_then(|s| s.parse::<Uuid>().ok())
            else {
                continue;
            };
            let b: Binding = read(&self.registry.binding_path(id))?;
            if !b.released
                && b.profile == self.profile()
                && let Some(h) = self.recover(id)?
            {
                out.push(h)
            }
        }
        Ok(out)
    }
}
#[async_trait]
impl AgentTransport for Driver {
    async fn rpc(&self, h: &RuntimeHandle, request: &AgentRequest) -> Result<AgentResponse> {
        self.rpc_reply(h, request).await?.into_result()
    }
    async fn rpc_reply(&self, h: &RuntimeHandle, request: &AgentRequest) -> Result<AgentReply> {
        if !self.managed {
            return Err(ApiError::new(
                ErrorCode::UnsupportedCapability,
                "This is a display-only guest",
            ));
        }
        // Keep one serial connection per verified VMI. A timeout or dropped
        // call discards the stream. Only a complete nonce-bound response may
        // return the socket to the cache, never replay a submitted command.
        let lock = self
            .locks
            .lock()
            .await
            .entry(h.sandbox_id)
            .or_default()
            .clone();
        let mut cached = lock.lock().await;
        let b = self.binding(h)?;
        if b.released {
            return Err(missing());
        }
        let uid = b.vmi.ok_or_else(missing)?;
        tokio::time::timeout(Duration::from_secs(90), async {
            let mut socket = match cached.take() {
                Some((expected, boot, ws)) if expected == uid && boot == b.boot => ws,
                _ => {
                    self.registry
                        .cluster
                        .socket(&name(b.id), uid, "console")
                        .await?
                }
            };
            let result = Cluster::message(&mut socket, request).await?;
            *cached = Some((uid, b.boot, socket));
            Ok(result)
        })
        .await
        .map_err(|_| unavailable("Guest command reply timed out"))?
    }
}
impl Registry {
    /// Request a soft reboot after checking the exact live handle. Acknowledgment
    /// only means accepted. Callers must still observe guest readiness again.
    pub async fn reboot(&self, h: &RuntimeHandle) -> Result<()> {
        if !profile(&h.profile) {
            return Err(invalid("Not a QEMU guest"));
        }
        let _l = lock(&self.binding_path(h.sandbox_id).with_extension("lock"))?;
        let mut b = Driver::new(self.clone(), h.profile == MANAGED).binding(h)?;
        let c = &self.cluster;
        c.namespace().await?;
        let name = name(b.id);
        let current = c.get(VMI, &name).await?.ok_or_else(missing)?;
        if b.released
            || current["status"]["phase"] != "Running"
            || Some(c.verify(&current, &name, b.id, b.intent)?) != b.vmi
        {
            return Err(conflict("VM not running or already replaced"));
        }
        let url = format!(
            "/apis/subresources.kubevirt.io/v1/namespaces/{}/virtualmachineinstances/{name}/softreboot",
            c.config.namespace
        );
        // Soft reboot preserves the VMI UID. Fence cached pings and existing
        // serial sockets before the request, including a lost response.
        b.boot = Uuid::new_v4();
        b.probe = None;
        b.display_verified = false;
        atomic(&self.binding_path(h.sandbox_id), &b)?;
        let response = c
            .request(reqwest::Method::PUT, &url)?
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .map_err(|_| unavailable("Reboot reply lost. Check the guest before retrying"))?;
        if !response.status().is_success() {
            return Err(unavailable(
                "KubeVirt refused soft reboot. Verify guest reboot support",
            ));
        }
        Ok(())
    }
}
