//! Reconcile the exact objects recorded at admission, including after an API
//! restart. A verified result is committed before removing the copy Pod. Once
//! committed we can retry publication, but must never roll back the new asset.
use super::*;
use pod::POD;

impl Registry {
    pub(super) fn dispatch(&self, id: Uuid) {
        let registry = self.clone();
        tokio::spawn(async move {
            let Ok(_running) = lock(&registry.copy_path(id).with_extension("lock")) else {
                return;
            };
            loop {
                match registry.reconcile_copy(id).await {
                    Ok(false) => return,
                    Ok(true) => tokio::time::sleep(Duration::from_secs(3)).await,
                    Err(e) => {
                        eprintln!("Offline disk {id} pending reconciliation ({:?})", e.code);
                        tokio::time::sleep(Duration::from_secs(15)).await;
                    }
                }
            }
        });
    }

    async fn reconcile_copy(&self, id: Uuid) -> Result<bool> {
        let mut job = self.job(id)?;
        let c = &self.cluster;
        match job.view.phase {
            Step::Queued | Step::Copying => {
                if let Err(error) = self.advance(&mut job).await {
                    job.view.phase = Step::Cleaning;
                    job.view.detail = Some(error.message);
                    self.commit_job(&job)?;
                }
            }
            Step::Verifying => {
                c.remove(POD, &job.pod(), job.view.result_id, job.intent, job.pod_uid)
                    .await?;
                self.check_target_claim(&job).await?;
                self.commit_result(&job)?;
                job.view.phase = Step::Ready;
                job.view.completed_at = Some(Utc::now());
                self.commit_job(&job)?;
            }
            Step::Cleaning | Step::Deleting => {
                let deleting = job.view.phase == Step::Deleting;
                if !deleting {
                    c.remove(POD, &job.pod(), job.view.result_id, job.intent, job.pod_uid)
                        .await?;
                }
                c.remove(
                    PVC,
                    &job.target(),
                    job.view.result_id,
                    job.intent,
                    job.target_uid,
                )
                .await?;
                job.view.phase = if deleting {
                    Step::Deleted
                } else {
                    Step::Failed
                };
                job.view.completed_at = Some(Utc::now());
                self.commit_job(&job)?;
            }
            _ => return Ok(false),
        }
        Ok(job.view.active())
    }
    fn valid_claim(&self, claim: &Value, expected: Uuid) -> Result<()> {
        if uid(claim)? != expected
            || claim["status"]["phase"] != "Bound"
            || !claim["metadata"]["deletionTimestamp"].is_null()
            || claim["spec"]["volumeMode"] != "Filesystem"
            || claim["spec"]["storageClassName"] != self.cluster.config.storage_class
        {
            return Err(conflict("System disk identity or binding changed"));
        }
        Ok(())
    }
    async fn check_target_claim(&self, j: &Job) -> Result<()> {
        let claim = self
            .cluster
            .get(PVC, &j.target())
            .await?
            .ok_or_else(missing)?;
        self.cluster
            .verify(&claim, &j.target(), j.view.result_id, j.intent)?;
        self.valid_claim(&claim, j.target_uid.ok_or_else(missing)?)
    }
    async fn advance(&self, j: &mut Job) -> Result<()> {
        let c = &self.cluster;
        if c.config.copy_image.as_ref() != Some(&j.helper) || !pinned(&j.helper) {
            return Err(conflict("The approved disk helper changed during the copy"));
        }
        if Utc::now() - j.view.created_at > chrono::Duration::minutes(125) {
            return Err(unavailable(
                "Disk copy timed out. The original is unchanged",
            ));
        }
        c.namespace().await?;
        if j.view.phase == Step::Queued {
            let source = c.get(PVC, &j.source_name).await?.ok_or_else(missing)?;
            self.valid_claim(&source, j.source_uid)?;
            // The workbench/driver fence holds even if the API restarts. Also
            // reject a source still mounted by a terminating VM launcher.
            if !j.view.action.creates_workspace() {
                let pods = c
                    .send(reqwest::Method::GET, &c.path(POD), None)
                    .await?
                    .ok_or_else(missing)?;
                if pods["items"]
                    .as_array()
                    .ok_or_else(missing)?
                    .iter()
                    .any(|p| {
                        p["metadata"]["name"] != j.pod()
                            && !matches!(
                                p["status"]["phase"].as_str(),
                                Some("Succeeded" | "Failed")
                            )
                            && p["spec"]["volumes"].as_array().is_some_and(|vols| {
                                vols.iter().any(|v| {
                                    v["persistentVolumeClaim"]["claimName"] == j.source_name
                                })
                            })
                    })
                {
                    return Err(conflict(
                        "Wait for all guest processes to release the working disk",
                    ));
                }
            }
            let capacity = source["spec"]["resources"]["requests"]["storage"]
                .as_str()
                .ok_or_else(missing)?;
            let claim = json!({"apiVersion":"v1","kind":"PersistentVolumeClaim","metadata":c.meta(&j.target(),j.view.result_id,j.intent),
              "spec":{"accessModes":["ReadWriteOnce"],"storageClassName":c.config.storage_class,"volumeMode":"Filesystem",
              "resources":{"requests":{"storage":capacity}}}});
            let v = c.ensure(PVC, &claim, j.view.result_id, j.intent).await?;
            let seen = c.verify(&v, &j.target(), j.view.result_id, j.intent)?;
            if j.target_uid.is_some_and(|id| id != seen)
                || seen == j.source_uid
                || !v["spec"]["dataSource"].is_null()
                || !v["spec"]["dataSourceRef"].is_null()
                || v["spec"]["storageClassName"] != c.config.storage_class
                || v["spec"]["volumeMode"] != "Filesystem"
                || v["spec"]["accessModes"] != json!(["ReadWriteOnce"])
                || v["spec"]["resources"]["requests"]["storage"] != capacity
            {
                return Err(conflict("Unexpected working volume"));
            }
            j.target_uid = Some(seen);
            self.commit_job(j)?;
            // WaitForFirstConsumer volumes are provisioned only after scheduling.
            let p = c
                .ensure(POD, &j.plan(c), j.view.result_id, j.intent)
                .await?;
            j.pod_uid = Some(j.verify_pod(c, &p)?);
            j.view.phase = Step::Copying;
            self.commit_job(j)?;
        }
        let p = c
            .get(POD, &j.pod())
            .await?
            .ok_or_else(|| conflict("Copy Pod disappeared before confirmation"))?;
        j.verify_pod(c, &p)?;
        match p["status"]["phase"].as_str() {
            Some("Succeeded") => {
                j.receipt(&p)?;
                self.check_target_claim(j).await?;
                self.valid_claim(
                    &c.get(PVC, &j.source_name).await?.ok_or_else(missing)?,
                    j.source_uid,
                )?;
                j.view.phase = Step::Verifying;
                self.commit_job(j)?;
            }
            Some("Failed") => {
                return Err(unavailable(
                    "Offline disk copy failed. The original is unchanged",
                ));
            }
            _ => (),
        }
        Ok(())
    }

    pub(super) fn commit_result(&self, j: &Job) -> Result<()> {
        let v = &j.view;
        let id = v.result_id;
        let sha = v
            .sha256
            .as_deref()
            .filter(|s| digest(s))
            .ok_or_else(missing)?;
        let pvc = Some(j.target_uid.ok_or_else(missing)?);
        match v.action {
            CopyAction::Prepare | CopyAction::Restore => {
                let path = self.disk_path(id);
                let _disk = lock(&path.with_extension("lock"))?;
                if path.try_exists().map_err(io)? {
                    let d: PrivateDisk = read(&path)?;
                    if !d.copied
                        || d.pvc != pvc
                        || d.bytes != Some(v.bytes)
                        || d.intent != j.intent
                        || d.image != v.image
                        || d.project != id
                    {
                        return Err(conflict("A different working disk already exists"));
                    }
                    return Ok(());
                }
                let d = PrivateDisk {
                    project: id,
                    image: v.image,
                    intent: j.intent,
                    pvc,
                    lease: Uuid::nil(),
                    holder: None,
                    copied: true,
                    bytes: Some(v.bytes),
                };
                atomic(&path, &d)
            }
            CopyAction::SaveVersion => {
                let _version = self.guard(id)?;
                if self.path(id).try_exists().map_err(io)? {
                    let existing = self.record(id)?;
                    if existing.pv_uid != pvc || existing.image.sha256.as_deref() != Some(sha) {
                        return Err(conflict("A different version already exists"));
                    }
                    return Ok(());
                }
                let mut spec = self.record(v.image)?.image.spec;
                spec.name = v.name.clone();
                spec.bytes = v.bytes;
                spec.format = Format::Raw;
                spec.sha256 = v.sha256.clone();
                spec.validate(self.max_disk_size())?;
                let image = Image {
                    id,
                    spec,
                    phase: Phase::Review,
                    admin_only: true,
                    received: v.bytes,
                    virtual_bytes: Some(v.bytes),
                    sha256: v.sha256.clone(),
                    created_at: Utc::now(),
                    detail: None,
                };
                self.write(&Record {
                    image,
                    pv_uid: pvc,
                    trial_uid: None,
                    dv_uid: None,
                    submitted: false,
                    cleared: true,
                    pending: None,
                })
            }
            CopyAction::Snapshot => Ok(()),
        }
    }
}
