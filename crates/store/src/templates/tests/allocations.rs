//! Real SQLite admission races, durable original identities and release fences.
//! Runtime receipts below are synthetic and do not prove independent guest disks.
use super::*;
use goldenhoop_runtime::{RootfsMaterialization, RootfsRestoreObservation};

pub(super) async fn ready(store: &Store) -> StoredTemplateVersion {
    let (snapshot, definition) = snapshot(store, SnapshotKind::Rootfs).await;
    let catalog = store
        .create_template("allocation", &Uuid::new_v4().to_string())
        .await
        .unwrap();
    let value = store
        .create_template_version(
            catalog.id,
            snapshot,
            &definition,
            None,
            &profile(),
            "version",
        )
        .await
        .unwrap();
    store
        .begin_template_publication(value.pin.version)
        .await
        .unwrap();
    store
        .template_publication_ready(
            value.pin.version,
            &observed(&value, RootfsPinPhase::Held, true),
        )
        .await
        .unwrap()
}

pub(super) fn copied(value: &StoredTemplateAllocation) -> RootfsRestoreObservation {
    let request = &value.restoration.request;
    let handle = RuntimeHandle {
        sandbox_id: request.target.id,
        profile: request.target.profile.clone(),
        backend_ref: format!("synthetic-independent-target-{}", request.target.id),
    };
    RootfsRestoreObservation {
        handle: handle.clone(),
        materialization: RootfsMaterialization {
            snapshot_id: request.snapshot_id,
            restoration: request.restoration,
            source: request.source.clone(),
            target: handle,
            request_sha256: value.request_sha256.clone(),
            receipt: serde_json::json!({"synthetic_independent_copy":request.target.id}),
        },
    }
}

#[tokio::test]
async fn concurrent_exact_retry_freezes_one_target_and_reopens_after_catalog_and_source_collection()
{
    checked(|store, path| async move {
        let value = ready(&store).await;
        let p = profile();
        let (first, replay) = tokio::join!(
            store.create_template_allocation(value.pin.template, value.pin.version, &p, "same"),
            store.create_template_allocation(value.pin.template, value.pin.version, &p, "same")
        );
        let first = first.unwrap();
        let target = first.restoration.request.target.id;
        assert_eq!(target, replay.unwrap().restoration.request.target.id);
        assert_eq!(first.version_sha256, value.pin.version_sha256);
        assert_eq!(first.pin_request_sha256, value.pin.fingerprint().unwrap());
        assert!(store.restoration(target).await.unwrap().is_none());
        assert!(
            store
                .rootfs_restored(target)
                .await
                .unwrap()
                .executions
                .is_empty()
        );
        let retirement = store
            .retire_template(value.pin.template, "retire")
            .await
            .unwrap();
        assert!(
            !store
                .template_version_can_close(value.pin.version)
                .await
                .unwrap()
        );
        store.rootfs_restoration_collected(target).await.unwrap(); // synthetic positive native target closure
        assert!(
            store
                .template_version_can_close(value.pin.version)
                .await
                .unwrap()
        );
        close(&store, &value).await;
        assert_eq!(
            store.operation(retirement.id).await.unwrap().state,
            OperationState::Succeeded
        );
        store
            .delete_snapshot(value.pin.snapshot_id, "source-gc")
            .await
            .unwrap();
        store
            .begin_snapshot_collection(value.pin.snapshot_id, &value.pin.source)
            .await
            .unwrap();
        store
            .complete_snapshot_collection(value.pin.snapshot_id, &value.pin.source, None)
            .await
            .unwrap();
        store.close().await;
        let reopened = Store::open(&path).await.unwrap();
        let mut unavailable = profile();
        unavailable.availability = Availability::Unavailable;
        let outcome = AssertUnwindSafe(async {
            let replay = reopened
                .create_template_allocation(
                    value.pin.template,
                    value.pin.version,
                    &unavailable,
                    "same",
                )
                .await
                .unwrap();
            assert_eq!(
                encode(&replay.restoration.request).unwrap(),
                encode(&first.restoration.request).unwrap()
            );
            assert!(replay.restoration.collected);
            assert_eq!(replay.request_sha256, first.request_sha256);
            assert_eq!(
                reopened
                    .create_template_allocation(value.pin.template, value.pin.version, &p, "new")
                    .await
                    .unwrap_err()
                    .code,
                ErrorCode::InvalidState
            );
        })
        .catch_unwind()
        .await;
        reopened.close().await;
        if let Err(error) = outcome {
            std::panic::resume_unwind(error);
        }
    })
    .await;
}

#[tokio::test]
async fn independent_copy_and_positive_original_target_closure_are_separate_retirement_barriers() {
    checked(|store, _| async move {
        let value = ready(&store).await;
        let first = store.create_template_allocation(value.pin.template, value.pin.version, &profile(), "one").await.unwrap();
        let second = store.create_template_allocation(value.pin.template, value.pin.version, &profile(), "two").await.unwrap();
        let a = first.restoration.request.target.id;
        let b = second.restoration.request.target.id;
        let retirement = store.retire_template_version(value.pin.version, "retire").await.unwrap();
        store.set_desired(b, DesiredState::Terminated, "cancel").await.unwrap();
        store.rootfs_restoration_failed(b, &ApiError::new(ErrorCode::Conflict, "synthetic refusal")).await.unwrap();
        assert!(!store.template_version_can_close(value.pin.version).await.unwrap());
        assert_eq!(store.template_version_closed(value.pin.version, &observed(&value, RootfsPinPhase::Closed, false)).await.unwrap_err().code, ErrorCode::InvalidState);
        assert!(store.template_version(value.pin.version).await.unwrap().source_reserved);
        let copy = copied(&first);
        assert_eq!(store.record_rootfs_materialization(a, &copy).await.unwrap_err().code, ErrorCode::Conflict);
        store.begin_rootfs_restoration(a).await.unwrap();
        let mut transposed = copy.clone();
        transposed.materialization.restoration = second.restoration.request.restoration;
        assert_eq!(store.record_rootfs_materialization(a, &transposed).await.unwrap_err().code, ErrorCode::Conflict);
        store.record_rootfs_materialization(a, &copy).await.unwrap();
        store.activate_rootfs_restoration(a, &copy.handle).await.unwrap();
        assert!(!store.template_version_can_close(value.pin.version).await.unwrap());
        assert_eq!(store.delete_snapshot(value.pin.snapshot_id, "still-held").await.unwrap_err().code, ErrorCode::InvalidState);
        store.rootfs_restoration_collected(b).await.unwrap(); // synthetic positive original-target closure
        assert!(store.template_version_can_close(value.pin.version).await.unwrap());
        close(&store, &value).await;
        assert_eq!(store.operation(retirement.id).await.unwrap().state, OperationState::Succeeded);
        store.delete_snapshot(value.pin.snapshot_id, "now-independent").await.unwrap();
        assert_eq!(store.sandbox(a).await.unwrap().sandbox.state, SandboxState::Running);
        assert_eq!(store.rootfs_restored(a).await.unwrap().operation.state, OperationState::Succeeded);
        assert!(sqlx::query("UPDATE rootfs_snapshot_restorations SET materialized=0,materialization=NULL WHERE target_id=?")
            .bind(a.to_string()).execute(&store.pool).await.is_err());
        assert!(sqlx::query("UPDATE rootfs_snapshot_restorations SET collected=0 WHERE target_id=?")
            .bind(b.to_string()).execute(&store.pool).await.is_err());
    }).await;
}

#[tokio::test]
async fn retirement_race_either_refuses_admission_or_retains_the_exact_accepted_target() {
    checked(|store, _| async move {
        let value = ready(&store).await;
        let p = profile();
        let (allocation, retirement) = tokio::join!(
            store.create_template_allocation(value.pin.template, value.pin.version, &p, "race"),
            store.retire_template_version(value.pin.version, "race")
        );
        retirement.unwrap();
        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM template_allocations WHERE version_id=?")
                .bind(value.pin.version.to_string())
                .fetch_one(&store.pool)
                .await
                .unwrap();
        match allocation {
            Ok(accepted) => {
                assert_eq!(count, 1);
                assert!(
                    !store
                        .template_version_can_close(value.pin.version)
                        .await
                        .unwrap()
                );
                store
                    .rootfs_restoration_collected(accepted.restoration.request.target.id)
                    .await
                    .unwrap();
            }
            Err(error) => {
                assert_eq!(error.code, ErrorCode::InvalidState);
                assert_eq!(count, 0);
            }
        }
        assert!(
            store
                .template_version_can_close(value.pin.version)
                .await
                .unwrap()
        );
        close(&store, &value).await;
    })
    .await;
}

#[tokio::test]
async fn failed_admission_rolls_back_idempotency_sandbox_and_reference_without_rebinding_current() {
    checked(|store, _| async move {
        let value = ready(&store).await;
        let mut unavailable = profile(); unavailable.availability = Availability::Unavailable;
        assert_eq!(store.create_template_allocation(value.pin.template, value.pin.version, &unavailable, "retry").await.unwrap_err().code, ErrorCode::BackendUnavailable);
        let counts: (i64, i64, i64) = sqlx::query_as("SELECT (SELECT COUNT(*) FROM template_allocations),(SELECT COUNT(*) FROM rootfs_snapshot_restorations),(SELECT COUNT(*) FROM idempotency WHERE scope LIKE '%:allocate')")
            .fetch_one(&store.pool).await.unwrap();
        assert_eq!(counts, (0, 0, 0));
        let first = store.create_template_allocation(value.pin.template, value.pin.version, &profile(), "retry").await.unwrap();
        let mut definition = value.definition.definition.clone(); definition.defaults.resources.pids += 1;
        let next = store.create_template_version(value.pin.template, value.pin.snapshot_id, &definition, Some(value.pin.version), &profile(), "next").await.unwrap();
        assert_eq!(store.create_template_allocation(value.pin.template, next.pin.version, &profile(), "not-ready").await.unwrap_err().code, ErrorCode::InvalidState);
        store.begin_template_publication(next.pin.version).await.unwrap();
        store.template_publication_ready(next.pin.version, &observed(&next, RootfsPinPhase::Held, true)).await.unwrap();
        assert_eq!(store.create_template_allocation(value.pin.template, next.pin.version, &profile(), "retry").await.unwrap_err().code, ErrorCode::Conflict);
        let old = store.create_template_allocation(value.pin.template, value.pin.version, &profile(), "explicit-old-version").await.unwrap();
        assert_eq!(old.version, value.pin.version);
        assert_ne!(old.restoration.request.target.id, first.restoration.request.target.id);
        assert_eq!(store.template(value.pin.template).await.unwrap().current_version, Some(next.pin.version));
        let foreign = store.create_template("foreign", "foreign").await.unwrap();
        assert_eq!(store.create_template_allocation(foreign.id, value.pin.version, &profile(), "wrong-parent").await.unwrap_err().code, ErrorCode::NotFound);
    }).await;
}

#[tokio::test]
async fn database_guards_and_digest_validation_reject_transposed_or_mutated_target_intents() {
    checked(|store, _| async move {
        let value = ready(&store).await;
        let accepted = store.create_template_allocation(value.pin.template, value.pin.version, &profile(), "original").await.unwrap();
        let target = accepted.restoration.request.target.id.to_string();
        assert!(sqlx::query("UPDATE template_allocations SET request_sha256=? WHERE target_id=?").bind("0".repeat(64)).bind(&target).execute(&store.pool).await.is_err());
        assert!(sqlx::query("DELETE FROM template_allocations WHERE target_id=?").bind(&target).execute(&store.pool).await.is_err());
        assert!(sqlx::query("UPDATE rootfs_snapshot_restorations SET request_payload='{}' WHERE target_id=?").bind(&target).execute(&store.pool).await.is_err());
        store.retire_template_version(value.pin.version, "retire").await.unwrap();
        assert!(sqlx::query("UPDATE template_versions SET phase='closed',source_reserved=0,close_receipt='{}' WHERE id=?").bind(value.pin.version.to_string()).execute(&store.pool).await.is_err());
        sqlx::raw_sql("DROP TRIGGER template_allocation_immutable").execute(&store.pool).await.unwrap();
        sqlx::query("UPDATE template_allocations SET request_sha256=? WHERE target_id=?").bind("0".repeat(64)).bind(&target).execute(&store.pool).await.unwrap();
        assert_eq!(store.template_allocation(accepted.restoration.request.target.id).await.unwrap_err().code, ErrorCode::Conflict);
        assert_eq!(store.create_template_allocation(value.pin.template, value.pin.version, &profile(), "original").await.unwrap_err().code, ErrorCode::Conflict);
        assert_eq!(store.template_version_can_close(value.pin.version).await.unwrap_err().code, ErrorCode::Conflict);
    }).await;
}

#[tokio::test]
async fn schema23_upgrade_preserves_original_ready_version_and_does_not_relabel_existing_restorations()
 {
    checked(|store, path| async move {
        let value = ready(&store).await;
        let generic = store.create_rootfs_restoration(&profile(), value.pin.snapshot_id, &RestoreSnapshot { target: value.definition.definition.defaults.clone() }, "generic").await.unwrap();
        let original = store.rootfs_restoration(generic.sandbox.id).await.unwrap().unwrap();
        sqlx::raw_sql("DROP TABLE desktop_workspace_generations;DROP TABLE execution_output_acks;DROP TABLE sandbox_pool_slots;DROP TABLE sandbox_pools;DROP TABLE sandbox_batch_members;DROP TABLE sandbox_batches;DROP TRIGGER volume_snapshot_restore_lease_fence;DROP TRIGGER volume_snapshot_restore_source_fence;DROP TABLE volume_snapshot_restore_slots;DROP TABLE volume_snapshot_restorations;DROP TRIGGER volume_snapshot_dispatch_required;DROP TABLE volume_snapshot_dispatches;DROP TABLE managed_volume_attachments;DROP TABLE managed_volumes;DROP TRIGGER sandbox_startup_execution_identity;DROP TRIGGER sandbox_startup_execution_started;DROP TABLE sandbox_startups;DROP TRIGGER template_allocation_retirement_fence;DROP TRIGGER template_target_immutable;DROP TRIGGER template_target_release_permanent;DROP TABLE template_allocations;UPDATE meta SET value='23' WHERE key='schema_version';")
            .execute(&store.pool).await.unwrap();
        store.close().await;
        let reopened = Store::open(&path).await.unwrap();
        let outcome = AssertUnwindSafe(async {
            let kept = reopened.template_version(value.pin.version).await.unwrap();
            assert_eq!(kept.pin.fingerprint().unwrap(), value.pin.fingerprint().unwrap());
            assert_eq!(kept.phase, TemplateVersionPhase::Ready);
            assert_eq!(encode(&reopened.rootfs_restoration(generic.sandbox.id).await.unwrap().unwrap().request).unwrap(), encode(&original.request).unwrap());
            assert_eq!(reopened.template_allocation(generic.sandbox.id).await.unwrap_err().code, ErrorCode::NotFound);
            let allocated = reopened.create_template_allocation(value.pin.template, value.pin.version, &profile(), "new").await.unwrap();
            assert_ne!(allocated.restoration.request.target.id, generic.sandbox.id);
            let schema: String = sqlx::query_scalar("SELECT value FROM meta WHERE key='schema_version'").fetch_one(&reopened.pool).await.unwrap();
            assert_eq!(schema, crate::SQLITE_SCHEMA_VERSION.to_string());
        }).catch_unwind().await;
        reopened.close().await;
        if let Err(error) = outcome { std::panic::resume_unwind(error); }
    }).await;
}
