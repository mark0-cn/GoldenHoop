//! Actual SQLite transactions, concurrency, reopen and migration. Native pin
//! observations are synthetic; these tests do not prove IPC or guest behavior.
use super::*;
use futures_util::FutureExt;
use goldenhoop_runtime::{RootfsPinObservation, RootfsPinPhase};
use std::{collections::BTreeSet, future::Future, panic::AssertUnwindSafe, path::PathBuf};
mod allocations;
mod startup_dispatch;
mod startups;

fn profile() -> RuntimeProfile {
    RuntimeProfile {
        id: "template-store-fixture".into(),
        placement: Placement::Local,
        isolation: Isolation::Firecracker,
        availability: Availability::Available,
        capabilities: BTreeSet::from([
            Capability::Commands,
            Capability::Files,
            Capability::Pause,
            Capability::NetworkIsolation,
            Capability::RootfsSnapshot,
            Capability::MemorySnapshot,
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

#[tokio::test]
async fn reconciliation_errors_retain_source_and_cannot_regress_success_or_permanent_closure() {
    checked(|store, _| async move {
        let (snapshot, definition) = snapshot(&store, SnapshotKind::Rootfs).await;
        let catalog = store.create_template("errors", "catalog").await.unwrap();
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
        let unavailable = ApiError::new(
            ErrorCode::BackendUnavailable,
            "synthetic missing original driver",
        );
        store
            .template_reconciliation_error(value.pin.version, &unavailable)
            .await
            .unwrap();
        let pending = store.template_version(value.pin.version).await.unwrap();
        assert_eq!(pending.phase, TemplateVersionPhase::Pending);
        assert!(pending.source_reserved);
        assert_eq!(
            store.operation(value.pin.publication).await.unwrap().state,
            OperationState::Pending
        );
        store
            .begin_template_publication(value.pin.version)
            .await
            .unwrap();
        store
            .template_reconciliation_error(value.pin.version, &unavailable)
            .await
            .unwrap();
        assert_eq!(
            store
                .template_version(value.pin.version)
                .await
                .unwrap()
                .phase,
            TemplateVersionPhase::Unknown
        );
        assert_eq!(
            store.operation(value.pin.publication).await.unwrap().state,
            OperationState::Running
        );
        store
            .template_publication_ready(
                value.pin.version,
                &observed(&value, RootfsPinPhase::Held, true),
            )
            .await
            .unwrap();
        store
            .template_reconciliation_error(value.pin.version, &unavailable)
            .await
            .unwrap();
        store
            .fail_template_publication(value.pin.version, &unavailable)
            .await
            .unwrap();
        let ready = store.template_version(value.pin.version).await.unwrap();
        assert_eq!(ready.phase, TemplateVersionPhase::Ready);
        assert!(ready.error.is_none());
        assert_eq!(
            store.operation(value.pin.publication).await.unwrap().state,
            OperationState::Succeeded
        );
        let retire = store
            .retire_template_version(value.pin.version, "retire")
            .await
            .unwrap();
        store
            .template_reconciliation_error(value.pin.version, &unavailable)
            .await
            .unwrap();
        assert_eq!(
            store.operation(retire.id).await.unwrap().state,
            OperationState::Running
        );
        assert_eq!(
            store.operation(value.pin.publication).await.unwrap().state,
            OperationState::Succeeded
        );
        store
            .template_version_closed(
                value.pin.version,
                &observed(&value, RootfsPinPhase::Closed, false),
            )
            .await
            .unwrap();
        store
            .template_reconciliation_error(value.pin.version, &unavailable)
            .await
            .unwrap();
        store
            .fail_template_publication(value.pin.version, &unavailable)
            .await
            .unwrap();
        let closed = store.template_version(value.pin.version).await.unwrap();
        assert_eq!(closed.phase, TemplateVersionPhase::Closed);
        assert!(!closed.source_reserved);
        assert_eq!(
            store.operation(retire.id).await.unwrap().state,
            OperationState::Succeeded
        );
    })
    .await;
}

#[tokio::test]
async fn legacy_content_only_pin_remains_readable_and_closable_without_rebinding_or_becoming_ready()
{
    checked(|store, _| async move {
        let (snapshot, definition) = snapshot(&store, SnapshotKind::Rootfs).await;
        let catalog = store.create_template("legacy", "catalog").await.unwrap();
        let mut value = store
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
        value.pin.defaults = None;
        let original_sha = value.pin.fingerprint().unwrap();
        // Reconstruct an earlier persisted private record, never a production edit.
        sqlx::raw_sql("DROP TRIGGER template_version_immutable")
            .execute(&store.pool)
            .await
            .unwrap();
        sqlx::query("UPDATE template_versions SET pin_request=?,pin_request_sha256=? WHERE id=?")
            .bind(encode(&value.pin).unwrap())
            .bind(&original_sha)
            .bind(value.pin.version.to_string())
            .execute(&store.pool)
            .await
            .unwrap();
        let legacy = store
            .begin_template_publication(value.pin.version)
            .await
            .unwrap();
        assert!(legacy.pin.defaults.is_none());
        assert_eq!(legacy.pin.fingerprint().unwrap(), original_sha);
        assert_eq!(
            store
                .template_publication_ready(
                    value.pin.version,
                    &observed(&legacy, RootfsPinPhase::Held, true)
                )
                .await
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedCapability
        );
        store
            .retire_template_version(value.pin.version, "legacy-retire")
            .await
            .unwrap();
        store
            .template_version_closed(
                value.pin.version,
                &observed(&legacy, RootfsPinPhase::Closed, false),
            )
            .await
            .unwrap();
        let closed = store.template_version(value.pin.version).await.unwrap();
        assert_eq!(closed.phase, TemplateVersionPhase::Closed);
        assert!(closed.pin.defaults.is_none());
        assert_eq!(closed.pin.fingerprint().unwrap(), original_sha);
        assert_eq!(
            store
                .create_template_allocation(
                    legacy.pin.template,
                    legacy.pin.version,
                    &profile(),
                    "legacy-allocation"
                )
                .await
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedCapability
        );
        store.delete_snapshot(snapshot, "collected").await.unwrap();
    })
    .await;
}
async fn checked<F, Fut>(test: F)
where
    F: FnOnce(Store, PathBuf) -> Fut,
    Fut: Future<Output = ()>,
{
    let directory = tempfile::Builder::new()
        .prefix("gh-template-catalog-")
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
async fn source(store: &Store) -> (Sandbox, RuntimeHandle) {
    let request = CreateSandbox::new(profile().id, "sha256:synthetic-template-image");
    let created = store
        .create_sandbox(&profile(), &request, &Uuid::new_v4().to_string())
        .await
        .unwrap();
    let mut row = store.sandbox(created.sandbox.id).await.unwrap();
    row.sandbox.state = SandboxState::Starting;
    store.observe(row.clone()).await.unwrap();
    row.sandbox.state = SandboxState::Running;
    let handle = RuntimeHandle {
        sandbox_id: row.sandbox.id,
        profile: row.sandbox.profile.clone(),
        backend_ref: format!("synthetic-source-{}", Uuid::new_v4()),
    };
    row.handle = Some(handle.clone());
    store.observe(row.clone()).await.unwrap();
    (row.sandbox, handle)
}
async fn snapshot(store: &Store, kind: SnapshotKind) -> (Uuid, TemplateDefinition) {
    let (source, handle) = source(store).await;
    let created = store
        .create_snapshot(
            &profile(),
            source.id,
            &CreateSnapshot { kind },
            &Uuid::new_v4().to_string(),
        )
        .await
        .unwrap();
    let id = created.snapshot.id;
    store.begin_snapshot_capture(id, &handle).await.unwrap();
    if kind == SnapshotKind::Rootfs {
        store.rootfs_source_released(id, &handle).await.unwrap();
    }
    let roles = if kind == SnapshotKind::Rootfs {
        vec!["disk"]
    } else {
        vec!["disk", "memory", "state"]
    };
    let manifest = SnapshotManifest {
        format_version: 1,
        id,
        source_sandbox_id: source.id,
        kind,
        driver: source.profile.clone(),
        architecture: "x86_64".into(),
        image_digest: source.image.clone(),
        objects: roles
            .into_iter()
            .map(|role| (role.into(), format!("sha256:{}", "d".repeat(64))))
            .collect(),
        runtime_version: "synthetic-template-fixture-v1".into(),
        created_at: created.snapshot.created_at,
    };
    store
        .snapshot_capture_ready(
            id,
            &handle,
            &manifest,
            &serde_json::json!({"synthetic_capture":id}),
        )
        .await
        .unwrap();
    let defaults = CreateSandbox::new(source.profile, source.image);
    (
        id,
        TemplateDefinition {
            defaults,
            startup: None,
        },
    )
}
fn observed(
    value: &StoredTemplateVersion,
    phase: RootfsPinPhase,
    verified: bool,
) -> RootfsPinObservation {
    RootfsPinObservation {
        request_sha256: value.pin.fingerprint().unwrap(),
        manifest: value.pin.manifest.clone(),
        phase,
        content_verified: verified,
        startup: (phase == RootfsPinPhase::Held && value.definition.definition.startup.is_some())
            .then(|| goldenhoop_runtime::RootfsStartupEvidence {
                request_sha256: value.pin.fingerprint().unwrap(),
                boot_sha256: "b".repeat(64),
                task_ownership: TaskOwnershipInfo {
                    protocol: 1,
                    rooted_cgroup2: true,
                    max_parallel_commands: 4,
                },
            }),
        receipt: serde_json::json!({"synthetic_native_pin":value.pin.version}),
    }
}
async fn close(store: &Store, version: &StoredTemplateVersion) {
    store
        .template_version_closed(
            version.pin.version,
            &observed(version, RootfsPinPhase::Closed, false),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn publication_reserves_source_normalizes_complete_intent_and_replays_exact_ids_after_reopen()
{
    checked(|store, path| async move {
        let (snapshot, definition) = snapshot(&store, SnapshotKind::Rootfs).await;
        let catalog = store
            .create_template("  workspace  ", "catalog")
            .await
            .unwrap();
        assert_eq!(catalog.name, "workspace");
        assert_eq!(
            store
                .create_template("workspace", "catalog")
                .await
                .unwrap()
                .id,
            catalog.id
        );
        let version = store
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
        assert_eq!(version.phase, TemplateVersionPhase::Pending);
        assert!(!version.dispatched && version.source_reserved);
        assert_eq!(
            version.pin.version_sha256,
            version.definition.fingerprint().unwrap()
        );
        assert_eq!(
            store
                .delete_snapshot(snapshot, "blocked")
                .await
                .unwrap_err()
                .code,
            ErrorCode::InvalidState
        );
        let mut changed = definition.clone();
        changed.defaults.resources.pids += 1;
        assert_eq!(
            store
                .create_template_version(
                    catalog.id,
                    snapshot,
                    &changed,
                    None,
                    &profile(),
                    "version"
                )
                .await
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
        let original_pin = version.pin.fingerprint().unwrap();
        store.close().await;
        let reopened = Store::open(&path).await.unwrap();
        let retry = reopened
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
        assert_eq!(retry.pin.fingerprint().unwrap(), original_pin);
        reopened
            .begin_template_publication(retry.pin.version)
            .await
            .unwrap();
        let ready = reopened
            .template_publication_ready(
                retry.pin.version,
                &observed(&retry, RootfsPinPhase::Held, true),
            )
            .await
            .unwrap();
        assert_eq!(ready.phase, TemplateVersionPhase::Ready);
        assert_eq!(
            reopened.template(catalog.id).await.unwrap().current_version,
            Some(ready.pin.version)
        );
        assert_eq!(
            reopened
                .operation(ready.pin.publication)
                .await
                .unwrap()
                .state,
            OperationState::Succeeded
        );
        reopened.close().await;
    })
    .await;
}

#[tokio::test]
async fn undispatched_cancellation_needs_permanent_closure_and_closed_keys_survive_source_gc() {
    checked(|store, _| async move {
        let (snapshot, definition) = snapshot(&store, SnapshotKind::Rootfs).await;
        let catalog = store.create_template("cancel", "catalog").await.unwrap();
        let version = store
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
        let retired = store
            .retire_template_version(version.pin.version, "retire")
            .await
            .unwrap();
        assert_eq!(retired.state, OperationState::Running);
        assert_eq!(
            store
                .operation(version.pin.publication)
                .await
                .unwrap()
                .state,
            OperationState::Cancelled
        );
        assert!(
            store
                .template_version(version.pin.version)
                .await
                .unwrap()
                .source_reserved
        );
        assert!(
            store
                .template_publication_ready(
                    version.pin.version,
                    &observed(&version, RootfsPinPhase::Held, true)
                )
                .await
                .is_err()
        );
        assert!(
            store
                .template_version_closed(
                    version.pin.version,
                    &observed(&version, RootfsPinPhase::Held, false)
                )
                .await
                .is_err()
        );
        assert_eq!(
            store
                .delete_snapshot(snapshot, "blocked")
                .await
                .unwrap_err()
                .code,
            ErrorCode::InvalidState
        );
        close(&store, &version).await;
        assert_eq!(
            store.operation(retired.id).await.unwrap().state,
            OperationState::Succeeded
        );
        let source = store.snapshot(snapshot).await.unwrap().source_handle;
        store.delete_snapshot(snapshot, "collect").await.unwrap();
        store
            .begin_snapshot_collection(snapshot, &source)
            .await
            .unwrap();
        store
            .complete_snapshot_collection(snapshot, &source, None)
            .await
            .unwrap();
        let retry = store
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
        assert_eq!(retry.pin.version, version.pin.version);
        assert_eq!(retry.phase, TemplateVersionPhase::Closed);
        close(&store, &version).await;
        assert!(
            store
                .begin_template_publication(version.pin.version)
                .await
                .is_err()
        );
        assert!(
            store
                .template_publication_ready(
                    version.pin.version,
                    &observed(&version, RootfsPinPhase::Held, true)
                )
                .await
                .is_err()
        );
        assert_eq!(
            store
                .create_template_version(
                    catalog.id,
                    snapshot,
                    &definition,
                    None,
                    &profile(),
                    "fresh"
                )
                .await
                .unwrap_err()
                .code,
            ErrorCode::InvalidState
        );
    })
    .await;
}

#[tokio::test]
async fn concurrent_same_parent_publications_have_one_current_and_one_retained_original_close() {
    checked(|store, path| async move {
        let (snapshot, definition) = snapshot(&store, SnapshotKind::Rootfs).await;
        let catalog = store
            .create_template("concurrent", "catalog")
            .await
            .unwrap();
        let a = store
            .create_template_version(catalog.id, snapshot, &definition, None, &profile(), "a")
            .await
            .unwrap();
        let b = store
            .create_template_version(catalog.id, snapshot, &definition, None, &profile(), "b")
            .await
            .unwrap();
        store
            .begin_template_publication(a.pin.version)
            .await
            .unwrap();
        store
            .begin_template_publication(b.pin.version)
            .await
            .unwrap();
        let a_observed = observed(&a, RootfsPinPhase::Held, true);
        let b_observed = observed(&b, RootfsPinPhase::Held, true);
        let peer = Store::open(&path).await.unwrap();
        let (a, b) = tokio::join!(
            store.template_publication_ready(a.pin.version, &a_observed),
            peer.template_publication_ready(b.pin.version, &b_observed)
        );
        peer.close().await;
        let (a, b) = (a.unwrap(), b.unwrap());
        let (winner, loser) = if a.phase == TemplateVersionPhase::Ready {
            (a, b)
        } else {
            (b, a)
        };
        assert_eq!(winner.phase, TemplateVersionPhase::Ready);
        assert_eq!(loser.phase, TemplateVersionPhase::Retiring);
        assert!(loser.source_reserved && loser.retire_operation.is_some());
        assert_eq!(
            store.operation(loser.pin.publication).await.unwrap().state,
            OperationState::Failed
        );
        assert_eq!(
            store.template(catalog.id).await.unwrap().current_version,
            Some(winner.pin.version)
        );
        close(&store, &loser).await;
        assert_eq!(
            store
                .delete_snapshot(snapshot, "winner-still-holds")
                .await
                .unwrap_err()
                .code,
            ErrorCode::InvalidState
        );
        store
            .retire_template_version(winner.pin.version, "retire-winner")
            .await
            .unwrap();
        close(&store, &winner).await;
        store
            .delete_snapshot(snapshot, "both-closed")
            .await
            .unwrap();
    })
    .await;
}

#[tokio::test]
async fn snapshot_delete_and_publication_admission_cannot_both_win_the_same_source() {
    checked(|store, path| async move {
        let (snapshot, definition) = snapshot(&store, SnapshotKind::Rootfs).await;
        let catalog = store.create_template("race", "catalog").await.unwrap();
        let profile = profile();
        let peer = Store::open(&path).await.unwrap();
        let (publish, delete) = tokio::join!(
            store.create_template_version(
                catalog.id,
                snapshot,
                &definition,
                None,
                &profile,
                "publication"
            ),
            peer.delete_snapshot(snapshot, "delete"),
        );
        peer.close().await;
        match (publish, delete) {
            (Ok(version), Err(error)) => {
                assert_eq!(error.code, ErrorCode::InvalidState);
                assert!(version.source_reserved);
                assert_eq!(
                    store.snapshot(snapshot).await.unwrap().snapshot.state,
                    SnapshotState::Ready
                );
            }
            (Err(error), Ok(_)) => {
                assert_eq!(error.code, ErrorCode::InvalidState);
                assert!(store.template_version_work().await.unwrap().is_empty());
                assert_eq!(
                    store.snapshot(snapshot).await.unwrap().snapshot.state,
                    SnapshotState::Collecting
                );
            }
            result => panic!("source admission and deletion race returned {result:?}"),
        }
    })
    .await;
}

#[tokio::test]
async fn unknown_or_inspected_holds_preserve_usage_and_catalog_retirement_waits_for_every_close() {
    checked(|store, _| async move {
        let (snapshot, definition) = snapshot(&store, SnapshotKind::Rootfs).await;
        let catalog = store.create_template("unknown", "catalog").await.unwrap();
        let a = store
            .create_template_version(catalog.id, snapshot, &definition, None, &profile(), "a")
            .await
            .unwrap();
        let b = store
            .create_template_version(catalog.id, snapshot, &definition, None, &profile(), "b")
            .await
            .unwrap();
        store
            .begin_template_publication(a.pin.version)
            .await
            .unwrap();
        store
            .template_publication_unknown(
                a.pin.version,
                &ApiError::new(ErrorCode::BackendUnavailable, "synthetic lost native reply"),
            )
            .await
            .unwrap();
        assert_eq!(
            store.template_version(a.pin.version).await.unwrap().phase,
            TemplateVersionPhase::Unknown
        );
        assert!(
            store
                .template_publication_ready(
                    a.pin.version,
                    &observed(&a, RootfsPinPhase::Held, false)
                )
                .await
                .is_err()
        );
        let top = store.retire_template(catalog.id, "retire").await.unwrap();
        assert_eq!(top.state, OperationState::Running);
        assert_eq!(
            store
                .retire_template(catalog.id, "another-key")
                .await
                .unwrap()
                .id,
            top.id
        );
        assert!(
            store
                .create_template_version(
                    catalog.id,
                    snapshot,
                    &definition,
                    None,
                    &profile(),
                    "late"
                )
                .await
                .is_err()
        );
        close(&store, &a).await;
        assert_eq!(
            store.operation(top.id).await.unwrap().state,
            OperationState::Running
        );
        assert!(store.delete_snapshot(snapshot, "still-b").await.is_err());
        close(&store, &b).await;
        assert_eq!(
            store.operation(top.id).await.unwrap().state,
            OperationState::Succeeded
        );
        assert!(store.template(catalog.id).await.unwrap().retired);
        store.delete_snapshot(snapshot, "all-closed").await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn unsupported_startup_and_memory_sources_reserve_no_template_version_authority() {
    checked(|store, _| async move {
        let (rootfs, mut definition) = snapshot(&store, SnapshotKind::Rootfs).await;
        let catalog = store
            .create_template("unsupported", "catalog")
            .await
            .unwrap();
        definition.startup = Some(CommandSpec::new(["long-running-startup"]));
        assert_eq!(
            store
                .create_template_version(
                    catalog.id,
                    rootfs,
                    &definition,
                    None,
                    &profile(),
                    "startup"
                )
                .await
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedCapability
        );
        definition.startup = None;
        let (memory, memory_definition) = snapshot(&store, SnapshotKind::MemoryAndDisk).await;
        assert_eq!(
            store
                .create_template_version(
                    catalog.id,
                    memory,
                    &memory_definition,
                    None,
                    &profile(),
                    "memory"
                )
                .await
                .unwrap_err()
                .code,
            ErrorCode::InvalidState
        );
        assert!(store.template_version_work().await.unwrap().is_empty());
        store
            .delete_snapshot(rootfs, "no-version-holds")
            .await
            .unwrap();
    })
    .await;
}

#[tokio::test]
async fn frozen_intent_and_source_collection_backstops_preserve_corrupted_or_crossed_records() {
    checked(|store, _| async move {
        let (snapshot, definition) = snapshot(&store, SnapshotKind::Rootfs).await;
        let catalog = store.create_template("bound", "catalog").await.unwrap();
        let version = store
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
            .begin_template_publication(version.pin.version)
            .await
            .unwrap();
        let mut changed = observed(&version, RootfsPinPhase::Held, true);
        changed.manifest.created_at += chrono::Duration::seconds(1);
        assert_eq!(
            store
                .template_publication_ready(version.pin.version, &changed)
                .await
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
        assert!(
            sqlx::query("UPDATE snapshots SET state='collecting' WHERE id=?")
                .bind(snapshot.to_string())
                .execute(&store.pool)
                .await
                .is_err()
        );
        assert!(
            sqlx::query("UPDATE template_versions SET source_reserved=0 WHERE id=?")
                .bind(version.pin.version.to_string())
                .execute(&store.pool)
                .await
                .is_err()
        );
        assert!(
            sqlx::query("UPDATE template_versions SET pin_request='{}' WHERE id=?")
                .bind(version.pin.version.to_string())
                .execute(&store.pool)
                .await
                .is_err()
        );
        assert_eq!(
            store
                .template_version(version.pin.version)
                .await
                .unwrap()
                .pin
                .fingerprint()
                .unwrap(),
            version.pin.fingerprint().unwrap()
        );
        sqlx::raw_sql("DROP TRIGGER template_version_immutable")
            .execute(&store.pool)
            .await
            .unwrap();
        let mut pin = version.pin.clone();
        pin.version_sha256 = "f".repeat(64);
        sqlx::query("UPDATE template_versions SET pin_request=? WHERE id=?")
            .bind(encode(&pin).unwrap())
            .bind(version.pin.version.to_string())
            .execute(&store.pool)
            .await
            .unwrap();
        assert_eq!(
            store
                .template_version(version.pin.version)
                .await
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
        assert!(
            store
                .template_version_closed(
                    version.pin.version,
                    &observed(&version, RootfsPinPhase::Closed, false)
                )
                .await
                .is_err()
        );
        assert_eq!(
            store
                .delete_snapshot(snapshot, "corruption-keeps-reference")
                .await
                .unwrap_err()
                .code,
            ErrorCode::InvalidState
        );
    })
    .await;
}

#[tokio::test]
async fn active_content_reference_quota_does_not_count_closed_versions_as_live_holds() {
    checked(|store, _| async move {
        let (snapshot, definition) = snapshot(&store, SnapshotKind::Rootfs).await;
        let catalog = store.create_template("bounded", "catalog").await.unwrap();
        let mut versions = Vec::new();
        for index in 0..128 {
            versions.push(
                store
                    .create_template_version(
                        catalog.id,
                        snapshot,
                        &definition,
                        None,
                        &profile(),
                        &format!("version-{index}"),
                    )
                    .await
                    .unwrap(),
            );
        }
        assert_eq!(
            store
                .create_template_version(
                    catalog.id,
                    snapshot,
                    &definition,
                    None,
                    &profile(),
                    "too-many"
                )
                .await
                .unwrap_err()
                .code,
            ErrorCode::QuotaExceeded
        );
        store
            .retire_template_version(versions[0].pin.version, "retire-one")
            .await
            .unwrap();
        assert_eq!(
            store
                .create_template_version(
                    catalog.id,
                    snapshot,
                    &definition,
                    None,
                    &profile(),
                    "still-held"
                )
                .await
                .unwrap_err()
                .code,
            ErrorCode::QuotaExceeded
        );
        close(&store, &versions[0]).await;
        let next = store
            .create_template_version(
                catalog.id,
                snapshot,
                &definition,
                None,
                &profile(),
                "new-after-close",
            )
            .await
            .unwrap();
        assert_ne!(next.pin.version, versions[0].pin.version);
        assert_eq!(
            store
                .template_version(versions[0].pin.version)
                .await
                .unwrap()
                .phase,
            TemplateVersionPhase::Closed
        );
        assert!(
            store
                .begin_template_publication(versions[0].pin.version)
                .await
                .is_err()
        );
    })
    .await;
}

#[tokio::test]
async fn publishing_a_successor_and_retrying_an_old_ready_reply_never_rewinds_current_version() {
    checked(|store, _| async move {
        let (snapshot, definition) = snapshot(&store, SnapshotKind::Rootfs).await;
        let catalog = store.create_template("successor", "catalog").await.unwrap();
        let first = store
            .create_template_version(catalog.id, snapshot, &definition, None, &profile(), "first")
            .await
            .unwrap();
        store
            .begin_template_publication(first.pin.version)
            .await
            .unwrap();
        store
            .template_publication_ready(
                first.pin.version,
                &observed(&first, RootfsPinPhase::Held, true),
            )
            .await
            .unwrap();
        let mut definition = definition;
        definition.defaults.resources.pids = 64;
        let next = store
            .create_template_version(
                catalog.id,
                snapshot,
                &definition,
                Some(first.pin.version),
                &profile(),
                "next",
            )
            .await
            .unwrap();
        assert_ne!(next.pin.version_sha256, first.pin.version_sha256);
        assert_eq!(
            store
                .create_template_version(
                    catalog.id,
                    snapshot,
                    &definition,
                    None,
                    &profile(),
                    "next"
                )
                .await
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
        store
            .begin_template_publication(next.pin.version)
            .await
            .unwrap();
        store
            .template_publication_ready(
                next.pin.version,
                &observed(&next, RootfsPinPhase::Held, true),
            )
            .await
            .unwrap();
        store
            .template_publication_ready(
                first.pin.version,
                &observed(&first, RootfsPinPhase::Held, true),
            )
            .await
            .unwrap();
        assert_eq!(
            store.template(catalog.id).await.unwrap().current_version,
            Some(next.pin.version)
        );
        store
            .retire_template_version(first.pin.version, "retire-old")
            .await
            .unwrap();
        close(&store, &first).await;
        assert_eq!(
            store.template(catalog.id).await.unwrap().current_version,
            Some(next.pin.version)
        );
        assert_eq!(
            store.operation(first.pin.publication).await.unwrap().state,
            OperationState::Succeeded
        );
    })
    .await;
}

#[tokio::test]
async fn schema22_upgrade_preserves_original_rootfs_source_and_adds_transactional_reservations() {
    checked(|store, path| async move {
        use sqlx::Connection;
        let (snapshot, definition) = snapshot(&store, SnapshotKind::Rootfs).await;
        let before = store.snapshot(snapshot).await.unwrap();
        store.close().await;
        let mut connection = sqlx::SqliteConnection::connect_with(&sqlx::sqlite::SqliteConnectOptions::new().filename(&path)).await.unwrap();
        sqlx::raw_sql("DROP TABLE desktop_workspace_generations;DROP TABLE execution_output_acks;DROP TABLE sandbox_pool_slots;DROP TABLE sandbox_pools;DROP TABLE sandbox_batch_members;DROP TABLE sandbox_batches;DROP TRIGGER volume_snapshot_restore_lease_fence;DROP TRIGGER volume_snapshot_restore_source_fence;DROP TABLE volume_snapshot_restore_slots;DROP TABLE volume_snapshot_restorations;DROP TRIGGER volume_snapshot_dispatch_required;DROP TABLE volume_snapshot_dispatches;DROP TABLE managed_volume_attachments;DROP TABLE managed_volumes;DROP TRIGGER sandbox_startup_execution_identity;DROP TRIGGER sandbox_startup_execution_started;DROP TABLE sandbox_startups;DROP TRIGGER template_allocation_retirement_fence;DROP TRIGGER template_target_immutable;DROP TRIGGER template_target_release_permanent;DROP TABLE template_allocations;DROP TRIGGER template_source_collection_fence;DROP TABLE template_versions;DROP TABLE templates;UPDATE meta SET value='22' WHERE key='schema_version';")
            .execute(&mut connection).await.unwrap();
        connection.close().await.unwrap();
        let reopened = Store::open(&path).await.unwrap();
        let after = reopened.snapshot(snapshot).await.unwrap();
        assert_eq!(after.source_handle, before.source_handle);
        assert_eq!(after.runtime_reference, before.runtime_reference);
        assert_eq!(encode(&after.snapshot.manifest).unwrap(), encode(&before.snapshot.manifest).unwrap());
        let version: String = sqlx::query_scalar("SELECT value FROM meta WHERE key='schema_version'").fetch_one(&reopened.pool).await.unwrap();
        assert_eq!(version, crate::SQLITE_SCHEMA_VERSION.to_string());
        let catalog = reopened.create_template("upgraded", "catalog").await.unwrap();
        reopened.create_template_version(catalog.id, snapshot, &definition, None, &profile(), "version").await.unwrap();
        assert_eq!(reopened.delete_snapshot(snapshot, "protected").await.unwrap_err().code, ErrorCode::InvalidState);
        reopened.close().await;
    }).await;
}
