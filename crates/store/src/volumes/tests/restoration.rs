//! Actual SQLite admission/recovery and synthetic native observations.
use super::*;
use goldenhoop_runtime::volume_snapshots::{
    VolumeCaptureArtifact, VolumeCaptureBinding, VolumeCaptureReady, VolumeCaptureRuntime,
    VolumeRestoreBinding, VolumeRestoreImported, VolumeRestoreSource, VolumeSnapshotReference,
};

async fn captured(store: &Store) -> (RuntimeProfile, VolumeRestoreSource) {
    let mut profile = profile();
    profile.capabilities.insert(Capability::VolumeSnapshot);
    let read = ready(store, "original-read").await;
    let write = ready(store, "original-write").await;
    let mut request = CreateSandbox::new(&profile.id, "original-image");
    request.volumes = vec![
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
        .create_sandbox(&profile, &request, "original-source")
        .await
        .unwrap()
        .sandbox
        .id;
    store.begin_sandbox_volume_boot(source).await.unwrap();
    let mut observed = store.sandbox(source).await.unwrap();
    observed.sandbox.state = SandboxState::Starting;
    store.observe(observed.clone()).await.unwrap();
    let attached = store
        .sandbox_volume_attachments(source)
        .await
        .unwrap()
        .iter()
        .map(|slot| attachment_observation(slot, false))
        .collect::<Vec<_>>();
    store
        .acknowledge_sandbox_volume_boot(source, &request, &attached)
        .await
        .unwrap();
    observed.handle = Some(RuntimeHandle {
        sandbox_id: source,
        profile: profile.id.clone(),
        backend_ref: "original-generation".into(),
    });
    observed.sandbox.state = SandboxState::Running;
    store.observe(observed).await.unwrap();
    let snapshot = store
        .create_snapshot(
            &profile,
            source,
            &CreateSnapshot {
                kind: SnapshotKind::Volumes,
            },
            "capture",
        )
        .await
        .unwrap()
        .snapshot
        .id;
    let capture = VolumeCaptureBinding {
        request: store.volume_capture_request(snapshot).await.unwrap(),
        store: Uuid::new_v4(),
    };
    let reference = VolumeSnapshotReference {
        installation: store.installation_id(),
        capture: snapshot,
        manifest_sha256: "f".repeat(64),
    };
    let artifacts = capture
        .request
        .attachments
        .iter()
        .map(|slot| VolumeCaptureArtifact {
            attachment: slot.attachment,
            id: Uuid::new_v4(),
            sha256: "a".repeat(64),
            size_bytes: slot.volume.spec.capacity_bytes,
        })
        .collect();
    let ready = VolumeCaptureReady::from_provider(
        &capture,
        reference.clone(),
        artifacts,
        VolumeCaptureRuntime {
            architecture: "x86_64".into(),
            version: "synthetic".into(),
        },
    )
    .unwrap();
    store.begin_volume_capture(&capture).await.unwrap();
    store.volume_capture_ready(&ready).await.unwrap();
    (
        profile,
        VolumeRestoreSource {
            capture,
            reference,
            destination: Uuid::new_v4(),
        },
    )
}

fn imports(binding: &VolumeRestoreBinding) -> Vec<ManagedVolumeProvisioned> {
    binding
        .slots
        .iter()
        .map(|member| {
            ManagedVolumeProvisioned::from_provider(
                &member.volume,
                serde_json::json!({"synthetic_import":member.volume.generation}),
            )
            .unwrap()
        })
        .collect()
}

#[tokio::test]
async fn volume_restore_reserves_fresh_group_and_reopens_only_original_import_before_boot() {
    checked(|store, path| async move {
        let (profile, provider) = captured(&store).await;
        let snapshot = provider.reference.capture;
        let request = RestoreSnapshot { target: CreateSandbox::new(&profile.id, "new-image") };
        let mut substituted = request.clone();
        substituted.target.volumes.push(VolumeMount {
            volume_id: provider.capture.request.attachments[0].volume.volume,
            mount_name: "a-read".into(), read_only: true,
        });
        assert_eq!(
            store.create_volume_restoration(&profile, snapshot, &substituted, &provider, quota(4), "restore")
                .await.unwrap_err().code,
            ErrorCode::InvalidRequest,
        );
        assert_eq!(
            store.create_volume_restoration(&profile, snapshot, &request, &provider, quota(3), "restore")
                .await.unwrap_err().code,
            ErrorCode::QuotaExceeded,
        );
        assert_eq!(store.outstanding_managed_volumes().await.unwrap().len(), 2);
        let (a, b) = tokio::join!(
            store.create_volume_restoration(&profile, snapshot, &request, &provider, quota(4), "restore"),
            store.create_volume_restoration(&profile, snapshot, &request, &provider, quota(4), "restore"),
        );
        let created = a.unwrap();
        let id = created.sandbox.id;
        assert_eq!(b.unwrap().sandbox.id, id);
        assert_ne!(id, provider.capture.request.source.sandbox_id);
        assert_eq!(store.outstanding_managed_volumes().await.unwrap().len(), 4);
        assert!(store.next_managed_volume_work(None).await.unwrap().is_none());
        assert!(store.begin_sandbox_volume_boot(id).await.is_err());
        assert!(store.delete_snapshot(snapshot, "delete").await.is_err());
        let result = store.volume_restoration(id).await.unwrap().unwrap();
        let binding = result.binding;
        for (slot, old) in binding.slots.iter().zip(&provider.capture.request.attachments) {
            assert_ne!(slot.volume.volume, old.volume.volume);
            assert_ne!(slot.volume.generation, old.volume.generation);
            assert_ne!(slot.attachment, old.attachment);
            assert_eq!(slot.volume.spec, old.volume.spec);
            let v = slot.volume.volume;
            assert!(store.begin_managed_volume_creation(v).await.is_err());
            assert!(store.delete_managed_volume(v).await.is_err());
        }
        let (first, second) = tokio::join!(store.begin_volume_restoration(id), store.begin_volume_restoration(id));
        assert_ne!(first.unwrap().1, second.unwrap().1);
        assert_eq!(store.operation(created.operation.id).await.unwrap().state, OperationState::Running);
        store.close().await;
        let reopened = Store::open(&path).await.unwrap();
        let outcome = AssertUnwindSafe(async {
            assert_eq!(reopened.begin_volume_restoration(id).await.unwrap(), (binding.clone(), false));
            assert!(reopened.next_managed_volume_work(None).await.unwrap().is_none());
            let proof = imports(&binding);
            assert!(VolumeRestoreImported::from_provider(&binding, proof[..1].to_vec()).is_err());
            let mut swapped = proof.clone();
            swapped.reverse();
            assert!(VolumeRestoreImported::from_provider(&binding, swapped).is_err());
            let mut foreign = binding.clone();
            foreign.source.destination = Uuid::new_v4();
            let wrong = VolumeRestoreImported::from_provider(&foreign, proof.clone()).unwrap();
            assert!(reopened.record_volume_restore_import(&wrong).await.is_err());
            let complete = VolumeRestoreImported::from_provider(&binding, proof).unwrap();
            // Interrupt insertion after the first slot. The namespace, both
            // backing ACKs and every lease must roll back in the same transaction.
            sqlx::query("CREATE TRIGGER test_refuse_second_restore_mount BEFORE INSERT ON managed_volume_attachments WHEN NEW.mount_name='z-write' BEGIN SELECT RAISE(ABORT,'synthetic second lease failure'); END")
                .execute(&reopened.pool).await.unwrap();
            assert!(reopened.record_volume_restore_import(&complete).await.is_err());
            assert!(reopened.sandbox_volume_attachments(id).await.unwrap().is_empty());
            for slot in &binding.slots {
                let row = reopened.managed_volume(slot.volume.volume).await.unwrap();
                assert_eq!(row.phase, ManagedVolumePhase::Provisioning);
                assert!(row.reference.is_none());
            }
            sqlx::query("DROP TRIGGER test_refuse_second_restore_mount").execute(&reopened.pool).await.unwrap();
            reopened.record_volume_restore_import(&complete).await.unwrap();
            reopened.record_volume_restore_import(&complete).await.unwrap();
            assert_eq!(reopened.volume_restoration(id).await.unwrap().unwrap().phase, VolumeRestorationPhase::Materialized);
            assert!(reopened.delete_snapshot(snapshot, "delete").await.is_err());
            let mounts = reopened.begin_sandbox_volume_boot(id).await.unwrap();
            assert_eq!(mounts.iter().map(|v| (v.mount_name.as_str(), v.read_only)).collect::<Vec<_>>(), [("a-read", true), ("z-write", false)]);
            assert!(mounts.iter().zip(&binding.slots).all(|(m,s)| m.attachment == s.attachment && m.volume == s.volume));
            let mut observed = reopened.sandbox(id).await.unwrap();
            observed.sandbox.state = SandboxState::Starting;
            reopened.observe(observed.clone()).await.unwrap();
            observed.sandbox.state = SandboxState::Running;
            observed.handle = Some(RuntimeHandle {
                sandbox_id: id, profile: profile.id.clone(), backend_ref: "restored-generation".into(),
            });
            assert!(reopened.observe(observed.clone()).await.is_err());
            let mounts = reopened.sandbox_volume_attachments(id).await.unwrap();
            let proofs = mounts.iter().map(|m| attachment_observation(m, false)).collect::<Vec<_>>();
            reopened.acknowledge_sandbox_volume_boot(id, &observed.request, &proofs).await.unwrap();
            reopened.observe(observed).await.unwrap();
            let restored = reopened.restored(id).await.unwrap();
            assert_eq!(restored.operation.state, OperationState::Succeeded);
            assert_eq!(restored.sandbox.state, SandboxState::Running);
            assert!(restored.executions.is_empty());
            assert_eq!(reopened.volume_restoration(id).await.unwrap().unwrap().phase, VolumeRestorationPhase::Active);
            reopened.delete_snapshot(snapshot, "delete").await.unwrap();
            assert_eq!(reopened.prior_restoration(snapshot, &request, "restore").await.unwrap().unwrap().sandbox.id, id);
        }).catch_unwind().await;
        reopened.close().await;
        if let Err(error) = outcome { std::panic::resume_unwind(error); }
    }).await;
}

#[tokio::test]
async fn stop_before_or_during_volume_import_preserves_uncertainty_and_collects_only_fresh_group() {
    checked(|store, _| async move {
        let (profile, provider) = captured(&store).await;
        let snapshot = provider.reference.capture;
        let request = RestoreSnapshot {
            target: CreateSandbox::new(&profile.id, "fresh-image"),
        };
        let first = store
            .create_volume_restoration(&profile, snapshot, &request, &provider, quota(4), "pending")
            .await
            .unwrap()
            .sandbox
            .id;
        store
            .set_desired(first, DesiredState::Terminated, "stop-pending")
            .await
            .unwrap();
        assert!(store.begin_volume_restoration(first).await.is_err());
        store.discard_volume_restoration(first).await.unwrap();
        assert_eq!(
            store.restored(first).await.unwrap().operation.state,
            OperationState::Cancelled
        );
        assert!(
            store
                .sandbox_volume_attachments(first)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(store.outstanding_managed_volumes().await.unwrap().len(), 2);
        let second = store
            .create_volume_restoration(
                &profile,
                snapshot,
                &request,
                &provider,
                quota(4),
                "dispatched",
            )
            .await
            .unwrap()
            .sandbox
            .id;
        let (binding, true) = store.begin_volume_restoration(second).await.unwrap() else {
            panic!("new group did not dispatch")
        };
        store
            .set_desired(second, DesiredState::Terminated, "stop-dispatched")
            .await
            .unwrap();
        assert!(store.discard_volume_restoration(second).await.is_err());
        assert!(store.delete_snapshot(snapshot, "delete").await.is_err());
        assert_eq!(store.outstanding_managed_volumes().await.unwrap().len(), 4);
        let imported = VolumeRestoreImported::from_provider(&binding, imports(&binding)).unwrap();
        store.record_volume_restore_import(&imported).await.unwrap();
        assert_eq!(
            store
                .volume_restoration(second)
                .await
                .unwrap()
                .unwrap()
                .phase,
            VolumeRestorationPhase::Discarding
        );
        assert!(
            store
                .sandbox_volume_attachments(second)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(store.begin_sandbox_volume_boot(second).await.is_err());
        for slot in &binding.slots {
            let id = slot.volume.volume;
            let row = store.managed_volume(id).await.unwrap();
            assert!(row.delete_requested && row.reserved);
            assert!(store.discard_volume_restoration(second).await.is_err());
            assert!(store.delete_snapshot(snapshot, "delete").await.is_err());
            store
                .begin_managed_volume_collection(id)
                .await
                .unwrap()
                .unwrap();
            store
                .managed_volume_collected(id, &closure(&row))
                .await
                .unwrap();
        }
        store.discard_volume_restoration(second).await.unwrap();
        assert_eq!(
            store.restored(second).await.unwrap().operation.state,
            OperationState::Cancelled
        );
        assert_eq!(store.outstanding_managed_volumes().await.unwrap().len(), 2);
        let mut observed = store.sandbox(second).await.unwrap();
        observed.sandbox.state = SandboxState::Stopping;
        store.observe(observed.clone()).await.unwrap();
        observed.sandbox.state = SandboxState::Terminated;
        observed.sandbox.cleanup = CleanupState::Complete;
        store.observe(observed).await.unwrap();
        store.delete_snapshot(snapshot, "delete").await.unwrap();
        for source in &provider.capture.request.attachments {
            assert_eq!(
                store
                    .managed_volume(source.volume.volume)
                    .await
                    .unwrap()
                    .phase,
                ManagedVolumePhase::Ready
            );
        }
        assert_eq!(
            store
                .sandbox(provider.capture.request.source.sandbox_id)
                .await
                .unwrap()
                .sandbox
                .state,
            SandboxState::Running
        );
    })
    .await;
}
