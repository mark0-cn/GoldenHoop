//! A KubeVirt start-paused VMI is not ready until all selected devices are
//! installed. Replays recheck the same Pod and skip a completed disk attach.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(in crate::qemu) struct Boot {
    pub(in crate::qemu) claim: Option<Claim>,
    pub(in crate::qemu) ephemeral: Option<Uuid>,
    bytes: u64,
    linked: bool,
    pub(in crate::qemu) ready: bool,
}
impl Boot {
    // A hibernating guest runs directly on its charged private system layer.
    // A project disk still needs a separate transient operating-system layer.
    pub(in crate::qemu) fn retained_system(&self) -> bool {
        self.claim.is_some() && self.ephemeral.is_none()
    }
    pub(in crate::qemu) fn plan(
        registry: &Registry,
        image: &Image,
        request: &CreateSandbox,
    ) -> Result<Option<Self>> {
        let claim = claim(request)?;
        if image.spec.os != Guest::Windows
            || image.spec.managed
            || registry.windows_boot().is_none()
        {
            if claim.is_some() {
                return Err(layer_changed());
            }
            return Ok(None);
        }
        let retained = claim.map(|c| registry.layer(c.project)).transpose()?;
        let system = registry.windows_layers()
            && !request.metadata.contains_key(DISK)
            && !retained.as_ref().is_some_and(|d| d.mode == Retain::Memory);
        Ok(Some(Self {
            claim,
            ephemeral: system.then(Uuid::new_v4),
            bytes: image.virtual_bytes.ok_or_else(missing)?,
            linked: false,
            ready: false,
        }))
    }
    pub(in crate::qemu) fn configure(
        &self,
        registry: &Registry,
        guest: Option<&Layer>,
        plan: &mut Value,
    ) -> Result<()> {
        let node = registry.windows_boot().ok_or_else(layer_changed)?;
        let s = &mut plan["spec"];
        s["startStrategy"] = json!("Paused");
        s["nodeSelector"]["kubernetes.io/hostname"] = json!(node);
        if let Some(d) = guest {
            s["domain"]["firmware"]["uuid"] = json!(d.project);
            if d.mode == Retain::Memory {
                // This mode has no independently retained writable data disk.
                // A paused guest cannot handle ACPI. The controller persists
                // and fsyncs its point before requesting source collection.
                // Explicit discard and TTL already drop the live state.
                s["terminationGracePeriodSeconds"] = json!(0);
            }
            match d.mode {
                Retain::Project => {
                    s["domain"]["devices"]["disks"].as_array_mut().ok_or_else(layer_changed)?
                        .push(json!({"name":"project","disk":{"bus":"sata"},"serial":format!("GH{}",&d.serial.simple().to_string()[..16])}));
                    s["volumes"].as_array_mut().ok_or_else(layer_changed)?
                        .push(json!({"name":"project","emptyDisk":{"capacity":format!("{}Mi",d.bytes/MIB)}}));
                }
                Retain::Memory if d.web => {
                    let mac = d.serial.as_bytes();
                    s["domain"]["devices"]["interfaces"][0]["macAddress"] = json!(format!(
                        "02:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                        mac[0], mac[1], mac[2], mac[3], mac[4]
                    ));
                }
                _ => (),
            }
        }
        Ok(())
    }
    pub(in crate::qemu) async fn initialize(
        &mut self,
        registry: &Registry,
        t: Target,
    ) -> Result<()> {
        if self.linked {
            return Ok(());
        }
        registry.node_op(t, Request::ConfigurePointer).await?;
        if let Some(serial) = self.ephemeral {
            registry
                .attach_layer(t, serial, Slot::System, self.bytes, true)
                .await?;
        }
        if let Some(c) = self.claim {
            let d = registry.owned_layer(c, t.sandbox)?;
            let slot = if d.mode == Retain::Memory {
                Slot::System
            } else {
                Slot::Project
            };
            registry
                .attach_layer(t, d.serial, slot, d.bytes, !d.initialized)
                .await?;
            if let Some(point) = d.point {
                registry.point_op(t, Operation::Restore, point).await?;
            }
            let _guard = lock(&registry.root().join("registry.lock"))?;
            let mut now = registry.owned_layer(c, t.sandbox)?;
            if d.point != now.point {
                return Err(layer_changed());
            }
            now.initialized = true;
            atomic(&registry.layer_path(d.project), &now)?;
        }
        self.linked = true;
        Ok(())
    }
    pub(in crate::qemu) async fn start(&mut self, registry: &Registry, t: Target) -> Result<()> {
        if !self.linked {
            return Err(layer_changed());
        }
        registry.set_paused(t, false).await?;
        if let Some(c) = self.claim {
            let _guard = lock(&registry.root().join("registry.lock"))?;
            let mut d = registry.owned_layer(c, t.sandbox)?;
            if let Some(restored) = d.point.take() {
                d.previous = Some(restored);
                atomic(&registry.layer_path(c.project), &d)?;
            }
        }
        self.ready = true;
        Ok(())
    }
    pub(in crate::qemu) fn retire(&self, registry: &Registry, sid: Uuid) -> Result<()> {
        if let Some(c) = self.claim {
            registry.retire_layer(c, sid)?;
        }
        if let Some(serial) = self.ephemeral {
            registry.drop_file(serial)?;
        }
        Ok(())
    }
}

impl Registry {
    #[cfg(target_os = "linux")]
    async fn attach_layer(
        &self,
        t: Target,
        serial: Uuid,
        slot: Slot,
        bytes: u64,
        initialize: bool,
    ) -> Result<()> {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let path = self.file_path(serial);
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(initialize)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)
            .map_err(io)?;
        let info = file.metadata().map_err(io)?;
        if !info.is_file()
            || info.uid() != self.root().metadata().map_err(io)?.uid()
            || info.nlink() != 1
            || info.mode() & 0o777 != 0o600
            || !initialize && info.len() == 0
        {
            return Err(layer_changed());
        }
        self.sync_layer_root()?;
        self.mount_layer(
            t,
            Request::Mount {
                slot,
                bytes,
                initialize,
                serial,
            },
            &file,
        )
        .await
    }
    #[cfg(not(target_os = "linux"))]
    async fn attach_layer(&self, _: Target, _: Uuid, _: Slot, _: u64, _: bool) -> Result<()> {
        Err(unavailable("Linux volume handoff required"))
    }

    async fn node_op(&self, t: Target, op: Request) -> Result<()> {
        match self.invoke(t, op).await? {
            Reply::Prepared => Ok(()),
            Reply::Failure { reason } if reason == "busy" => {
                Err(conflict("Desktop operation in progress or changed"))
            }
            _ => Err(unavailable("Desktop node did not confirm Windows startup")),
        }
    }
    async fn point_op(&self, t: Target, op: Operation, point: Uuid) -> Result<()> {
        let until = tokio::time::Instant::now() + Duration::from_secs(420);
        loop {
            match self.invoke(t, Request::Sleep { op, point }).await? {
                Reply::Prepared => return Ok(()),
                Reply::Failure { reason }
                    if reason == "busy" && tokio::time::Instant::now() < until =>
                {
                    tokio::time::sleep(Duration::from_millis(500)).await
                }
                _ => return Err(unavailable("Windows memory state was not confirmed")),
            }
        }
    }
    async fn paused(&self, t: Target) -> Result<bool> {
        let name = format!("gh-run-{}", t.sandbox);
        let c = &self.cluster;
        let vm = c.get(cluster::VMI, &name).await?.ok_or_else(missing)?;
        if cluster::uid(&vm)? != t.vmi
            || vm["status"]["phase"] != "Running"
            || !vm["metadata"]["deletionTimestamp"].is_null()
            || vm["status"]["nodeName"] != self.windows_boot().ok_or_else(layer_changed)?
            || c.active_launcher(&vm)
                .await?
                .map(|p| cluster::uid(&p))
                .transpose()?
                != Some(t.pod)
        {
            return Err(layer_changed());
        }
        Ok(vm["status"]["conditions"].as_array().is_some_and(|all| {
            all.iter()
                .any(|x| x["type"] == "Paused" && x["status"] == "True")
        }))
    }
    async fn set_paused(&self, t: Target, requested: bool) -> Result<()> {
        self.match_desktop(&t)?;
        if self.paused(t).await? == requested {
            return Ok(());
        }
        let op = if requested { "pause" } else { "unpause" };
        let uri = format!(
            "/apis/subresources.kubevirt.io/v1/namespaces/{}/virtualmachineinstances/gh-run-{}/{op}",
            self.cluster.config.namespace, t.sandbox
        );
        let res = self
            .cluster
            .request(reqwest::Method::PUT, &uri)?
            .timeout(Duration::from_secs(25))
            .json(&json!({}))
            .send()
            .await
            .map_err(|_| unavailable("KubeVirt did not acknowledge the pause state"))?;
        if !res.status().is_success() && !matches!(res.status(), reqwest::StatusCode::CONFLICT) {
            return Err(unavailable("KubeVirt pause permission unavailable"));
        }
        let until = tokio::time::Instant::now() + Duration::from_secs(36);
        while tokio::time::Instant::now() < until {
            if self.paused(t).await? == requested {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(350)).await;
        }
        Err(unavailable("KubeVirt pause state not confirmed"))
    }
    /// Persist a complete memory point on the current system overlay. The
    /// caller must still collect the original VMI before reporting success.
    /// A retry after a lost response uses the same guest, lease and tag.
    pub async fn suspend_windows(
        &self,
        actor: Uuid,
        project: Uuid,
        lease: Uuid,
        h: &RuntimeHandle,
    ) -> Result<()> {
        let t = self.desktop_target(h).await?;
        let c = Claim { project, lease };
        let (point, prev) = {
            let _guard = lock(&self.root().join("registry.lock"))?;
            let mut d = self.owned_layer(c, t.sandbox)?;
            if d.actor != actor || d.mode != Retain::Memory || !d.initialized {
                return Err(layer_changed());
            }
            if d.point.is_some() {
                return Ok(());
            }
            let point = *d.saving.get_or_insert_with(Uuid::new_v4);
            atomic(&self.layer_path(project), &d)?;
            (point, d.previous)
        };
        let result = async {
            self.set_paused(t, true).await?;
            if let Some(prior) = prev {
                self.point_op(t, Operation::Delete, prior).await?
            }
            self.point_op(t, Operation::Save, point).await?;
            if !self.paused(t).await? {
                return Err(layer_changed());
            }
            let _guard = lock(&self.root().join("registry.lock"))?;
            let mut d = self.owned_layer(c, t.sandbox)?;
            if d.saving != Some(point) {
                return Err(layer_changed());
            }
            File::open(self.file_path(d.serial))
                .and_then(|f| f.sync_all())
                .map_err(io)?;
            d.previous = None;
            d.point = d.saving.take();
            atomic(&self.layer_path(project), &d)
        }
        .await;
        if result.is_err() {
            // If the node is still writing, retain the original lease and
            // require a retry. Never treat an uncertain guest as collected.
            if self
                .node_op(
                    t,
                    Request::Sleep {
                        op: Operation::Delete,
                        point,
                    },
                )
                .await
                .is_ok()
            {
                self.set_paused(t, false).await?;
                let _guard = lock(&self.root().join("registry.lock"))?;
                let mut d = self.owned_layer(c, t.sandbox)?;
                d.saving = None;
                atomic(&self.layer_path(project), &d)?;
            }
        }
        result
    }
}
