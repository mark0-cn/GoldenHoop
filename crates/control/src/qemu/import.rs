//! Explicit, resumable imports. An upload is private to the administrator
//! until validation, trial cleanup and a separate publication have succeeded.
use super::*;
use super::{
    cluster::{DV, PVC, VMI},
    driver::Hardware,
    registry::Record,
};
use tokio::{
    io::AsyncReadExt,
    time::{Instant, sleep, timeout},
};

fn expired() -> ApiError {
    unavailable("QEMU image verification timed out. Check CDI and the KVM node")
}
fn trial(id: Uuid) -> String {
    format!("gh-verify-{id}")
}
fn base(id: Uuid) -> String {
    format!("gh-image-{id}")
}
impl Registry {
    pub async fn readiness(&self) -> Result<()> {
        self.import_profile().await.map(|_| ())
    }
    /// Probe the provider and report the hardware policy that would apply now.
    /// Admission rechecks the labels before creating a Windows guest.
    pub async fn import_profile(&self) -> Result<WindowsProfile> {
        let windows = self.cluster.ready().await?;
        if !self.uploads_enabled() {
            return Err(unavailable("CDI upload proxy not configured"));
        }
        if self.cluster.config.upload_signer_uid.is_some() {
            let res = self
                .cluster
                .upload_client()
                .await?
                .get("https://cdi-uploadproxy.cdi.svc/healthz")
                .timeout(Duration::from_secs(4))
                .send()
                .await
                .map_err(|_| unavailable("Cannot reach the CDI upload proxy over verified TLS"))?;
            if !res.status().is_success() {
                return Err(unavailable("CDI upload proxy is not ready"));
            }
        }
        self.cluster
            .send(
                reqwest::Method::GET,
                &format!("{}?limit=1", self.cluster.path(DV)),
                None,
            )
            .await?
            .ok_or_else(|| unavailable("CDI is unavailable"))?;
        Ok(windows)
    }
    /// Check policy before reserving an upload for a strictly configured cluster.
    pub async fn check_target(&self, guest: Guest) -> Result<()> {
        if guest == Guest::Windows
            && self.cluster.config.windows_optimizations == windows::Policy::Required
        {
            self.cluster.ready().await?.check(guest)?;
        }
        Ok(())
    }
    /// Dispatch verification once. The API can return the receipt immediately;
    /// the daemon continues reading verified chunks even if the browser closes.
    pub fn verify(&self, id: Uuid) -> Result<Image> {
        let guard = self.guard(id)?;
        let mut r = self.record(id)?;
        if matches!(
            r.image.phase,
            Phase::Review | Phase::Published | Phase::Retired
        ) {
            return Ok(r.image);
        }
        if r.image.received != r.image.spec.bytes
            || r.image.virtual_bytes.is_none()
            || r.cleared
            || r.image.received == 0
            || r.image.phase == Phase::Cancelling
        {
            return Err(conflict("Upload all chunks before verification"));
        }
        if r.image.phase == Phase::Uploading || r.image.phase == Phase::Failed {
            r.image.phase = Phase::Verifying;
            r.image.detail = None;
            self.write(&r)?;
        }
        let receipt = r.image.clone();
        let registry = self.clone();
        tokio::spawn(async move {
            let _guard = guard;
            let outcome =
                match timeout(Duration::from_secs(6 * 3600), registry.process(&mut r)).await {
                    Ok(result) => result,
                    Err(_) => Err(expired()),
                };
            let cleanup = registry.cleanup_trial(&r).await;
            match outcome.and(cleanup) {
                Ok(()) => {
                    r.image.phase = Phase::Review;
                    r.trial_uid = None;
                    r.image.detail = None;
                }
                Err(e) => {
                    r.image.phase = Phase::Failed;
                    r.image.detail = Some(e.message);
                }
            }
            if let Err(e) = registry.write(&r) {
                eprintln!(
                    "QEMU verification receipt {}: {}",
                    r.image.id, e.code as u32
                )
            }
        });
        Ok(receipt)
    }
    /// Reconcile interrupted jobs on startup. Never repeat an uncertain CDI
    /// upload. Poll the same DataVolume and require an explicit new attempt.
    pub fn resume(&self) -> Result<()> {
        self.resume_copies()?;
        for item in self.list()? {
            match item.phase {
                Phase::Importing | Phase::Verifying | Phase::Booting => {
                    let _ = self.verify(item.id);
                }
                Phase::Cancelling => {
                    let registry = self.clone();
                    tokio::spawn(async move {
                        let _ = registry.cancel(item.id).await;
                    });
                }
                _ => (),
            }
        }
        Ok(())
    }
    async fn cleanup_trial(&self, r: &Record) -> Result<()> {
        let id = r.image.id;
        if r.pv_uid.is_none() && r.trial_uid.is_none() {
            return Ok(());
        }
        self.cluster
            .remove(VMI, &trial(id), id, id, r.trial_uid)
            .await
    }
    async fn process(&self, r: &mut Record) -> Result<()> {
        let c = &self.cluster;
        let id = r.image.id;
        let disk = base(id);
        let guest = trial(id);
        self.import_profile().await?.check(r.image.spec.os)?;
        if r.dv_uid.is_none() {
            self.check_free(&r.image, &self.list()?)?;
        }
        let sum = self.verify_parts(r).await?;
        if r.dv_uid.is_none() {
            self.check_free(&r.image, &self.list()?)?;
        }
        r.image.sha256 = Some(sum);
        r.image.phase = Phase::Importing;
        self.write(r)?;
        // CDI accounts for filesystem overhead when using spec.storage.
        let size = r.image.virtual_bytes.ok_or_else(missing)?.div_ceil(GIB);
        let mut metadata = c.meta(&disk, id, id);
        metadata["annotations"] =
            json!({"cdi.kubevirt.io/storage.bind.immediate.requested":"true"});
        let plan = json!({"apiVersion":"cdi.kubevirt.io/v1beta1","kind":"DataVolume","metadata":metadata,
            "spec":{"source":{"upload":{}},"contentType":"kubevirt",
              "storage":{"storageClassName":c.config.storage_class,"accessModes":["ReadWriteOnce"],"volumeMode":"Filesystem",
                  "resources":{"requests":{"storage":format!("{size}Gi")}}}}});
        let mut dv = if r.dv_uid.is_some() {
            c.get(DV, &disk).await?.ok_or_else(missing)?
        } else {
            if c.get(PVC, &disk).await?.is_some() && c.get(DV, &disk).await?.is_none() {
                return Err(conflict("Disk name already in use"));
            }
            c.ensure(DV, &plan, id, id).await?
        };
        let observed = c.verify(&dv, &disk, id, id)?;
        if r.dv_uid.is_some_and(|i| i != observed) {
            return Err(conflict("Import DataVolume was replaced"));
        }
        r.dv_uid = Some(observed);
        self.write(r)?;
        let mut deadline = Instant::now() + Duration::from_secs(900);
        loop {
            if c.verify(&dv, &disk, id, id)? != observed
                || !dv["metadata"]["deletionTimestamp"].is_null()
            {
                return Err(conflict("CDI identity changed"));
            }
            match dv["status"]["phase"].as_str() {
                Some("Succeeded") if r.submitted => break,
                Some("UploadReady") if !r.submitted => {
                    r.submitted = true;
                    self.write(r)?;
                    self.upload(r, &disk).await?;
                    deadline = Instant::now() + Duration::from_secs(3600);
                }
                Some("Failed") => {
                    return Err(unavailable(
                        "CDI rejected the import. Inspect the DataVolume events",
                    ));
                }
                _ => (),
            }
            if Instant::now() >= deadline {
                return Err(expired());
            }
            sleep(Duration::from_secs(3)).await;
            dv = c.get(DV, &disk).await?.ok_or_else(missing)?;
        }
        let pv = c.get(PVC, &disk).await?.ok_or_else(missing)?;
        if !pv["metadata"]["ownerReferences"]
            .as_array()
            .is_some_and(|a| {
                a.iter().any(|o| {
                    o["kind"] == "DataVolume"
                        && o["uid"] == observed.to_string()
                        && o["controller"] == true
                })
            })
        {
            return Err(conflict("Imported PVC is not owned by this DataVolume"));
        }
        let pid = cluster::uid(&pv)?;
        if r.pv_uid.is_some_and(|id| id != pid) {
            return Err(conflict("Source disk was replaced"));
        }
        r.pv_uid = Some(pid);
        let source = self.verified_source(r).await?;
        r.image.phase = Phase::Booting;
        self.write(r)?;
        if r.trial_uid.is_some() {
            self.cleanup_trial(r).await?;
            r.trial_uid = None;
            self.write(r)?;
        }
        let plan = c.plan(
            &guest,
            id,
            id,
            Hardware {
                image: &r.image,
                source: &source,
                writable: false,
                cpu: r.boot_defaults.map_or(2, |d| d.cpu_millis / 1000),
                mib: r.boot_defaults.map_or(4096, |d| d.memory_mib),
            },
        );
        let vmi = c.provision(&plan, id, id).await?;
        r.trial_uid = Some(vmi);
        self.write(r)?;
        timeout(Duration::from_secs(420),async{
            loop {
                let v=c.get(VMI,&guest).await?.ok_or_else(missing)?;
                if c.verify(&v,&guest,id,id)?!=vmi {return Err(conflict("Verification VM replaced"))}
                match v["status"]["phase"].as_str(){
                    Some("Running") if c.accelerated(&v).await? => {
                        if r.image.spec.managed{
                            use goldenhoop_protocol::{AgentRequest,AgentResponse,AgentReply,AGENT_WIRE_ID};
                            if matches!(timeout(Duration::from_secs(12),c.exchange(&guest,vmi,&AgentRequest::Ping)).await,
                              Ok(Ok(AgentReply::Success(AgentResponse::Pong{version}))) if version==AGENT_WIRE_ID){return Ok(())}
                        }else if let Ok(mut io)=c.display(&guest,vmi).await{
                            let mut banner=[0u8;12];
                            if matches!(timeout(Duration::from_secs(6),io.read_exact(&mut banner)).await,Ok(Ok(12)))&& &banner[..4]==b"RFB "{return Ok(())}
                        }
                    }
                    Some("Succeeded"|"Failed")=>return Err(unavailable("Trial VM stopped before readiness")),
                    _=>()
                }
                sleep(Duration::from_secs(4)).await
            }
        }).await.map_err(|_|expired())?
    }
    async fn upload(&self, r: &Record, disk: &str) -> Result<()> {
        let c = &self.cluster;
        let proxy = c.upload_client().await?;
        let url = c.config.upload_proxy.as_ref().ok_or_else(missing)?;
        let spec = json!({"apiVersion":"upload.cdi.kubevirt.io/v1beta1","kind":"UploadTokenRequest",
            "metadata":{"namespace":c.config.namespace,"name":format!("gh-upload-{}",r.image.id)},
            "spec":{"pvcName":disk}});
        let grant = c
            .send(
                reqwest::Method::POST,
                &c.path("uploadtokenrequests"),
                Some(&spec),
            )
            .await?
            .ok_or_else(missing)?;
        let token = grant["status"]["token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(missing)?;
        let store = self.blobs.clone();
        let parts = self.parts(r)?;
        let stream = async_stream::stream! {
            for part in parts{
                let Ok(part)=part else {
                    yield Err(std::io::Error::other("disk upload index changed"));
                    break;
                };
                yield store.read(&part).await.map_err(|_|std::io::Error::other("input changed"));
            }
        };
        let status = proxy
            .post(format!("{url}/v1beta1/upload"))
            .bearer_auth(token)
            .timeout(Duration::from_secs(5 * 3600))
            .header("content-type", "application/octet-stream")
            .header("content-length", r.image.spec.bytes)
            .body(reqwest::Body::wrap_stream(stream))
            .send()
            .await
            .map_err(|_| unavailable("CDI upload reply lost. Reconcile this same import"))?
            .status();
        if !status.is_success() {
            return Err(unavailable("CDI did not accept the disk"));
        }
        Ok(())
    }
    /// Require the reviewed full digest. Neither trial success nor browser
    /// refresh publishes a template automatically.
    pub async fn publish(&self, id: Uuid, sha: &str, retire: bool) -> Result<Image> {
        let _guard = self.guard(id)?;
        let mut r = self.record(id)?;
        if r.image.sha256.as_deref() != Some(sha) || !digest(sha) {
            return Err(conflict("Review the current image digest"));
        }
        if retire {
            if !r.image.admin_only && !matches!(r.image.phase, Phase::Published | Phase::Retired) {
                return Err(conflict("Not a published image"));
            }
            r.image.admin_only = false;
            r.image.phase = Phase::Retired;
        } else {
            if !matches!(
                r.image.phase,
                Phase::Review | Phase::Retired | Phase::Published
            ) {
                return Err(conflict(
                    "Verification and guest cleanup must complete first",
                ));
            }
            self.cluster.namespace().await?;
            self.verified_source(&r).await?;
            if !r.cleared {
                self.clear_parts(&mut r).await?;
            }
            r.image.admin_only = false;
            r.image.phase = Phase::Published;
        }
        self.write(&r)?;
        Ok(r.image)
    }
    /// Keep the disk unpublished, but let its installation administrator
    /// launch temporary, offline, display-only review copies. Replays of the
    /// same digest reuse the same base volume and never expand visibility.
    pub async fn admin_review(&self, id: Uuid, sha: &str) -> Result<Image> {
        let _guard = self.guard(id)?;
        let mut r = self.record(id)?;
        if !digest(sha)
            || r.image.sha256.as_deref() != Some(sha)
            || !matches!(r.image.phase, Phase::Review | Phase::Retired)
            || r.image.spec.managed
            || r.trial_uid.is_some()
            || r.pv_uid.is_none()
        {
            return Err(conflict(
                "Only a verified unpublished console disk is eligible",
            ));
        }
        self.cluster.namespace().await?;
        self.verified_source(&r).await?;
        if !r.cleared {
            self.clear_parts(&mut r).await?;
        }
        r.image.phase = Phase::Review;
        r.image.admin_only = true;
        self.write(&r)?;
        Ok(r.image)
    }
    /// Purge an unused retired version only after explicit digest confirmation.
    /// The record enters durable cleanup before deleting its verified volume.
    /// An interrupted deletion resumes through the same cancellation path.
    pub async fn purge_retired(&self, id: Uuid, sha: &str) -> Result<Image> {
        {
            let _guard = self.guard(id)?;
            let _budget = registry::lock(&self.root().join("registry.lock"))?;
            let mut r = self.record(id)?;
            if r.image.phase != Phase::Retired
                || r.image.admin_only
                || !r.cleared
                || r.pv_uid.is_none()
                || !digest(sha)
                || r.image.sha256.as_deref() != Some(sha)
            {
                return Err(conflict("Retire and confirm the same disk before deletion"));
            }
            self.version_unused(id)?;
            r.image.phase = Phase::Cancelling;
            self.write(&r)?;
        }
        self.cancel(id).await
    }
    pub async fn cancel(&self, id: Uuid) -> Result<Image> {
        let _guard = self.guard(id)?;
        let mut r = self.record(id)?;
        if r.image.admin_only || matches!(r.image.phase, Phase::Published | Phase::Retired) {
            return Err(conflict("Published disks must be retired, not cancelled"));
        }
        if r.image.phase == Phase::Cancelled {
            return Ok(r.image);
        }
        r.image.phase = Phase::Cancelling;
        self.write(&r)?;
        self.cleanup_trial(&r).await?;
        if r.dv_uid.is_some() || r.submitted {
            self.cluster.remove(DV, &base(id), id, id, r.dv_uid).await?;
            let name = base(id);
            let scratch = format!("{name}-scratch");
            let deadline = Instant::now() + Duration::from_secs(90);
            loop {
                let main = self.cluster.get(PVC, &name).await?;
                if let Some(pvc) = &main {
                    let owned = pvc["metadata"]["ownerReferences"]
                        .as_array()
                        .is_some_and(|refs| {
                            refs.iter().any(|o| {
                                o["kind"] == "DataVolume"
                                    && o["controller"] == true
                                    && r.dv_uid.is_some_and(|u| o["uid"] == u.to_string())
                            })
                        });
                    if !owned || r.pv_uid.is_some_and(|u| cluster::uid(pvc).ok() != Some(u)) {
                        return Err(conflict("CDI disk ownership changed during cleanup"));
                    }
                } else if self.cluster.get(PVC, &scratch).await?.is_none() {
                    break;
                }
                if Instant::now() >= deadline {
                    return Err(conflict(
                        "Waiting for CDI to release the disk and its scratch space",
                    ));
                }
                sleep(Duration::from_millis(750)).await;
            }
        } else if r.cleared && r.pv_uid.is_some() {
            self.delete_version_volume(&r).await?;
        }
        if !r.cleared {
            self.clear_parts(&mut r).await?;
        }
        r.image.phase = Phase::Cancelled;
        self.write(&r)?;
        Ok(r.image)
    }
}
