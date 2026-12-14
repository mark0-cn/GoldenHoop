//! Actual SQLite admission/reopen/backstops with synthetic runtime receipts.
//! The private fixture capability is not a live-driver availability claim.
use super::*;

#[tokio::test]
async fn a_capable_profile_cannot_publish_startup_without_the_original_verified_content_evidence() {
    checked(|store, _| async move {
        let (snapshot, mut definition) = snapshot(&store, SnapshotKind::Rootfs).await;
        definition.startup = Some(CommandSpec::new(["sh", "-c", "exec sleep 300"]));
        let catalog = store
            .create_template("task-evidence", "catalog")
            .await
            .unwrap();
        let version = store
            .create_template_version(
                catalog.id,
                snapshot,
                &definition,
                None,
                &startup_profile(),
                "version",
            )
            .await
            .unwrap();
        store
            .begin_template_publication(version.pin.version)
            .await
            .unwrap();
        let mut receipt = observed(&version, RootfsPinPhase::Held, true);
        receipt.startup = None;
        assert_eq!(
            store
                .template_publication_ready(version.pin.version, &receipt)
                .await
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedCapability
        );
        assert_eq!(
            store
                .template_version(version.pin.version)
                .await
                .unwrap()
                .phase,
            TemplateVersionPhase::Verifying
        );
        assert_eq!(
            store
                .template_view(catalog.id)
                .await
                .unwrap()
                .current_version,
            None
        );
        receipt = observed(&version, RootfsPinPhase::Held, true);
        receipt.startup.as_mut().unwrap().request_sha256 = "c".repeat(64);
        assert_eq!(
            store
                .template_publication_ready(version.pin.version, &receipt)
                .await
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
        receipt = observed(&version, RootfsPinPhase::Held, true);
        store
            .template_publication_ready(version.pin.version, &receipt)
            .await
            .unwrap();
        store.retire_template(catalog.id, "retire").await.unwrap();
        store
            .template_version_closed(
                version.pin.version,
                &observed(&version, RootfsPinPhase::Closed, false),
            )
            .await
            .unwrap();
        assert!(
            !store
                .template_version(version.pin.version)
                .await
                .unwrap()
                .source_reserved
        );
    })
    .await;
}

pub(super) fn startup_profile() -> RuntimeProfile {
    let mut value = profile();
    value.capabilities.insert(Capability::TemplateStartup);
    value
}

pub(super) async fn ready(store: &Store) -> StoredTemplateVersion {
    let (snapshot, mut definition) = snapshot(store, SnapshotKind::Rootfs).await;
    definition.startup = Some(CommandSpec::new(["sh", "-c", "exec sleep 300"]));
    let catalog = store
        .create_template("startup", &Uuid::new_v4().to_string())
        .await
        .unwrap();
    let value = store
        .create_template_version(
            catalog.id,
            snapshot,
            &definition,
            None,
            &startup_profile(),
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

#[tokio::test]
async fn concurrent_retry_admits_one_original_startup_and_reopen_keeps_identity_after_retirement() {
    checked(|store, path| async move {
        let version = ready(&store).await;
        let profile = startup_profile();
        let (a, b) = tokio::join!(
            store.create_template_allocation(
                version.pin.template,
                version.pin.version,
                &profile,
                "same"
            ),
            store.create_template_allocation(
                version.pin.template,
                version.pin.version,
                &profile,
                "same"
            ),
        );
        let first = a.unwrap();
        let retry = b.unwrap();
        let binding = first.startup.as_ref().unwrap();
        let target = first.restoration.request.target.id;
        assert_eq!(binding.target, target);
        assert_eq!(binding.execution, retry.startup.unwrap().execution);
        assert_ne!(binding.execution, target);
        assert!(!binding.dispatched && !binding.acknowledged);
        let pending = store.execution(binding.execution).await.unwrap();
        assert_eq!(pending.execution.sandbox_id, target);
        assert_eq!(pending.execution.state, ExecutionState::Pending);
        assert_eq!(
            encode(&pending.spec).unwrap(),
            encode(version.definition.definition.startup.as_ref().unwrap()).unwrap()
        );
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM executions WHERE sandbox_id=?")
            .bind(target.to_string())
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(count, 1);
        let other = store
            .create_template_allocation(
                version.pin.template,
                version.pin.version,
                &profile,
                "other",
            )
            .await
            .unwrap();
        assert_ne!(other.startup.unwrap().execution, binding.execution);
        store
            .retire_template_version(version.pin.version, "retire")
            .await
            .unwrap();
        store.rootfs_restoration_collected(target).await.unwrap(); // synthetic positive closure
        store.close().await;
        let reopened = Store::open(&path).await.unwrap();
        let outcome = AssertUnwindSafe(async {
            let mut unavailable = profile.clone();
            unavailable.availability = Availability::Unavailable;
            let kept = reopened
                .create_template_allocation(
                    version.pin.template,
                    version.pin.version,
                    &unavailable,
                    "same",
                )
                .await
                .unwrap();
            assert_eq!(kept.startup.unwrap().binding_sha256, binding.binding_sha256);
            assert_eq!(
                reopened
                    .execution(binding.execution)
                    .await
                    .unwrap()
                    .execution
                    .id,
                binding.execution
            );
            assert!(
                reopened
                    .events(binding.execution, 0)
                    .await
                    .unwrap()
                    .is_empty()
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
async fn unsupported_live_ceiling_rolls_back_all_target_execution_and_retry_reservations() {
    checked(|store, _| async move {
        let version = ready(&store).await;
        let before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sandboxes")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        let error = store
            .create_template_allocation(
                version.pin.template,
                version.pin.version,
                &profile(),
                "ceiling",
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::UnsupportedCapability);
        assert!(
            store
                .prior_template_allocation(version.pin.template, version.pin.version, "ceiling")
                .await
                .unwrap()
                .is_none()
        );
        let after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sandboxes")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(before, after);
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sandbox_startups")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
        let accepted = store
            .create_template_allocation(
                version.pin.template,
                version.pin.version,
                &startup_profile(),
                "ceiling",
            )
            .await
            .unwrap();
        assert!(accepted.startup.is_some());
    })
    .await;
}

#[tokio::test]
async fn activation_refuses_unacknowledged_or_missing_startup_and_sql_retains_original_command() {
    checked(|store, _| async move {
        let version = ready(&store).await;
        let allocation = store
            .create_template_allocation(
                version.pin.template,
                version.pin.version,
                &startup_profile(),
                "bound",
            )
            .await
            .unwrap();
        let startup = allocation.startup.as_ref().unwrap();
        let target = startup.target;
        for statement in [
            "UPDATE sandbox_startups SET execution_id=? WHERE target_id=?",
            "UPDATE sandbox_startups SET binding_sha256=? WHERE target_id=?",
        ] {
            assert!(
                sqlx::query(statement)
                    .bind(Uuid::new_v4().to_string())
                    .bind(target.to_string())
                    .execute(&store.pool)
                    .await
                    .is_err()
            );
        }
        assert!(
            sqlx::query("DELETE FROM sandbox_startups WHERE target_id=?")
                .bind(target.to_string())
                .execute(&store.pool)
                .await
                .is_err()
        );
        assert!(
            sqlx::query("UPDATE executions SET spec='{}' WHERE id=?")
                .bind(startup.execution.to_string())
                .execute(&store.pool)
                .await
                .is_err()
        );
        assert!(
            sqlx::query("UPDATE sandbox_startups SET acknowledged=1 WHERE target_id=?")
                .bind(target.to_string())
                .execute(&store.pool)
                .await
                .is_err()
        );
        store.begin_rootfs_restoration(target).await.unwrap();
        let copy = allocations::copied(&allocation);
        store
            .record_rootfs_materialization(target, &copy)
            .await
            .unwrap();
        assert_eq!(
            store
                .activate_rootfs_restoration(target, &copy.handle)
                .await
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
        assert!(
            !store
                .rootfs_restoration(target)
                .await
                .unwrap()
                .unwrap()
                .active
        );
        assert_eq!(
            store
                .operation(allocation.restoration.request.restoration)
                .await
                .unwrap()
                .state,
            OperationState::Running
        );
        // Synthetic acknowledgement cannot authorize a foreign payload identity.
        sqlx::query("UPDATE sandbox_startups SET dispatched=1,acknowledged=1 WHERE target_id=?")
            .bind(target.to_string())
            .execute(&store.pool)
            .await
            .unwrap();
        let mut foreign = store.execution(startup.execution).await.unwrap().execution;
        foreign.id = Uuid::new_v4();
        foreign.state = ExecutionState::Running;
        foreign.started_at = Some(Utc::now());
        foreign.cleanup = CleanupState::Pending;
        sqlx::query("UPDATE executions SET state='running',payload=? WHERE id=?")
            .bind(encode(&foreign).unwrap())
            .bind(startup.execution.to_string())
            .execute(&store.pool)
            .await
            .unwrap();
        assert_eq!(
            store
                .activate_rootfs_restoration(target, &copy.handle)
                .await
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
        sqlx::raw_sql("DROP TRIGGER sandbox_startup_retained")
            .execute(&store.pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM sandbox_startups WHERE target_id=?")
            .bind(target.to_string())
            .execute(&store.pool)
            .await
            .unwrap();
        assert_eq!(
            store
                .activate_rootfs_restoration(target, &copy.handle)
                .await
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
        assert_eq!(
            store.template_allocation(target).await.unwrap_err().code,
            ErrorCode::Conflict
        );
    })
    .await;
}

#[tokio::test]
async fn schema24_upgrade_preserves_existing_targets_without_inventing_startup_executions() {
    checked(|store,path|async move {
        let version=allocations::ready(&store).await;
        let target=store.create_template_allocation(version.pin.template,version.pin.version,&profile(),"before").await.unwrap();
        assert!(target.startup.is_none());
        sqlx::raw_sql("DROP TABLE desktop_workspace_generations;DROP TABLE execution_output_acks;DROP TABLE sandbox_pool_slots;DROP TABLE sandbox_pools;DROP TABLE sandbox_batch_members;DROP TABLE sandbox_batches;DROP TRIGGER volume_snapshot_restore_lease_fence;DROP TRIGGER volume_snapshot_restore_source_fence;DROP TABLE volume_snapshot_restore_slots;DROP TABLE volume_snapshot_restorations;DROP TRIGGER volume_snapshot_dispatch_required;DROP TABLE volume_snapshot_dispatches;DROP TABLE managed_volume_attachments;DROP TABLE managed_volumes;DROP TRIGGER sandbox_startup_execution_identity;DROP TRIGGER sandbox_startup_execution_started;DROP TABLE sandbox_startups;UPDATE meta SET value='24' WHERE key='schema_version'").execute(&store.pool).await.unwrap();
        store.close().await;
        let reopened=Store::open(&path).await.unwrap();
        let outcome=AssertUnwindSafe(async {
            let kept=reopened.create_template_allocation(version.pin.template,version.pin.version,&profile(),"before").await.unwrap();
            assert_eq!(kept.restoration.request.target.id,target.restoration.request.target.id);
            assert!(kept.startup.is_none());
            assert!(reopened.execution_work(kept.restoration.request.target.id).await.unwrap().is_empty());
            let schema: String=sqlx::query_scalar("SELECT value FROM meta WHERE key='schema_version'").fetch_one(&reopened.pool).await.unwrap();
            assert_eq!(schema,crate::SQLITE_SCHEMA_VERSION.to_string());
        }).catch_unwind().await;
        reopened.close().await;
        if let Err(error)=outcome { std::panic::resume_unwind(error); }
    }).await;
}
