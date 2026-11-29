//! Manager-owned disk-only jobs. Client IPC owns neither the original source
//! lease nor a producer which might continue after a reply is lost.
use super::*;
use crate::rootfs::{RootfsCaptureIntent, storage::RootfsStore};

fn source_identity(record: &VmJournal, capture: Uuid) -> crate::checkpoint::CaptureIdentity {
    crate::checkpoint::CaptureIdentity {
        installation: record.owner.installation_id,
        sandbox: record.owner.sandbox_id,
        source_generation: record.owner.generation,
        capture,
        request_sha256: record.owner.request_sha256.clone(),
    }
}
fn source_status(
    mut value: serde_json::Value,
    record: &VmJournal,
    capture: Uuid,
) -> serde_json::Value {
    let released = record.rootfs_hold != Some(capture)
        && (record.phase == "collected"
            || value["phase"] == "refused"
            || value["source_resumed"] == true && value["producer_settled"] == true);
    value["source_released"] = serde_json::Value::Bool(released);
    value["source_collected"] = serde_json::Value::Bool(record.phase == "collected");
    value
}

impl DriverConfig {
    pub(crate) fn rootfs_store(&self) -> Result<RootfsStore> {
        let policy = self.rootfs.as_ref().ok_or_else(|| {
            ApiError::new(
                ErrorCode::UnsupportedCapability,
                "native rootfs capture is disabled",
            )
        })?;
        RootfsStore::open_or_initialize(
            &self.data_root.join("rootfs"),
            self.installation_id,
            policy.store.clone(),
        )
    }
}
fn bound(intent: &RootfsCaptureIntent, record: &VmJournal) -> Result<()> {
    let source = &intent.source;
    let owner = &record.owner;
    if source.installation != owner.installation_id
        || source.sandbox != owner.sandbox_id
        || source.source_generation != owner.generation
        || source.request_sha256 != owner.request_sha256
    {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "rootfs capture belongs to another original source intent",
        )
        .into());
    }
    Ok(())
}
impl NativeEngine {
    pub(in crate::lifecycle) async fn rootfs_validate(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        let result: Result<serde_json::Value> = async {
            use goldenhoop_images::rootfs::{InspectionPhase, driver::RootfsInspector};
            if capture.is_nil() {
                return Err(
                    ApiError::new(ErrorCode::InvalidRequest, "rootfs capture ID is nil").into(),
                );
            }
            let policy = self
                .inner
                .cfg
                .rootfs
                .as_ref()
                .ok_or_else(|| {
                    ApiError::new(
                        ErrorCode::UnsupportedCapability,
                        "native rootfs inspection is disabled",
                    )
                })?
                .clone();
            let image = policy.inspector_image.clone().ok_or_else(|| {
                ApiError::new(
                    ErrorCode::UnsupportedCapability,
                    "native rootfs inspector image is not pinned",
                )
            })?;
            let store = self.inner.cfg.rootfs_store()?;
            let original = self.for_handle(handle)?;
            let intent = store
                .intent(capture)?
                .ok_or_else(|| ApiError::new(ErrorCode::NotFound, "rootfs capture not found"))?;
            bound(&intent, &original)?;
            let policy = self.inner.cfg.rootfs_capture_policy(&intent.origin)?;
            let accepted = source_status(store.inspect(capture)?, &original, capture);
            if matches!(accepted["phase"].as_str(), Some("ready" | "collected")) {
                return Ok(accepted);
            }
            if accepted["phase"] != "captured"
                || accepted["source_resumed"] != true
                || original.rootfs_hold.is_some() && original.phase != "collected"
            {
                return Err(ApiError::new(
                    ErrorCode::InvalidState,
                    "rootfs original capture or source release is not acknowledged",
                )
                .into());
            }
            let permit = match self.inner.capture_slot.clone().try_acquire_owned() {
                Ok(permit) => permit,
                Err(_) if !accepted["inspector"].is_null() => return Ok(accepted),
                Err(_) => {
                    return Err(ApiError::new(
                        ErrorCode::QuotaExceeded,
                        "native bounded disk worker is reserved",
                    )
                    .into());
                }
            };
            let mut session = store.resume(&intent)?;
            let expected =
                session.inspection_intent(image, policy.inventory.clone(), policy.guest.clone())?;
            let previous = session.inspection_job().cloned();
            if let Some(previous) = &previous
                && previous.intent.fingerprint()? != expected.fingerprint()?
            {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "original rootfs inspector policy differs",
                )
                .into());
            }
            let task = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                runtime.block_on(async {
                    let parent = match RootfsInspector::connect().await {
                        Ok(parent) => parent,
                        Err(error) => {
                            session.settle()?;
                            return Err(error.into());
                        }
                    };
                    let recovered = previous.is_some();
                    let mut state = match previous {
                        Some(state) => state,
                        None => parent.reserve(expected)?,
                    };
                    let disk = if recovered {
                        None
                    } else {
                        Some(session.inspection_input()?)
                    };
                    let outcome = {
                        let mut save = |value: &goldenhoop_images::rootfs::InspectionState| {
                            session
                                .save_inspection_job(value)
                                .map_err(|error| std::io::Error::other(error.to_string()))
                        };
                        if let Some(disk) = disk {
                            parent.run(&mut state, disk, &mut save).await
                        } else {
                            parent.reconcile(&mut state, &mut save).await
                        }
                    };
                    if state.phase == InspectionPhase::Collected {
                        session.settle()?;
                        if state.ready_result().is_ok() {
                            session.confirm_parent_inspection()?;
                        }
                    }
                    outcome.map_err(|error| error.into())
                })
            });
            self.inner
                .capture_tasks
                .lock()
                .map_err(|_| invalid("capture task registry poisoned"))?
                .push(task);
            Ok(accepted)
        }
        .await;
        result.map_err(|error| {
            error
                .downcast_ref::<ApiError>()
                .cloned()
                .unwrap_or_else(|| unavailable(error))
        })
    }
    pub(in crate::lifecycle) async fn rootfs_capture(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        let result:Result<serde_json::Value>=async {
            if capture.is_nil() {return Err(ApiError::new(ErrorCode::InvalidRequest,"rootfs capture ID is nil").into());}
            let store=self.inner.cfg.rootfs_store()?;
            let before=self.for_handle(handle)?;
            if before.volume_boot.is_some() {return Err(ApiError::new(ErrorCode::UnsupportedCapability,"native data-volume VM requires coordinated data and rootfs capture").into());}
            if let Some(refusal)=store.refusal_for(&source_identity(&before,capture))? {
                if before.rootfs_hold==Some(capture) { return Err(invalid("rootfs unused-ID closure contradicts its original source hold").into()); }
                return Ok(refusal);
            }
            let original=store.intent(capture)?;
            if let Some(intent)=&original {
                bound(intent,&before)?;
                let status=store.inspect(capture)?;
                if matches!(status["phase"].as_str(),Some("ready"|"collected")) || status["source_resumed"]==true && status["producer_settled"]==true && before.rootfs_hold!=Some(capture) {return Ok(source_status(status,&before,capture));}
            }
            let guard=match self.vm_lock(handle.sandbox_id).await.try_lock_owned() {
                Ok(guard)=>guard,
                Err(_) if original.is_some()=>return store.inspect(capture).map(|v|source_status(v,&before,capture)),
                Err(_)=>return Err(ApiError::new(ErrorCode::BackendUnavailable,"original source operation is busy; reconcile its intent").into()),
            };
            let record=self.for_handle(handle)?;
            if record.capture_hold.is_some() || record.rootfs_hold.is_some_and(|id|id!=capture) {return Err(ApiError::new(ErrorCode::InvalidState,"source is fenced by another capture kind or operation").into());}
            let machine=Machine::recover(&self.inner.cfg,record.clone())?;
            let input=record.artifacts.clone();
            let origin=self.inner.cfg.rootfs_source_origin(&record)?;
            let policy=self.inner.cfg.rootfs_capture_policy(&origin)?;
            let permit=self.inner.capture_slot.clone().try_acquire_owned().map_err(|_|ApiError::new(ErrorCode::QuotaExceeded,"native capture worker is reserved"))?;
            let mut session=if let Some(intent)=&original {bound(intent,&record)?;store.resume(intent)?} else {
                self.live_agent(&record).await?;
                machine.reserve_rootfs(&input,capture,&policy,&store,origin).await?
            };
            // A stored recovery receipt closes all guest/VMM effects. Finish a
            // lost final acknowledgement without taking a new source hold.
            if session.source_resumed() && record.rootfs_hold.is_none() {
                session.settle()?;drop(session);return store.inspect(capture).map(|v|source_status(v,&record,capture));
            }
            let accepted=store.inspect(capture)?;
            let actor=self.clone();let recovered=original.is_some();let source_handle=handle.clone();
            let task=tokio::task::spawn_blocking(move || {
                let _source_guard=guard;let _permit=permit;
                let runtime=match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                    Ok(runtime)=>runtime,Err(error)=>{session.fail(&error.to_string())?;return Err(error.into());}
                };
                let outcome=runtime.block_on(async {
                    if let Err(error)=actor.supervisor_call(&record,SupervisorOperation::RootfsHold {capture}).await {session.fail(&error.to_string())?;return Err(error);}
                    if recovered {
                        if session.manifest().is_none() {session.fail("original producer stopped before a captured disk was acknowledged; source recovery only")?;}
                    } else if let Err(error)=machine.capture_rootfs(&input,&mut session).await {session.fail(&error.to_string())?;}
                    // Captured/Failed is durable before any VMM resume or thaw.
                    machine.recover_rootfs_source(&input,&mut session).await?;
                    let current=actor.for_handle(&source_handle)?;
                    if actor.supervisor_call(&current,SupervisorOperation::RootfsRelease {capture}).await?!=ObservedState::Running {return Err(invalid("rootfs recovered source release is unconfirmed").into());}
                    session.settle()?;
                    Ok(())
                });
                if let Err(error)=&outcome
                    && let Err(record_error)=session.settle() {
                    return Err(invalid(format!("{error}; producer I/O settlement is unconfirmed: {record_error}")).into());
                }
                outcome
            });
            self.inner.capture_tasks.lock().map_err(|_|invalid("capture task registry poisoned"))?.push(task);
            Ok(source_status(accepted,&self.for_handle(handle)?,capture))
        }.await;
        result.map_err(|e| {
            e.downcast_ref::<ApiError>()
                .cloned()
                .unwrap_or_else(|| unavailable(e))
        })
    }
    /// A previous dispatch is recovered only when its original reservation
    /// exists. Otherwise seal the unused ID while holding the original VM lock.
    pub(in crate::lifecycle) async fn rootfs_reconcile(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        let result: Result<serde_json::Value> = async {
            if capture.is_nil() {
                return Err(ApiError::new(ErrorCode::InvalidRequest,"rootfs capture ID is nil").into());
            }
            let store=self.inner.cfg.rootfs_store()?;
            let before=self.for_handle(handle)?;
            let original=store.intent(capture)?;
            if let Some(intent)=&original { bound(intent,&before)?; }
            let guard=match self.vm_lock(handle.sandbox_id).await.try_lock_owned() {
                Ok(guard)=>guard,
                Err(_) if original.is_some()=>return store.inspect(capture).map(|v|source_status(v,&before,capture)),
                Err(_)=>return Err(ApiError::new(ErrorCode::BackendUnavailable,"original rootfs source operation is busy; reconcile later").into()),
            };
            let record=self.for_handle(handle)?;
            if let Some(intent)=store.intent(capture)? {
                bound(&intent,&record)?;
                drop(guard);
                return self.rootfs_capture(handle,capture).await.map_err(Into::into);
            }
            if record.rootfs_hold==Some(capture) {
                return Err(ApiError::new(ErrorCode::InvalidState,"original rootfs hold has no acknowledged reservation; release remains unconfirmed").into());
            }
            let source=source_identity(&record,capture);
            tokio::task::spawn_blocking(move || {
                let _guard=guard;
                store.close_unstarted(source)?.ok_or_else(|| invalid("rootfs reservation appeared before unused-ID closure").into())
            }).await?
        }.await;
        result.map_err(|e| {
            e.downcast_ref::<ApiError>()
                .cloned()
                .unwrap_or_else(|| unavailable(e))
        })
    }
    pub(in crate::lifecycle) async fn rootfs_read(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
        collect: bool,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        let result: Result<serde_json::Value> = async {
            if capture.is_nil() {
                return Err(
                    ApiError::new(ErrorCode::InvalidRequest, "rootfs capture ID is nil").into(),
                );
            }
            let store = self.inner.cfg.rootfs_store()?;
            let record = self.for_handle(handle)?;
            if let Some(refusal) = store.refusal_for(&source_identity(&record, capture))? {
                if record.rootfs_hold == Some(capture) {
                    return Err(invalid(
                        "rootfs unused-ID closure contradicts its original source hold",
                    )
                    .into());
                }
                return Ok(refusal);
            }
            if collect && record.rootfs_hold == Some(capture) && record.phase != "collected" {
                return Err(ApiError::new(
                    ErrorCode::InvalidState,
                    "original rootfs source release remains unconfirmed",
                )
                .into());
            }
            let intent = match store.intent(capture)? {
                Some(intent) => intent,
                None if collect => {
                    return self
                        .rootfs_reconcile(handle, capture)
                        .await
                        .map_err(Into::into);
                }
                None => {
                    return Err(
                        ApiError::new(ErrorCode::NotFound, "rootfs capture not found").into(),
                    );
                }
            };
            bound(&intent, &record)?;
            tokio::task::spawn_blocking(move || {
                let value = if collect {
                    let proof = store.collect(capture)?;
                    let mut value = store.inspect(capture)?;
                    for (key, field) in proof
                        .as_object()
                        .ok_or_else(|| invalid("rootfs collection proof is not an object"))?
                    {
                        value[key] = field.clone();
                    }
                    Ok(value)
                } else {
                    store.inspect(capture)
                }?;
                Ok(source_status(value, &record, capture))
            })
            .await?
        }
        .await;
        result.map_err(|e| {
            e.downcast_ref::<ApiError>()
                .cloned()
                .unwrap_or_else(|| unavailable(e))
        })
    }
}
