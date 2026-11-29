//! Synthetic native replies with actual worker admission and SQLite restart.
use super::*;

#[tokio::test]
async fn explicit_allocation_rechecks_original_native_hold_and_replays_target_after_retirement_and_worker_reopen()
 {
    checked(|w, backend, path, pools| async move {
        let value = version(&w.store).await;
        w.reconcile_template(value.pin.version).await.unwrap();
        let accepted = w
            .admit_template_allocation(value.pin.template, value.pin.version, "allocate")
            .await
            .unwrap();
        assert_eq!(accepted.version_id, value.pin.version);
        assert_eq!(accepted.version_sha256, value.pin.version_sha256);
        assert_eq!(accepted.operation.resource_id, accepted.sandbox.id);
        let stored = w
            .store
            .template_allocation(accepted.sandbox.id)
            .await
            .unwrap();
        assert!(!stored.restoration.dispatched && !stored.restoration.materialized);
        assert_eq!(backend.reservations.load(Ordering::SeqCst), 1);
        assert_eq!(backend.verifications.load(Ordering::SeqCst), 2);
        w.store
            .retire_template(value.pin.template, "retire")
            .await
            .unwrap();
        w.reconcile_template(value.pin.version).await.unwrap();
        assert_eq!(backend.closes.load(Ordering::SeqCst), 0);
        w.store.close().await;
        let store = Store::open(&path).await.unwrap();
        pools.lock().unwrap().push(store.clone());
        let reopened = worker(store, backend.clone(), w.artifacts.clone());
        backend.foreign.store(true, Ordering::SeqCst);
        let retry = reopened
            .admit_template_allocation(value.pin.template, value.pin.version, "allocate")
            .await
            .unwrap();
        assert_eq!(retry.sandbox.id, accepted.sandbox.id);
        assert_eq!(retry.operation.id, accepted.operation.id);
        assert_eq!(backend.verifications.load(Ordering::SeqCst), 2);
        assert_eq!(
            reopened
                .admit_template_allocation(value.pin.template, value.pin.version, "new")
                .await
                .unwrap_err()
                .code,
            ErrorCode::InvalidState
        );
    })
    .await;
}

#[tokio::test]
async fn closed_crossed_or_unverified_native_pin_cannot_admit_a_template_target() {
    checked(|w, backend, _, _| async move {
        let value = version(&w.store).await;
        w.reconcile_template(value.pin.version).await.unwrap();
        let baseline = w.store.list_sandboxes(None, 100).await.unwrap().items.len();
        backend.foreign.store(true, Ordering::SeqCst);
        assert_eq!(
            w.admit_template_allocation(value.pin.template, value.pin.version, "crossed")
                .await
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
        backend.foreign.store(false, Ordering::SeqCst);
        backend.unverified_hold.store(true, Ordering::SeqCst);
        assert_eq!(
            w.admit_template_allocation(value.pin.template, value.pin.version, "unverified")
                .await
                .unwrap_err()
                .code,
            ErrorCode::InvalidState
        );
        backend.unverified_hold.store(false, Ordering::SeqCst);
        backend.close_rootfs_pin(&value.pin).await.unwrap();
        assert_eq!(
            w.admit_template_allocation(value.pin.template, value.pin.version, "closed")
                .await
                .unwrap_err()
                .code,
            ErrorCode::InvalidState
        );
        assert_eq!(
            w.store.list_sandboxes(None, 100).await.unwrap().items.len(),
            baseline
        );
        assert!(
            w.store
                .prior_template_allocation(value.pin.template, value.pin.version, "closed")
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(backend.reservations.load(Ordering::SeqCst), 1);
    })
    .await;
}

#[tokio::test]
async fn retirement_during_native_allocation_verification_rolls_back_before_any_target_is_admitted()
{
    checked(|w, backend, _, _| async move {
        let value = version(&w.store).await;
        w.reconcile_template(value.pin.version).await.unwrap();
        let baseline = w.store.list_sandboxes(None, 100).await.unwrap().items.len();
        backend.hold.store(true, Ordering::SeqCst);
        let task_worker = w.clone();
        let (template, version) = (value.pin.template, value.pin.version);
        let task = tokio::spawn(async move {
            task_worker
                .admit_template_allocation(template, version, "race")
                .await
        });
        tokio::time::timeout(Duration::from_secs(5), backend.entered.notified())
            .await
            .unwrap();
        w.store
            .retire_template_version(version, "retire")
            .await
            .unwrap();
        backend.release.notify_one();
        assert_eq!(
            task.await.unwrap().unwrap_err().code,
            ErrorCode::InvalidState
        );
        assert_eq!(
            w.store.list_sandboxes(None, 100).await.unwrap().items.len(),
            baseline
        );
        assert!(
            w.store
                .prior_template_allocation(template, version, "race")
                .await
                .unwrap()
                .is_none()
        );
        w.reconcile_template(version).await.unwrap();
        assert_eq!(backend.closes.load(Ordering::SeqCst), 1);
    })
    .await;
}

#[tokio::test]
async fn pending_copy_requires_the_original_pin_but_an_acknowledged_independent_copy_survives_pin_closure()
 {
    checked(|w, backend, _, _| async move {
        let value = version(&w.store).await;
        w.reconcile_template(value.pin.version).await.unwrap();
        let accepted = w
            .admit_template_allocation(value.pin.template, value.pin.version, "copy")
            .await
            .unwrap();
        let target = accepted.sandbox.id;
        let r = w.store.rootfs_restoration(target).await.unwrap().unwrap();
        w.require_template_allocation_pin(&r, backend.as_ref())
            .await
            .unwrap();
        w.store.begin_rootfs_restoration(target).await.unwrap();
        let handle = RuntimeHandle {
            sandbox_id: target,
            profile: profile().id,
            backend_ref: format!("synthetic-independent-{target}"),
        };
        let copy = RootfsRestoreObservation {
            handle: handle.clone(),
            materialization: RootfsMaterialization {
                snapshot_id: r.request.snapshot_id,
                restoration: r.request.restoration,
                source: r.request.source.clone(),
                target: handle,
                request_sha256: r.request.fingerprint().unwrap(),
                receipt: serde_json::json!({"synthetic_independent_copy":target}),
            },
        };
        w.store
            .record_rootfs_materialization(target, &copy)
            .await
            .unwrap();
        backend.close_rootfs_pin(&value.pin).await.unwrap();
        assert_eq!(
            w.require_template_allocation_pin(&r, backend.as_ref())
                .await
                .unwrap_err()
                .code,
            ErrorCode::InvalidState
        );
        let independent = w.store.rootfs_restoration(target).await.unwrap().unwrap();
        w.require_template_allocation_pin(&independent, backend.as_ref())
            .await
            .unwrap();
    })
    .await;
}
