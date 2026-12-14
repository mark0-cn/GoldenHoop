//! Relational volume fencing and migration. Synthetic provider ACKs establish
//! no mounted disk or native cleanup proof.
use super::*;
use futures_util::FutureExt;
use std::{collections::BTreeSet, future::Future, panic::AssertUnwindSafe, path::PathBuf};
mod restoration;

fn spec() -> ManagedVolumeSpec {
    ManagedVolumeSpec {
        profile: "volume-store-fixture".into(),
        capacity_bytes: 4 * 1024 * 1024,
    }
}
fn quota(count: u32) -> ManagedVolumeQuota {
    ManagedVolumeQuota {
        count,
        capacity_bytes: u64::from(count) * spec().capacity_bytes,
    }
}
async fn checked<F, Fut>(test: F)
where
    F: FnOnce(Store, PathBuf) -> Fut,
    Fut: Future<Output = ()>,
{
    let directory = tempfile::Builder::new()
        .prefix("gh-volume-store-")
        .tempdir()
        .unwrap();
    let path = directory.path().join("control.db");
    let store = Store::open(&path).await.unwrap();
    let result = AssertUnwindSafe(test(store.clone(), path))
        .catch_unwind()
        .await;
    store.close().await;
    let root = directory.path().to_owned();
    directory.close().unwrap();
    assert!(!root.exists());
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}
fn profile() -> RuntimeProfile {
    RuntimeProfile {
        id: spec().profile,
        placement: Placement::Local,
        isolation: Isolation::Firecracker,
        availability: Availability::Available,
        capabilities: BTreeSet::from([
            Capability::Commands,
            Capability::Files,
            Capability::Pause,
            Capability::NetworkIsolation,
            Capability::ManagedVolumes,
        ]),
        code_languages: Default::default(),
        max_resources: ResourceLimits {
            cpu_millis: 4000,
            memory_bytes: 4 * 1024 * 1024 * 1024,
            pids: 1024,
        },
        max_ttl_seconds: 3600,
        reason: None,
    }
}
async fn target(store: &Store) -> Uuid {
    let profile = profile();
    store
        .create_sandbox(
            &profile,
            &CreateSandbox::new(&profile.id, "synthetic-volume-image"),
            &Uuid::new_v4().to_string(),
        )
        .await
        .unwrap()
        .sandbox
        .id
}
fn backing(value: &StoredManagedVolume) -> ManagedVolumeProvisioned {
    ManagedVolumeProvisioned::from_provider(
        &value.request,
        serde_json::json!({"synthetic_backing":value.request.generation}),
    )
    .unwrap()
}
fn closure(value: &StoredManagedVolume) -> ManagedVolumeCollected {
    ManagedVolumeCollected::from_provider(
        &value.request,
        serde_json::json!({"synthetic_absence":value.request.generation}),
    )
    .unwrap()
}
fn attachment_observation(
    value: &StoredVolumeAttachment,
    closed: bool,
) -> ManagedVolumeAttachmentObservation {
    ManagedVolumeAttachmentObservation::from_provider(
        &value.request,
        closed,
        serde_json::json!({"synthetic_attachment":value.request.attachment,"closed":closed}),
    )
    .unwrap()
}
async fn ready(store: &Store, key: &str) -> StoredManagedVolume {
    let value = store
        .create_managed_volume(&spec(), quota(8), key)
        .await
        .unwrap();
    store
        .begin_managed_volume_creation(value.request.volume)
        .await
        .unwrap()
        .unwrap();
    store
        .managed_volume_ready(value.request.volume, &backing(&value))
        .await
        .unwrap();
    store.managed_volume(value.request.volume).await.unwrap()
}

#[cfg(feature = "postgres")]
#[tokio::test]
#[ignore = "requires a fresh disposable PostgreSQL database owned by a non-superuser"]
async fn postgres_volume_mount_admission_reserves_original_target_and_name() {
    let url = std::env::var("GOLDENHOOP_TEST_CONTROL_POSTGRES_VOLUMES_URL").unwrap();
    let inspection = sqlx::PgPool::connect(&url).await.unwrap();
    assert!(
        sqlx::query_scalar::<_, bool>(
            "SELECT NOT rolsuper AND pg_catalog.to_regnamespace('goldenhoop_control') IS NULL
         FROM pg_catalog.pg_roles WHERE rolname=current_user",
        )
        .fetch_one(&inspection)
        .await
        .unwrap()
    );
    inspection.close().await;

    let store = Store::open_postgres(&url).await.unwrap();
    let first = ready(&store, "first-volume").await.request.volume;
    let second = ready(&store, "second-volume").await.request.volume;
    let profile = profile();
    let mut request = CreateSandbox::new(&profile.id, "synthetic-volume-image");
    request.volumes.push(VolumeMount {
        volume_id: first,
        mount_name: "data".into(),
        read_only: false,
    });
    let created = store
        .create_sandbox(&profile, &request, "root")
        .await
        .unwrap();
    let original = created.sandbox.id;
    assert_eq!(
        store
            .create_sandbox(&profile, &request, "root")
            .await
            .unwrap()
            .sandbox
            .id,
        original
    );
    assert_eq!(
        store
            .create_managed_volume_attachment(second, original, "data", true, "same-mount")
            .await
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    request.volumes[0].read_only = true;
    assert_eq!(
        store
            .create_sandbox(&profile, &request, "reader")
            .await
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    assert_eq!(store.list_sandboxes(None, 10).await.unwrap().items.len(), 1);
    let attachments = store.sandbox_volume_attachments(original).await.unwrap();
    let [attachment] = attachments.as_slice() else {
        panic!("only the original lease may commit")
    };
    assert_eq!(attachment.request.volume.volume, first);
    assert!(!attachment.request.read_only);
    store.close().await;
}

#[tokio::test]
async fn original_sandbox_volume_group_rolls_back_and_fences_running_and_cleanup() {
    checked(|store, _| async move {
        let first = ready(&store, "first-volume").await;
        let second = ready(&store, "second-volume").await;
        let profile = profile();
        let mut request = CreateSandbox::new(&profile.id, "synthetic-volume-image");
        request.volumes = vec![
            VolumeMount {
                volume_id: first.request.volume,
                mount_name: "write".into(),
                read_only: false,
            },
            VolumeMount {
                volume_id: Uuid::new_v4(),
                mount_name: "read".into(),
                read_only: true,
            },
        ];
        assert_eq!(
            store
                .create_sandbox(&profile, &request, "volume-root")
                .await
                .unwrap_err()
                .code,
            ErrorCode::NotFound
        );
        assert!(
            store
                .list_sandboxes(None, 100)
                .await
                .unwrap()
                .items
                .is_empty()
        );
        assert!(
            store
                .outstanding_volume_attachments()
                .await
                .unwrap()
                .is_empty()
        );
        request.volumes[1].volume_id = second.request.volume;

        let created = store
            .create_sandbox(&profile, &request, "volume-root")
            .await
            .unwrap();
        let id = created.sandbox.id;
        assert_eq!(
            store
                .create_sandbox(&profile, &request, "volume-root")
                .await
                .unwrap()
                .sandbox
                .id,
            id
        );
        assert_eq!(
            store
                .create_sandbox(&profile, &request, "conflicting-writer")
                .await
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
        assert_eq!(
            store.list_sandboxes(None, 100).await.unwrap().items.len(),
            1
        );
        let plan = store.begin_sandbox_volume_boot(id).await.unwrap();
        assert_eq!(store.begin_sandbox_volume_boot(id).await.unwrap(), plan);
        assert_eq!(plan.len(), 2);
        assert_eq!(plan[0].mount_name, "read");
        let mut observed = store.sandbox(id).await.unwrap();
        observed.sandbox.state = SandboxState::Starting;
        store.observe(observed).await.unwrap();
        let mut observed = store.sandbox(id).await.unwrap();
        observed.handle = Some(RuntimeHandle {
            sandbox_id: id,
            profile: profile.id.clone(),
            backend_ref: "synthetic".into(),
        });
        observed.sandbox.state = SandboxState::Running;
        assert!(store.observe(observed.clone()).await.is_err());
        let values = store.sandbox_volume_attachments(id).await.unwrap();
        let proofs = values
            .iter()
            .map(|value| attachment_observation(value, false))
            .collect::<Vec<_>>();
        assert!(
            store
                .acknowledge_sandbox_volume_boot(id, &request, &proofs[..1])
                .await
                .is_err()
        );
        assert!(
            store
                .sandbox_volume_attachments(id)
                .await
                .unwrap()
                .iter()
                .all(|v| !v.attached)
        );
        store
            .acknowledge_sandbox_volume_boot(id, &request, &proofs)
            .await
            .unwrap();
        store.observe(observed.clone()).await.unwrap();

        store
            .delete_managed_volume(first.request.volume)
            .await
            .unwrap();
        assert_eq!(store.next_managed_volume_work(None).await.unwrap(), None);
        observed.sandbox.state = SandboxState::Failed;
        observed.sandbox.cleanup = CleanupState::Complete;
        observed.handle = None;
        assert!(store.observe(observed.clone()).await.is_err());
        assert_eq!(store.close_sandbox_volume_mounts(id).await.unwrap(), plan);
        for value in values {
            store
                .managed_volume_attachment_collected(
                    value.request.attachment,
                    &attachment_observation(&value, true),
                )
                .await
                .unwrap();
        }
        store.observe(observed).await.unwrap();
        assert_eq!(
            store.next_managed_volume_work(None).await.unwrap(),
            Some(first.request.volume)
        );
        assert_eq!(
            store
                .begin_managed_volume_collection(first.request.volume)
                .await
                .unwrap(),
            Some(first.request.clone())
        );
        store
            .managed_volume_collected(first.request.volume, &closure(&first))
            .await
            .unwrap();
        assert_eq!(
            store
                .managed_volume(first.request.volume)
                .await
                .unwrap()
                .public()
                .cleanup,
            CleanupState::Complete
        );
    })
    .await;
}

#[tokio::test]
async fn volume_capture_reopens_original_group_and_only_complete_evidence_releases_source() {
    use goldenhoop_runtime::volume_snapshots::{
        VolumeCaptureArtifact, VolumeCaptureBinding, VolumeCaptureReady,
        VolumeCaptureRefusalReceipt, VolumeCaptureRuntime, VolumeSnapshotReference,
    };

    checked(|store, path| async move {
        let write = ready(&store, "capture-writer").await;
        let read = ready(&store, "capture-reader").await;
        let mut profile = profile();
        profile.capabilities.insert(Capability::VolumeSnapshot);
        let mut sandbox = CreateSandbox::new(&profile.id, "volume-image");
        sandbox.volumes = vec![
            VolumeMount {
                volume_id: write.request.volume,
                mount_name: "z-write".into(),
                read_only: false,
            },
            VolumeMount {
                volume_id: read.request.volume,
                mount_name: "a-read".into(),
                read_only: true,
            },
        ];
        let source = store
            .create_sandbox(&profile, &sandbox, "volume-source")
            .await
            .unwrap()
            .sandbox
            .id;
        let request = CreateSnapshot {
            kind: SnapshotKind::Volumes,
        };
        assert!(
            store
                .create_snapshot(&profile, source, &request, "capture")
                .await
                .is_err()
        );
        assert!(store.snapshot_work().await.unwrap().is_empty());
        let attachments = store.begin_sandbox_volume_boot(source).await.unwrap();
        let mut observed = store.sandbox(source).await.unwrap();
        observed.sandbox.state = SandboxState::Starting;
        store.observe(observed.clone()).await.unwrap();
        let handle = RuntimeHandle {
            sandbox_id: source,
            profile: profile.id.clone(),
            backend_ref: "original-runtime".into(),
        };
        observed.handle = Some(handle.clone());
        observed.sandbox.state = SandboxState::Running;
        let leases = store.sandbox_volume_attachments(source).await.unwrap();
        let evidence = leases
            .iter()
            .map(|value| attachment_observation(value, false))
            .collect::<Vec<_>>();
        store
            .acknowledge_sandbox_volume_boot(source, &sandbox, &evidence)
            .await
            .unwrap();
        store.observe(observed.clone()).await.unwrap();

        let created = store
            .create_snapshot(&profile, source, &request, "capture")
            .await
            .unwrap();
        let id = created.snapshot.id;
        let original = store.volume_capture_request(id).await.unwrap();
        assert_eq!(&original.attachments, &attachments);
        assert_eq!(original.source, handle);
        let binding = VolumeCaptureBinding {
            request: original.clone(),
            store: Uuid::new_v4(),
        };
        let reference = VolumeSnapshotReference {
            installation: store.installation_id(),
            capture: id,
            manifest_sha256: "f".repeat(64),
        };
        let runtime = VolumeCaptureRuntime {
            architecture: "x86_64".into(),
            version: "fixture".into(),
        };
        let artifacts = original
            .attachments
            .iter()
            .enumerate()
            .map(|(index, value)| VolumeCaptureArtifact {
                attachment: value.attachment,
                id: Uuid::new_v4(),
                sha256: if index == 0 { "a" } else { "b" }.repeat(64),
                size_bytes: value.volume.spec.capacity_bytes,
            })
            .collect::<Vec<_>>();
        assert!(
            VolumeCaptureReady::from_provider(
                &binding,
                reference.clone(),
                artifacts[..1].to_vec(),
                runtime.clone(),
            )
            .is_err()
        );
        let complete = VolumeCaptureReady::from_provider(
            &binding,
            reference.clone(),
            artifacts.clone(),
            runtime.clone(),
        )
        .unwrap();
        assert!(store.volume_capture_ready(&complete).await.is_err());
        assert!(store.begin_snapshot_capture(id, &handle).await.is_err());
        assert!(store.volume_capture_binding(id).await.is_err());
        assert!(
            sqlx::query("UPDATE snapshots SET dispatched=1 WHERE id=?")
                .bind(id.to_string())
                .execute(&store.pool)
                .await
                .is_err()
        );
        let (first, second) = tokio::join!(
            store.begin_volume_capture(&binding),
            store.begin_volume_capture(&binding)
        );
        assert_ne!(
            first.unwrap().first_dispatch,
            second.unwrap().first_dispatch
        );
        assert!(
            sqlx::query("UPDATE volume_snapshot_dispatches SET store_id=? WHERE snapshot_id=?")
                .bind(Uuid::new_v4().to_string())
                .bind(id.to_string())
                .execute(&store.pool)
                .await
                .is_err()
        );
        store
            .snapshot_capture_unknown(
                id,
                &ApiError::new(ErrorCode::BackendUnavailable, "lost reply"),
            )
            .await
            .unwrap();

        let reopened = Store::open(&path).await.unwrap();
        assert_eq!(reopened.volume_capture_request(id).await.unwrap(), original);
        assert_eq!(reopened.volume_capture_binding(id).await.unwrap(), binding);
        assert!(
            !reopened
                .begin_volume_capture(&binding)
                .await
                .unwrap()
                .first_dispatch
        );
        assert!(reopened.require_snapshot_dispatch(source).await.is_err());
        let mut foreign_source = binding.clone();
        foreign_source.request.source.backend_ref = "different-runtime-generation".into();
        let mut foreign_store = binding.clone();
        foreign_store.store = Uuid::new_v4();
        for foreign in [foreign_source, foreign_store] {
            assert!(reopened.begin_volume_capture(&foreign).await.is_err());
            let wrong = VolumeCaptureReady::from_provider(
                &foreign,
                reference.clone(),
                artifacts.clone(),
                runtime.clone(),
            )
            .unwrap();
            assert!(reopened.volume_capture_ready(&wrong).await.is_err());
        }
        assert!(reopened.snapshot_source_fenced(source).await.unwrap());
        assert_eq!(
            reopened.snapshot(id).await.unwrap().snapshot.state,
            SnapshotState::Unknown
        );
        reopened.volume_capture_ready(&complete).await.unwrap();
        let published = reopened.snapshot(id).await.unwrap();
        assert_eq!(published.snapshot.state, SnapshotState::Ready);
        assert_eq!(published.snapshot.cleanup, CleanupState::Pending);
        assert!(!published.source_fenced && !published.source_collected);
        assert_eq!(
            published.snapshot.manifest.as_ref().unwrap().objects,
            std::collections::BTreeMap::from([
                (
                    "volume:a-read".into(),
                    format!("sha256:{}", artifacts[0].sha256)
                ),
                (
                    "volume:z-write".into(),
                    format!("sha256:{}", artifacts[1].sha256)
                ),
            ])
        );
        assert_eq!(
            published.runtime_reference,
            Some(serde_json::to_value(&reference).unwrap())
        );
        assert_eq!(
            reopened
                .operation(created.operation.id)
                .await
                .unwrap()
                .state,
            OperationState::Succeeded
        );
        reopened.require_snapshot_dispatch(source).await.unwrap();

        let refused = reopened
            .create_snapshot(&profile, source, &request, "unused-capture")
            .await
            .unwrap();
        let refused_binding = VolumeCaptureBinding {
            request: reopened
                .volume_capture_request(refused.snapshot.id)
                .await
                .unwrap(),
            store: binding.store,
        };
        let receipt = VolumeCaptureRefusalReceipt::for_binding(&refused_binding).unwrap();
        assert!(reopened.volume_capture_refused(&receipt).await.is_err());
        assert!(
            reopened
                .begin_volume_capture(&refused_binding)
                .await
                .unwrap()
                .first_dispatch
        );
        let lost = ApiError::new(ErrorCode::NotFound, "no reservation observed");
        reopened
            .snapshot_capture_unknown(refused.snapshot.id, &lost)
            .await
            .unwrap();
        let mut wrong_receipt = receipt.clone();
        wrong_receipt.store = Uuid::new_v4();
        assert!(
            reopened
                .volume_capture_refused(&wrong_receipt)
                .await
                .is_err()
        );
        assert!(
            reopened
                .snapshot_capture_refused(
                    refused.snapshot.id,
                    &handle,
                    &lost,
                    &serde_json::to_value(&receipt).unwrap(),
                )
                .await
                .is_err()
        );
        assert!(reopened.snapshot_source_fenced(source).await.unwrap());
        for _ in 0..2 {
            reopened.volume_capture_refused(&receipt).await.unwrap();
        }
        let closed = reopened.snapshot(refused.snapshot.id).await.unwrap();
        assert_eq!(closed.snapshot.state, SnapshotState::Failed);
        assert_eq!(closed.snapshot.cleanup, CleanupState::Complete);
        assert!(!closed.source_fenced && !closed.source_collected);
        assert!(closed.runtime_reference.is_none());
        assert_eq!(
            reopened
                .operation(refused.operation.id)
                .await
                .unwrap()
                .state,
            OperationState::Failed
        );
        reopened.require_snapshot_dispatch(source).await.unwrap();

        assert_eq!(
            reopened.close_sandbox_volume_mounts(source).await.unwrap(),
            attachments
        );
        for lease in leases {
            reopened
                .managed_volume_attachment_collected(
                    lease.request.attachment,
                    &attachment_observation(&lease, true),
                )
                .await
                .unwrap();
        }
        observed.sandbox.state = SandboxState::Failed;
        observed.sandbox.cleanup = CleanupState::Complete;
        observed.handle = None;
        reopened.observe(observed).await.unwrap();
        assert_eq!(reopened.volume_capture_request(id).await.unwrap(), original);
        assert_eq!(reopened.volume_capture_binding(id).await.unwrap(), binding);
        reopened.volume_capture_ready(&complete).await.unwrap();
        assert_eq!(
            reopened
                .create_snapshot(&profile, source, &request, "capture")
                .await
                .unwrap()
                .operation
                .id,
            created.operation.id
        );
        reopened.close().await;
    })
    .await;
}

#[tokio::test]
async fn concurrent_quota_exact_retry_unknown_and_late_ack_keep_the_original_reservation() {
    checked(|store, _| async move {
        let specification = spec();
        let (left, right) = tokio::join!(
            store.create_managed_volume(&specification, quota(1), "left"),
            store.create_managed_volume(&specification, quota(1), "right")
        );
        let (value, key) = match (left, right) {
            (Ok(value), Err(error)) => {
                assert_eq!(error.code, ErrorCode::QuotaExceeded);
                (value, "left")
            }
            (Err(error), Ok(value)) => {
                assert_eq!(error.code, ErrorCode::QuotaExceeded);
                (value, "right")
            }
            other => panic!("quota was not exclusive: {other:?}"),
        };
        let id = value.request.volume;
        assert_eq!(
            store
                .create_managed_volume(&spec(), quota(0), key)
                .await
                .unwrap()
                .request,
            value.request
        );
        let (a, b) = tokio::join!(
            store.begin_managed_volume_creation(id),
            store.begin_managed_volume_creation(id)
        );
        assert_ne!(a.unwrap().is_some(), b.unwrap().is_some());
        store.managed_volume_unknown(id).await.unwrap();
        assert_eq!(
            store.managed_volume(id).await.unwrap().phase,
            ManagedVolumePhase::Unknown
        );
        assert_eq!(
            store
                .create_managed_volume(&spec(), quota(1), "other")
                .await
                .unwrap_err()
                .code,
            ErrorCode::QuotaExceeded
        );
        store.delete_managed_volume(id).await.unwrap();
        store
            .managed_volume_ready(id, &backing(&value))
            .await
            .unwrap();
        let deleting = store.managed_volume(id).await.unwrap();
        assert_eq!(deleting.phase, ManagedVolumePhase::Deleting);
        assert!(deleting.reserved);
        assert!(
            store
                .managed_volume_collected(id, &closure(&value))
                .await
                .is_err()
        );
        assert!(
            store
                .begin_managed_volume_collection(id)
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            store
                .begin_managed_volume_collection(id)
                .await
                .unwrap()
                .is_none()
        );
        store
            .managed_volume_collected(id, &closure(&value))
            .await
            .unwrap();
        store
            .managed_volume_collected(id, &closure(&value))
            .await
            .unwrap();
        assert!(!store.managed_volume(id).await.unwrap().reserved);
        assert!(
            store
                .managed_volume_ready(id, &backing(&value))
                .await
                .is_err()
        );
        assert_eq!(
            store
                .create_managed_volume(&spec(), quota(0), key)
                .await
                .unwrap()
                .request,
            value.request
        );
        let mut different = spec();
        different.capacity_bytes *= 2;
        assert_eq!(
            store
                .create_managed_volume(&different, quota(8), key)
                .await
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
        store
            .create_managed_volume(&spec(), quota(1), "other")
            .await
            .unwrap();
    })
    .await;
}

#[tokio::test]
async fn undispatched_cancellation_closes_without_provider_authority_or_replay() {
    checked(|store, _| async move {
        let value = store
            .create_managed_volume(&spec(), quota(1), "never-dispatched")
            .await
            .unwrap();
        let id = value.request.volume;
        assert!(
            store
                .managed_volume_ready(id, &backing(&value))
                .await
                .is_err()
        );
        assert_eq!(store.outstanding_managed_volumes().await.unwrap().len(), 1);
        store.delete_managed_volume(id).await.unwrap();
        let after = store.managed_volume(id).await.unwrap();
        assert_eq!(after.phase, ManagedVolumePhase::Collected);
        assert!(!after.dispatched && !after.delete_dispatched && !after.reserved);
        assert_eq!(
            after.collection,
            Some(never_dispatched(&value.request.fingerprint().unwrap()))
        );
        assert!(
            store
                .begin_managed_volume_creation(id)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .begin_managed_volume_collection(id)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .managed_volume_collected(id, &closure(&value))
                .await
                .is_err()
        );
        assert!(
            store
                .outstanding_managed_volumes()
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            store
                .create_managed_volume(&spec(), quota(0), "never-dispatched")
                .await
                .unwrap()
                .request,
            value.request
        );
    })
    .await;
}

#[tokio::test]
async fn readonly_leases_and_uncertain_writer_hold_exclusion_until_original_closure() {
    checked(|store, _| async move {
        let volume = ready(&store, "data").await;
        let id = volume.request.volume;
        let a = target(&store).await;
        let b = target(&store).await;
        let c = target(&store).await;
        let first = store
            .create_managed_volume_attachment(id, a, "data", true, "attach")
            .await
            .unwrap();
        let second = store
            .create_managed_volume_attachment(id, b, "data", true, "attach")
            .await
            .unwrap();
        assert_eq!(
            store
                .create_managed_volume_attachment(id, c, "data", false, "writer")
                .await
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
        let first_id = first.request.attachment;
        assert!(
            store
                .begin_managed_volume_attachment(first_id)
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            store
                .begin_managed_volume_attachment(first_id)
                .await
                .unwrap()
                .is_none()
        );
        store
            .close_managed_volume_attachment(first_id)
            .await
            .unwrap();
        store
            .managed_volume_attached(first_id, &attachment_observation(&first, false))
            .await
            .unwrap();
        let pending = store.managed_volume_attachment(first_id).await.unwrap();
        assert!(pending.closing && pending.attached && !pending.closed);
        assert!(
            store
                .managed_volume_attachment_collected(
                    first_id,
                    &attachment_observation(&first, false)
                )
                .await
                .is_err()
        );
        store
            .managed_volume_attachment_collected(first_id, &attachment_observation(&first, true))
            .await
            .unwrap();
        store
            .close_managed_volume_attachment(second.request.attachment)
            .await
            .unwrap();
        assert!(
            store
                .managed_volume_attachment(second.request.attachment)
                .await
                .unwrap()
                .closed
        );
        let writer = store
            .create_managed_volume_attachment(id, c, "data", false, "writer")
            .await
            .unwrap();
        assert!(
            store
                .create_managed_volume_attachment(id, b, "other", true, "next-reader")
                .await
                .is_err()
        );
        let exact = store
            .create_managed_volume_attachment(id, a, "data", true, "attach")
            .await
            .unwrap();
        assert_eq!(exact.request, first.request);
        assert!(exact.closed);
        assert!(
            store
                .managed_volume_attached(first_id, &attachment_observation(&first, false))
                .await
                .is_err()
        );
        assert!(
            store
                .begin_managed_volume_attachment(first_id)
                .await
                .unwrap()
                .is_none()
        );
        store
            .close_managed_volume_attachment(writer.request.attachment)
            .await
            .unwrap();
    })
    .await;
}

#[tokio::test]
async fn deleting_volume_closes_pending_leases_and_waits_for_dispatched_attachments() {
    checked(|store, _| async move {
        let volume = ready(&store, "delete").await;
        let id = volume.request.volume;
        let a = target(&store).await;
        let b = target(&store).await;
        let first = store
            .create_managed_volume_attachment(id, a, "data", true, "first")
            .await
            .unwrap();
        let second = store
            .create_managed_volume_attachment(id, b, "data", true, "second")
            .await
            .unwrap();
        store
            .begin_managed_volume_attachment(first.request.attachment)
            .await
            .unwrap()
            .unwrap();
        store.delete_managed_volume(id).await.unwrap();
        assert!(
            store
                .managed_volume_attachment(second.request.attachment)
                .await
                .unwrap()
                .closed
        );
        assert!(store.begin_managed_volume_collection(id).await.is_err());
        assert!(store.managed_volume(id).await.unwrap().reserved);
        let mut foreign = volume.request.clone();
        foreign.generation = Uuid::new_v4();
        let wrong =
            ManagedVolumeProvisioned::from_provider(&foreign, serde_json::json!({"wrong":true}))
                .unwrap();
        assert!(store.managed_volume_ready(id, &wrong).await.is_err());
        let changed = ManagedVolumeProvisioned::from_provider(
            &volume.request,
            serde_json::json!({"changed_backing":true}),
        )
        .unwrap();
        assert!(store.managed_volume_ready(id, &changed).await.is_err());
        store
            .managed_volume_ready(id, &backing(&volume))
            .await
            .unwrap();
        assert!(
            store
                .create_managed_volume_attachment(id, b, "fresh", true, "new")
                .await
                .is_err()
        );
        store
            .managed_volume_attachment_collected(
                first.request.attachment,
                &attachment_observation(&first, true),
            )
            .await
            .unwrap();
        store
            .begin_managed_volume_collection(id)
            .await
            .unwrap()
            .unwrap();
        let wrong =
            ManagedVolumeCollected::from_provider(&foreign, serde_json::json!({"absent":true}))
                .unwrap();
        assert!(store.managed_volume_collected(id, &wrong).await.is_err());
        store
            .managed_volume_collected(id, &closure(&volume))
            .await
            .unwrap();
        assert!(
            store
                .managed_volume_attachment(first.request.attachment)
                .await
                .unwrap()
                .closed
        );
    })
    .await;
}

#[tokio::test]
async fn sqlite_guards_reject_identity_changes_reopened_leases_and_uncollected_quota_release() {
    checked(|store, _| async move {
        let volume = ready(&store, "guards").await;
        let id = volume.request.volume;
        let target = target(&store).await;
        let attachment = store
            .create_managed_volume_attachment(id, target, "data", false, "attach")
            .await
            .unwrap();
        store
            .begin_managed_volume_attachment(attachment.request.attachment)
            .await
            .unwrap()
            .unwrap();
        store.delete_managed_volume(id).await.unwrap();
        for statement in [
            "UPDATE managed_volumes SET request_sha256='changed' WHERE id=?",
            "UPDATE managed_volumes SET dispatched=0 WHERE id=?",
            "UPDATE managed_volumes SET delete_requested=0,phase='ready' WHERE id=?",
            "UPDATE managed_volumes SET reserved=0,phase='collected',collection='{}' WHERE id=?",
            "DELETE FROM managed_volumes WHERE id=?",
        ] {
            assert!(
                sqlx::query(statement)
                    .bind(id.to_string())
                    .execute(&store.pool)
                    .await
                    .is_err(),
                "{statement}"
            );
        }
        store
            .managed_volume_attachment_collected(
                attachment.request.attachment,
                &attachment_observation(&attachment, true),
            )
            .await
            .unwrap();
        for statement in [
            "UPDATE managed_volume_attachments SET closed=0 WHERE id=?",
            "UPDATE managed_volume_attachments SET request_sha256='changed' WHERE id=?",
            "DELETE FROM managed_volume_attachments WHERE id=?",
        ] {
            assert!(
                sqlx::query(statement)
                    .bind(attachment.request.attachment.to_string())
                    .execute(&store.pool)
                    .await
                    .is_err(),
                "{statement}"
            );
        }
        sqlx::raw_sql("DROP TRIGGER managed_volume_attachment_identity;")
            .execute(&store.pool)
            .await
            .unwrap();
        sqlx::query("UPDATE managed_volume_attachments SET request_sha256=? WHERE id=?")
            .bind("b".repeat(64))
            .bind(attachment.request.attachment.to_string())
            .execute(&store.pool)
            .await
            .unwrap();
        assert!(
            store
                .managed_volume_attachment(attachment.request.attachment)
                .await
                .is_err()
        );
    })
    .await;
}

#[tokio::test]
async fn attachment_admission_rejects_host_paths_duplicate_backings_and_started_targets() {
    checked(|store, _| async move {
        let volume = ready(&store, "mounts").await;
        let id = volume.request.volume;
        let target = target(&store).await;
        for mount in ["/etc", "../data", "a/b", "_data"] {
            assert!(
                store
                    .create_managed_volume_attachment(id, target, mount, false, "invalid")
                    .await
                    .is_err()
            );
        }
        let attachment = store
            .create_managed_volume_attachment(id, target, "data", true, "valid")
            .await
            .unwrap();
        assert!(
            store
                .create_managed_volume_attachment(id, target, "alias", true, "alias")
                .await
                .is_err()
        );
        let other = ready(&store, "other-volume").await;
        assert!(
            store
                .create_managed_volume_attachment(
                    other.request.volume,
                    target,
                    "data",
                    true,
                    "same-mount"
                )
                .await
                .is_err()
        );
        let mut row = store.sandbox(target).await.unwrap();
        row.sandbox.state = SandboxState::Starting;
        store.observe(row).await.unwrap();
        assert!(
            store
                .begin_managed_volume_attachment(attachment.request.attachment)
                .await
                .is_err()
        );
        assert!(
            store
                .create_managed_volume_attachment(
                    other.request.volume,
                    target,
                    "new",
                    true,
                    "started"
                )
                .await
                .is_err()
        );
        store
            .close_managed_volume_attachment(attachment.request.attachment)
            .await
            .unwrap();
        assert!(
            store
                .managed_volume_attachment(attachment.request.attachment)
                .await
                .unwrap()
                .closed
        );
    })
    .await;
}

#[tokio::test]
async fn delete_racing_creation_cannot_reissue_or_revive_an_unacknowledged_effect() {
    checked(|store, _| async move {
        let value = store
            .create_managed_volume(&spec(), quota(1), "race")
            .await
            .unwrap();
        let id = value.request.volume;
        let (begin, delete) = tokio::join!(
            store.begin_managed_volume_creation(id),
            store.delete_managed_volume(id)
        );
        delete.unwrap();
        let begin = begin.unwrap();
        let after = store.managed_volume(id).await.unwrap();
        assert!(after.delete_requested);
        assert!(
            store
                .begin_managed_volume_creation(id)
                .await
                .unwrap()
                .is_none()
        );
        if begin.is_some() {
            assert!(after.dispatched && after.reserved);
            store
                .managed_volume_ready(id, &backing(&value))
                .await
                .unwrap();
            assert_eq!(
                store.managed_volume(id).await.unwrap().phase,
                ManagedVolumePhase::Deleting
            );
        } else {
            assert_eq!(after.phase, ManagedVolumePhase::Collected);
            assert!(!after.reserved);
            assert!(
                store
                    .managed_volume_ready(id, &backing(&value))
                    .await
                    .is_err()
            );
        }
    })
    .await;
}

#[tokio::test]
async fn concurrent_writers_reserve_one_original_lease_and_reopen_preserves_dispatch() {
    checked(|store, path| async move {
        let volume = ready(&store, "reopen").await;
        let id = volume.request.volume;
        let a = target(&store).await;
        let b = target(&store).await;
        let (left, right) = tokio::join!(
            store.create_managed_volume_attachment(id, a, "data", false, "writer"),
            store.create_managed_volume_attachment(id, b, "data", false, "writer")
        );
        let attachment = match (left, right) {
            (Ok(value), Err(_)) | (Err(_), Ok(value)) => value,
            other => panic!("writer lease was not exclusive: {other:?}"),
        };
        store
            .begin_managed_volume_attachment(attachment.request.attachment)
            .await
            .unwrap()
            .unwrap();
        store.close().await;
        let reopened = Store::open(&path).await.unwrap();
        let result = AssertUnwindSafe(async {
            let row = reopened
                .managed_volume_attachment(attachment.request.attachment)
                .await
                .unwrap();
            assert_eq!(row.request, attachment.request);
            assert!(row.dispatched && !row.closed);
            assert_eq!(
                reopened
                    .outstanding_volume_attachments()
                    .await
                    .unwrap()
                    .len(),
                1
            );
            assert!(
                reopened
                    .begin_managed_volume_attachment(attachment.request.attachment)
                    .await
                    .unwrap()
                    .is_none()
            );
            reopened.delete_managed_volume(id).await.unwrap();
            assert!(reopened.begin_managed_volume_collection(id).await.is_err());
            assert!(reopened.managed_volume(id).await.unwrap().reserved);
        })
        .catch_unwind()
        .await;
        reopened.close().await;
        if let Err(error) = result {
            std::panic::resume_unwind(error);
        }
    })
    .await;
}

#[tokio::test]
async fn forward_migration_from_schema26_preserves_installation_sandbox_and_exact_retry() {
    checked(|store,path| async move {
        let id=target(&store).await; let original=store.sandbox(id).await.unwrap(); let installation=store.installation_id;
        sqlx::raw_sql("DROP TABLE desktop_workspace_generations;DROP TABLE execution_output_acks;DROP TABLE sandbox_pool_slots;DROP TABLE sandbox_pools;DROP TABLE sandbox_batch_members;DROP TABLE sandbox_batches;DROP TRIGGER volume_snapshot_restore_lease_fence;DROP TRIGGER volume_snapshot_restore_source_fence;DROP TABLE volume_snapshot_restore_slots;DROP TABLE volume_snapshot_restorations;DROP TRIGGER volume_snapshot_dispatch_required;DROP TABLE volume_snapshot_dispatches;DROP TABLE managed_volume_attachments;DROP TABLE managed_volumes;UPDATE meta SET value='26' WHERE key='schema_version';").execute(&store.pool).await.unwrap();
        store.close().await;
        let reopened=Store::open(&path).await.unwrap();
        let result=AssertUnwindSafe(async {
            assert_eq!(reopened.installation_id,installation);
            let after=reopened.sandbox(id).await.unwrap(); assert_eq!(encode(&after.sandbox).unwrap(),encode(&original.sandbox).unwrap()); assert_eq!(after.create_operation,original.create_operation);
            let schema:String=sqlx::query_scalar("SELECT value FROM meta WHERE key='schema_version'").fetch_one(&reopened.pool).await.unwrap(); assert_eq!(schema,crate::SQLITE_SCHEMA_VERSION.to_string());
            let volume=reopened.create_managed_volume(&spec(),quota(1),"migrated").await.unwrap();
            assert_eq!(reopened.create_managed_volume(&spec(),quota(0),"migrated").await.unwrap().request,volume.request);
        }).catch_unwind().await;
        reopened.close().await;
        if let Err(error)=result { std::panic::resume_unwind(error); }
    }).await;
}

#[tokio::test]
async fn project_replays_the_volume_definition_and_rejects_a_second_mount() {
    checked(|db, path| async move {
        let volume = ready(&db, "project").await.request.volume;
        let spec = ProjectSpec {
            organization: "team".into(),
            name: "example".into(),
            image: "fixture".into(),
            ttl_seconds: 120,
            cpu_millis: 1000,
            memory_mib: 512,
        };
        assert_eq!(db.register_project(volume, &spec).await.unwrap().id, volume);
        assert!(
            db.register_project(
                volume,
                &ProjectSpec {
                    name: "other".into(),
                    ..spec.clone()
                }
            )
            .await
            .is_err()
        );
        let mut req = CreateSandbox::new(profile().id, "fixture");
        req.volumes.push(VolumeMount {
            volume_id: volume,
            mount_name: "project".into(),
            read_only: false,
        });
        req.ttl_seconds = 120;
        let first = db.create_sandbox(&profile(), &req, "open").await.unwrap();
        assert!(
            db.create_sandbox(&profile(), &req, "duplicate")
                .await
                .is_err()
        );
        let reopened = Store::open(&path).await.unwrap();
        let page = reopened.projects(None, 50).await.unwrap();
        assert_eq!(page.items[0].active_sandbox, Some(first.sandbox.id));
        assert_eq!(page.items[0].sessions, 1);
        assert_eq!(page.items[0].spec, spec);
        reopened.close().await;
    })
    .await;
}
