//! Real worker and SQLite; native replies are synthetic.
use super::*;
use goldenhoop_protocol::{MIN_MANAGED_VOLUME_BYTES, VolumeMount};
pub(super) use goldenhoop_runtime::volume_snapshots::{
    VolumeCaptureAction, VolumeCaptureBinding, VolumeCaptureObservation, VolumeCaptureRequest,
    VolumeRestoreAction, VolumeRestoreBinding, VolumeRestoreObservation, VolumeRestoreSource,
    VolumeSnapshotReference,
};
use goldenhoop_runtime::{
    volume_snapshots::{
        VolumeCaptureArtifact, VolumeCaptureReady, VolumeCaptureRefusalReceipt,
        VolumeCaptureRuntime, VolumeCaptureState, VolumeRestoreImported,
        VolumeRestoreRefusalReceipt,
    },
    volumes::{
        ManagedVolumeAttachment, ManagedVolumeAttachmentObservation, ManagedVolumeProvisioned,
        ManagedVolumeSpec,
    },
};
use goldenhoop_store::ManagedVolumeQuota;
use std::collections::VecDeque;

#[derive(Clone, Copy)]
enum Reply {
    Lost,
    Missing,
    Foreign,
    Ready,
    Failed(bool),
    Refused,
    Collected,
}

#[derive(Clone, Copy)]
enum RestoreReply {
    Lost,
    Missing,
    Foreign,
    Refused,
    Imported,
}

pub(super) struct Fixture {
    store: Uuid,
    binds: AtomicUsize,
    replies: std::sync::Mutex<VecDeque<Reply>>,
    calls: std::sync::Mutex<Vec<(VolumeCaptureAction, VolumeCaptureBinding)>>,
    restore_store: Uuid,
    restore_replies: std::sync::Mutex<VecDeque<RestoreReply>>,
    restore_calls: std::sync::Mutex<Vec<(VolumeRestoreAction, VolumeRestoreBinding)>>,
    pub(super) boots: AtomicUsize,
    pub(super) initial_boot: std::sync::Mutex<Option<InitialBootFixture>>,
}

pub(super) struct InitialBootFixture {
    pub request: serde_json::Value,
    pub attachments: Vec<ManagedVolumeAttachment>,
    pub closed: Option<InitialBootClosure>,
}

impl Default for Fixture {
    fn default() -> Self {
        Self {
            store: Uuid::new_v4(),
            binds: AtomicUsize::new(0),
            replies: Default::default(),
            calls: Default::default(),
            restore_store: Uuid::new_v4(),
            restore_replies: Default::default(),
            restore_calls: Default::default(),
            boots: AtomicUsize::new(0),
            initial_boot: Default::default(),
        }
    }
}

impl Fixture {
    pub(super) fn bind_restore(
        &self,
        capture: &VolumeCaptureBinding,
        reference: &VolumeSnapshotReference,
    ) -> VolumeRestoreSource {
        VolumeRestoreSource {
            capture: capture.clone(),
            reference: reference.clone(),
            destination: self.restore_store,
        }
    }
    pub(super) fn restore(
        &self,
        binding: &VolumeRestoreBinding,
        action: VolumeRestoreAction,
    ) -> Result<VolumeRestoreObservation, ApiError> {
        self.restore_calls
            .lock()
            .unwrap()
            .push((action, binding.clone()));
        Ok(
            match self
                .restore_replies
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected restore action")
            {
                RestoreReply::Lost => return Err(failure()),
                RestoreReply::Missing => {
                    return Err(ApiError::new(
                        ErrorCode::NotFound,
                        "mock missing restore claim",
                    ));
                }
                RestoreReply::Foreign => {
                    let mut other = binding.clone();
                    other.source.destination = Uuid::new_v4();
                    VolumeRestoreObservation::Refused(VolumeRestoreRefusalReceipt::for_binding(
                        &other,
                    )?)
                }
                RestoreReply::Refused => VolumeRestoreObservation::Refused(
                    VolumeRestoreRefusalReceipt::for_binding(binding)?,
                ),
                RestoreReply::Imported => {
                    let volumes = binding
                        .slots
                        .iter()
                        .map(|slot| {
                            ManagedVolumeProvisioned::from_provider(
                                &slot.volume,
                                serde_json::json!({"synthetic_reference": slot.volume.generation}),
                            )
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    VolumeRestoreObservation::Imported(VolumeRestoreImported::from_provider(
                        binding, volumes,
                    )?)
                }
            },
        )
    }
    pub(super) fn bind(&self, request: &VolumeCaptureRequest) -> VolumeCaptureBinding {
        self.binds.fetch_add(1, Ordering::SeqCst);
        VolumeCaptureBinding {
            request: request.clone(),
            store: self.store,
        }
    }

    pub(super) fn reply(
        &self,
        binding: &VolumeCaptureBinding,
        action: VolumeCaptureAction,
    ) -> Result<VolumeCaptureObservation, ApiError> {
        self.calls.lock().unwrap().push((action, binding.clone()));
        let reply = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected native action");
        let state = match reply {
            Reply::Lost => return Err(failure()),
            Reply::Missing => {
                return Err(ApiError::new(
                    ErrorCode::NotFound,
                    "synthetic missing reservation",
                ));
            }
            Reply::Foreign => {
                let mut other = binding.clone();
                other.store = Uuid::new_v4();
                return VolumeCaptureObservation::from_provider(
                    &other,
                    VolumeCaptureState::Collected,
                );
            }
            Reply::Ready => {
                let request = &binding.request;
                VolumeCaptureState::Ready(VolumeCaptureReady::from_provider(
                    binding,
                    VolumeSnapshotReference {
                        installation: request.installation,
                        capture: request.capture,
                        manifest_sha256: "f".repeat(64),
                    },
                    request
                        .attachments
                        .iter()
                        .map(|item| VolumeCaptureArtifact {
                            attachment: item.attachment,
                            id: Uuid::new_v4(),
                            sha256: "a".repeat(64),
                            size_bytes: item.volume.spec.capacity_bytes,
                        })
                        .collect(),
                    VolumeCaptureRuntime {
                        architecture: "x86_64".into(),
                        version: "synthetic".into(),
                    },
                )?)
            }
            Reply::Refused => {
                VolumeCaptureState::Refused(VolumeCaptureRefusalReceipt::for_binding(binding)?)
            }
            Reply::Failed(source_released) => VolumeCaptureState::Failed { source_released },
            Reply::Collected => VolumeCaptureState::Collected,
        };
        VolumeCaptureObservation::from_provider(binding, state)
    }
}

#[tokio::test]
async fn volume_restore_worker_restarts_without_reimporting_and_gates_new_mounts_until_boot() {
    use VolumeRestoreAction::*;
    use goldenhoop_store::VolumeRestorationPhase as Phase;
    checked(|original, backend, path| async move {
        let source = volume_source(&original).await;
        *backend.volumes.replies.lock().unwrap() = [Reply::Ready].into();
        let snapshot = original
            .admit_snapshot(source, &intent(), "capture-restore")
            .await
            .unwrap()
            .snapshot
            .id;
        step(&original, snapshot).await.unwrap();
        let request = RestoreSnapshot {
            target: CreateSandbox::new(profile().id, "different-image"),
        };
        let a = original
            .admit_restoration(snapshot, &request, "unstarted")
            .await
            .unwrap();
        let b = original
            .admit_restoration(snapshot, &request, "imported")
            .await
            .unwrap();
        assert!(a.volumes.is_empty() && b.volumes.is_empty());
        let a = a.sandbox.id;
        let b = b.sandbox.id;
        *backend.volumes.restore_replies.lock().unwrap() = [
            RestoreReply::Lost,
            RestoreReply::Missing,
            RestoreReply::Foreign,
            RestoreReply::Refused,
            RestoreReply::Lost,
            RestoreReply::Imported,
        ]
        .into();
        assert!(original.reconcile(a).await.is_err());
        let left = original
            .store
            .volume_restoration(a)
            .await
            .unwrap()
            .unwrap()
            .binding;
        original.store.close().await;
        let resumed = worker(
            Store::open(&path).await.unwrap(),
            backend.clone(),
            original.artifacts.clone(),
        );
        let result = AssertUnwindSafe(async {
            for code in [ErrorCode::NotFound, ErrorCode::Conflict] {
                let err = resumed.reconcile(a).await.unwrap_err();
                assert_eq!(err.code, code);
                resumed.record_error(a, &err).await.unwrap();
                assert_eq!(
                    resumed
                        .store
                        .volume_restoration(a)
                        .await
                        .unwrap()
                        .unwrap()
                        .phase,
                    Phase::Importing
                );
                assert!(
                    resumed
                        .store
                        .delete_snapshot(snapshot, "delete")
                        .await
                        .is_err()
                );
            }
            assert_eq!(backend.volumes.boots.load(Ordering::SeqCst), 0);
            resumed.reconcile(a).await.unwrap();
            resumed.reconcile(a).await.unwrap();
            let closed = resumed.store.restored(a).await.unwrap();
            assert_eq!(closed.sandbox.cleanup, CleanupState::Complete);
            assert_eq!(closed.operation.state, OperationState::Failed);
            assert!(closed.volumes.is_empty());
            assert!(resumed.reconcile(b).await.is_err());
            let right = resumed
                .store
                .volume_restoration(b)
                .await
                .unwrap()
                .unwrap()
                .binding;
            resumed.reconcile(b).await.unwrap();
            let materialized = resumed.store.restored(b).await.unwrap();
            assert_eq!(materialized.operation.state, OperationState::Running);
            assert!(materialized.volumes.is_empty());
            assert_eq!(backend.volumes.boots.load(Ordering::SeqCst), 0);
            resumed.reconcile(b).await.unwrap();
            let ready = resumed.store.restored(b).await.unwrap();
            assert_eq!(ready.operation.state, OperationState::Succeeded);
            assert_eq!(ready.sandbox.state, SandboxState::Running);
            assert_eq!(ready.volumes.len(), 1);
            assert_eq!(ready.volumes[0].volume_id, right.slots[0].volume.volume);
            assert_eq!(
                *backend.volumes.restore_calls.lock().unwrap(),
                [
                    (Start, left.clone()),
                    (Reconcile, left.clone()),
                    (Reconcile, left.clone()),
                    (Reconcile, left),
                    (Start, right.clone()),
                    (Reconcile, right)
                ],
            );
            assert_eq!(backend.volumes.boots.load(Ordering::SeqCst), 1);
            assert_ne!(ready.sandbox.id, source);
            assert_eq!(backend.removals.load(Ordering::SeqCst), 0);
            assert!(
                resumed
                    .store
                    .delete_snapshot(snapshot, "delete")
                    .await
                    .is_ok()
            );
        })
        .catch_unwind()
        .await;
        resumed.store.close().await;
        if let Err(err) = result {
            std::panic::resume_unwind(err);
        }
    })
    .await;
}

async fn pending_volume_boot(worker: &Worker) -> (SandboxCreated, CreateSandbox) {
    let profile = profile();
    let volume = worker
        .store
        .create_managed_volume(
            &ManagedVolumeSpec {
                profile: profile.id.clone(),
                capacity_bytes: MIN_MANAGED_VOLUME_BYTES,
            },
            ManagedVolumeQuota {
                count: 1,
                capacity_bytes: MIN_MANAGED_VOLUME_BYTES,
            },
            "original-volume",
        )
        .await
        .unwrap();
    let store = &worker.store;
    let volume_id = volume.request.volume;
    store
        .begin_managed_volume_creation(volume_id)
        .await
        .unwrap()
        .unwrap();
    let data = serde_json::json!({"synthetic_backing":volume.request.generation});
    store
        .managed_volume_ready(
            volume_id,
            &ManagedVolumeProvisioned::from_provider(&volume.request, data).unwrap(),
        )
        .await
        .unwrap();
    let mut request = CreateSandbox::new(&profile.id, "synthetic-image");
    request.volumes.push(VolumeMount {
        volume_id,
        mount_name: "data".into(),
        read_only: false,
    });
    let created = store
        .create_sandbox(&profile, &request, "volume-source")
        .await
        .unwrap();
    (created, request)
}

async fn volume_source(worker: &Worker) -> Uuid {
    let (created, request) = pending_volume_boot(worker).await;
    let id = created.sandbox.id;
    let store = &worker.store;
    let attachments = store.begin_sandbox_volume_boot(id).await.unwrap();
    let mut stored = store.sandbox(id).await.unwrap();
    stored.sandbox.state = SandboxState::Starting;
    store.observe(stored.clone()).await.unwrap();
    let mounted = attachments
        .iter()
        .map(|item| {
            ManagedVolumeAttachmentObservation::from_provider(
                item,
                false,
                serde_json::json!({"synthetic_mount":item.attachment}),
            )
            .unwrap()
        })
        .collect::<Vec<_>>();
    store
        .acknowledge_sandbox_volume_boot(id, &request, &mounted)
        .await
        .unwrap();
    stored.sandbox.state = SandboxState::Running;
    stored.handle = Some(RuntimeHandle {
        sandbox_id: id,
        profile: created.sandbox.profile,
        backend_ref: format!("synthetic-volume-source-{}", Uuid::new_v4()),
    });
    store.observe(stored).await.unwrap();
    id
}

#[tokio::test]
async fn closed_initial_boot_settles_original_create_only_after_lease_collection() {
    checked(|original, backend, path| async move {
        let (created, request) = pending_volume_boot(&original).await;
        let id = created.sandbox.id;
        let operation = created.operation.id;
        let attachments = original.store.begin_sandbox_volume_boot(id).await.unwrap();
        *backend.volumes.initial_boot.lock().unwrap() = Some(InitialBootFixture {
            request: serde_json::to_value(request).unwrap(),
            attachments: attachments.clone(),
            closed: None,
        });
        let error = original.reconcile(id).await.unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidState);
        original.record_error(id, &error).await.unwrap();
        assert_eq!(
            original.store.operation(operation).await.unwrap().state,
            OperationState::Running
        );
        assert_eq!(
            original.store.sandbox(id).await.unwrap().sandbox.state,
            SandboxState::Unknown
        );
        assert_eq!(backend.volumes.boots.load(Ordering::SeqCst), 1);
        assert_eq!(backend.removals.load(Ordering::SeqCst), 0);

        original.store.close().await;
        let resumed = worker(
            Store::open(&path).await.unwrap(),
            backend.clone(),
            original.artifacts.clone(),
        );
        let result = AssertUnwindSafe(async {
            let mut closed = InitialBootClosure {
                handle: RuntimeHandle {
                    sandbox_id: Uuid::new_v4(),
                    profile: created.sandbox.profile,
                    backend_ref: "synthetic-original-failed-generation".into(),
                },
                ever_ready: false,
            };
            backend
                .volumes
                .initial_boot
                .lock()
                .unwrap()
                .as_mut()
                .unwrap()
                .closed = Some(closed.clone());
            assert_eq!(
                resumed.reconcile(id).await.unwrap_err().code,
                ErrorCode::Conflict
            );
            assert_eq!(backend.removals.load(Ordering::SeqCst), 0);

            closed.handle.sandbox_id = id;
            backend
                .volumes
                .initial_boot
                .lock()
                .unwrap()
                .as_mut()
                .unwrap()
                .closed = Some(closed);
            backend.collect_fails.store(true, Ordering::SeqCst);
            let error = resumed.reconcile(id).await.unwrap_err();
            resumed.record_error(id, &error).await.unwrap();
            let pending = resumed.store.sandbox(id).await.unwrap();
            assert_eq!(pending.sandbox.state, SandboxState::Failed);
            assert_eq!(pending.sandbox.cleanup, CleanupState::Unknown);
            assert!(!pending.ever_running);
            assert_eq!(
                resumed.store.operation(operation).await.unwrap().state,
                OperationState::Running
            );
            let lease = resumed
                .store
                .sandbox_volume_attachments(id)
                .await
                .unwrap()
                .pop()
                .unwrap();
            assert_eq!(lease.request, attachments[0]);
            assert!(lease.closing && !lease.closed);

            backend.collect_fails.store(false, Ordering::SeqCst);
            resumed.reconcile(id).await.unwrap();
            let settled = resumed.store.operation(operation).await.unwrap();
            let sandbox = resumed.store.sandbox(id).await.unwrap();
            assert_eq!(settled.state, OperationState::Failed);
            assert_eq!(
                settled.error.unwrap().message,
                "original runtime stopped before acknowledging guest readiness"
            );
            assert_eq!(sandbox.sandbox.cleanup, CleanupState::Complete);
            assert!(sandbox.handle.is_none() && !sandbox.ever_running);
            assert!(resumed.store.sandbox_volume_attachments(id).await.unwrap()[0].closed);
            assert_eq!(backend.volumes.boots.load(Ordering::SeqCst), 1);
        })
        .catch_unwind()
        .await;
        resumed.store.close().await;
        if let Err(error) = result {
            std::panic::resume_unwind(error);
        }
    })
    .await;
}

fn intent() -> CreateSnapshot {
    CreateSnapshot {
        kind: SnapshotKind::Volumes,
    }
}

#[tokio::test]
async fn lost_volume_start_reopens_exact_binding_and_only_verified_contents_settle_capture_and_delete()
 {
    use VolumeCaptureAction::*;
    checked(|original, backend, path| async move {
        let source = volume_source(&original).await;
        let id = original
            .admit_snapshot(source, &intent(), "capture")
            .await
            .unwrap()
            .snapshot
            .id;
        *backend.volumes.replies.lock().unwrap() = [
            Reply::Lost,
            Reply::Missing,
            Reply::Foreign,
            Reply::Ready,
            Reply::Lost,
            Reply::Collected,
        ]
        .into();
        assert!(step(&original, id).await.is_err());
        let binding = original.store.volume_capture_binding(id).await.unwrap();
        assert_eq!(binding.store, backend.volumes.store);
        assert!(original.store.snapshot_source_fenced(source).await.unwrap());
        original.store.close().await;
        let worker = worker(
            Store::open(&path).await.unwrap(),
            backend.clone(),
            original.artifacts.clone(),
        );
        let outcome = AssertUnwindSafe(async {
            assert_eq!(
                step(&worker, id).await.unwrap_err().code,
                ErrorCode::NotFound
            );
            assert_eq!(
                step(&worker, id).await.unwrap_err().code,
                ErrorCode::Conflict
            );
            assert_eq!(
                worker.store.snapshot(id).await.unwrap().snapshot.state,
                SnapshotState::Unknown
            );
            assert!(worker.store.snapshot_source_fenced(source).await.unwrap());
            step(&worker, id).await.unwrap();
            let ready = worker.store.snapshot_created(id).await.unwrap();
            assert_eq!(ready.snapshot.state, SnapshotState::Ready);
            assert_eq!(ready.operation.state, OperationState::Succeeded);
            assert_eq!(
                ready.snapshot.manifest.as_ref().unwrap().objects,
                BTreeMap::from([("volume:data".into(), format!("sha256:{}", "a".repeat(64)))])
            );
            assert!(
                !serde_json::to_string(&ready)
                    .unwrap()
                    .contains(&binding.store.to_string())
            );
            worker
                .store
                .require_snapshot_dispatch(source)
                .await
                .unwrap();
            let deletion = worker.store.delete_snapshot(id, "delete").await.unwrap();
            assert!(step(&worker, id).await.is_err());
            let unknown = worker.store.snapshot(id).await.unwrap();
            assert_eq!(unknown.snapshot.state, SnapshotState::Collecting);
            assert_eq!(unknown.snapshot.cleanup, CleanupState::Unknown);
            assert!(unknown.runtime_reference.is_some());
            step(&worker, id).await.unwrap();
            let collected = worker.store.snapshot(id).await.unwrap();
            assert_eq!(collected.snapshot.state, SnapshotState::Collected);
            assert_eq!(collected.snapshot.cleanup, CleanupState::Complete);
            assert!(collected.runtime_reference.is_none());
            assert_eq!(
                worker.store.operation(deletion.id).await.unwrap().state,
                OperationState::Succeeded
            );
            assert_eq!(
                worker.store.sandbox(source).await.unwrap().sandbox.state,
                SandboxState::Running
            );
            assert_eq!(backend.removals.load(Ordering::SeqCst), 0);
            assert_eq!(backend.volumes.binds.load(Ordering::SeqCst), 1);
            let actions = backend.volumes.calls.lock().unwrap();
            assert_eq!(
                *actions,
                [Start, Reconcile, Reconcile, Reconcile, Collect, Collect]
                    .map(|action| (action, binding.clone())),
            );
        })
        .catch_unwind()
        .await;
        worker.store.close().await;
        if let Err(error) = outcome {
            std::panic::resume_unwind(error);
        }
    })
    .await;
}

#[tokio::test]
async fn failed_volume_capture_requires_separate_release_and_collection_and_unused_close_is_final()
{
    checked(|worker, backend, _| async move {
        let source = volume_source(&worker).await;
        let id = worker
            .admit_snapshot(source, &intent(), "failed")
            .await
            .unwrap()
            .snapshot
            .id;
        *backend.volumes.replies.lock().unwrap() = [
            Reply::Failed(false),
            Reply::Failed(true),
            Reply::Collected,
            Reply::Lost,
            Reply::Refused,
        ]
        .into();
        step(&worker, id).await.unwrap();
        let failed = worker.store.snapshot(id).await.unwrap();
        assert_eq!(failed.snapshot.state, SnapshotState::Failed);
        assert_eq!(failed.snapshot.cleanup, CleanupState::Pending);
        assert!(failed.source_fenced);
        step(&worker, id).await.unwrap();
        let released = worker.store.snapshot(id).await.unwrap();
        assert_eq!(released.snapshot.cleanup, CleanupState::Pending);
        assert!(!released.source_fenced);
        step(&worker, id).await.unwrap();
        assert_eq!(
            worker.store.snapshot(id).await.unwrap().snapshot.cleanup,
            CleanupState::Complete
        );
        let unused = worker
            .admit_snapshot(source, &intent(), "unused")
            .await
            .unwrap()
            .snapshot
            .id;
        assert!(step(&worker, unused).await.is_err());
        step(&worker, unused).await.unwrap();
        assert!(
            worker
                .store
                .snapshot(unused)
                .await
                .unwrap()
                .capture_refusal
                .is_some()
        );
        let deleted = worker
            .store
            .delete_snapshot(unused, "forget")
            .await
            .unwrap();
        assert_eq!(deleted.state, OperationState::Succeeded);
        step(&worker, unused).await.unwrap();
        worker
            .store
            .require_snapshot_dispatch(source)
            .await
            .unwrap();
        assert_eq!(backend.removals.load(Ordering::SeqCst), 0);
        assert_eq!(
            backend
                .volumes
                .calls
                .lock()
                .unwrap()
                .iter()
                .map(|(action, _)| *action)
                .collect::<Vec<_>>(),
            [
                VolumeCaptureAction::Start,
                VolumeCaptureAction::Reconcile,
                VolumeCaptureAction::Collect,
                VolumeCaptureAction::Start,
                VolumeCaptureAction::Reconcile
            ]
        );
    })
    .await;
}
