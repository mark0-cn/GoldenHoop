//! Synthetic native replies with actual worker admission and SQLite restart.
use super::*;

#[tokio::test]
async fn startup_template_artifacts_use_registered_storage_and_live_backend_without_replaying_admission()
 {
    checked(|w, backend, _, _| async move {
        backend.startup_capable.store(true, Ordering::SeqCst);
        backend.startup_evidence.store(true, Ordering::SeqCst);
        assert!(profile().capabilities.contains(&Capability::Artifacts));
        assert!(
            !backend
                .profile_snapshot()
                .await
                .capabilities
                .contains(&Capability::Artifacts)
        );
        let mut defaults = CreateSandbox::new(profile().id, "sha256:synthetic-template-image");
        defaults.required_capabilities.insert(Capability::Artifacts);
        let published = version_with_startup(
            &w.store,
            defaults.clone(),
            Some(CommandSpec::new(["sh", "-c", "exec sleep 300"])),
        )
        .await;
        w.reconcile_template(published.pin.version).await.unwrap();
        assert_eq!(
            w.store
                .template_version(published.pin.version)
                .await
                .unwrap()
                .phase,
            goldenhoop_store::TemplateVersionPhase::Ready
        );
        let original = w
            .admit_template_allocation(
                published.pin.template,
                published.pin.version,
                "with-storage",
            )
            .await
            .unwrap();
        assert!(
            w.store
                .sandbox(original.sandbox.id)
                .await
                .unwrap()
                .request
                .required_capabilities
                .contains(&Capability::Artifacts)
        );
        let mut without_storage = worker(w.store.clone(), backend.clone(), w.artifacts.clone());
        Arc::get_mut(&mut without_storage)
            .unwrap()
            .registration
            .profiles[0]
            .capabilities
            .remove(&Capability::Artifacts);
        let retry = without_storage
            .admit_template_allocation(
                published.pin.template,
                published.pin.version,
                "with-storage",
            )
            .await
            .unwrap();
        assert_eq!(retry.sandbox.id, original.sandbox.id);
        assert_eq!(retry.startup.unwrap().id, original.startup.unwrap().id);
        let verifications = backend.verifications.load(Ordering::SeqCst);
        assert_eq!(
            without_storage
                .admit_template_allocation(
                    published.pin.template,
                    published.pin.version,
                    "without-storage"
                )
                .await
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedCapability
        );
        assert_eq!(backend.verifications.load(Ordering::SeqCst), verifications);
        let refused = version_with_startup(
            &w.store,
            defaults,
            Some(CommandSpec::new(["sh", "-c", "exec sleep 300"])),
        )
        .await;
        without_storage
            .reconcile_template(refused.pin.version)
            .await
            .unwrap();
        assert_eq!(
            w.store
                .template_version(refused.pin.version)
                .await
                .unwrap()
                .phase,
            goldenhoop_store::TemplateVersionPhase::Closed
        );
        assert_eq!(backend.verifications.load(Ordering::SeqCst), verifications);
    })
    .await;
}

#[tokio::test]
async fn startup_publication_and_new_allocation_require_fresh_original_content_evidence_but_exact_retry_keeps_identity()
 {
    checked(|w, backend, _, _| async move {
        backend.startup_capable.store(true, Ordering::SeqCst);
        let request = || CreateSandbox::new(profile().id, "sha256:synthetic-template-image");
        let startup = || Some(CommandSpec::new(["sh", "-c", "exec sleep 300"]));
        let refused = version_with_startup(&w.store, request(), startup()).await;
        w.reconcile_template(refused.pin.version).await.unwrap();
        assert_eq!(
            w.store
                .template_version(refused.pin.version)
                .await
                .unwrap()
                .phase,
            goldenhoop_store::TemplateVersionPhase::Closed
        );
        assert_eq!(
            w.store
                .operation(refused.pin.publication)
                .await
                .unwrap()
                .error
                .unwrap()
                .code,
            ErrorCode::UnsupportedCapability
        );
        backend.startup_evidence.store(true, Ordering::SeqCst);
        let accepted = version_with_startup(&w.store, request(), startup()).await;
        w.reconcile_template(accepted.pin.version).await.unwrap();
        backend.startup_evidence.store(false, Ordering::SeqCst);
        assert_eq!(
            w.admit_template_allocation(accepted.pin.template, accepted.pin.version, "original")
                .await
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedCapability
        );
        assert!(
            w.store
                .prior_template_allocation(accepted.pin.template, accepted.pin.version, "original")
                .await
                .unwrap()
                .is_none()
        );
        backend.startup_evidence.store(true, Ordering::SeqCst);
        let original = w
            .admit_template_allocation(accepted.pin.template, accepted.pin.version, "original")
            .await
            .unwrap();
        backend.startup_capable.store(false, Ordering::SeqCst);
        backend.startup_evidence.store(false, Ordering::SeqCst);
        let retry = w
            .admit_template_allocation(accepted.pin.template, accepted.pin.version, "original")
            .await
            .unwrap();
        assert_eq!(original.sandbox.id, retry.sandbox.id);
        assert_eq!(original.startup.unwrap().id, retry.startup.unwrap().id);
    })
    .await;
}

#[tokio::test]
async fn public_allocation_reaches_the_authenticated_actual_worker_router_and_preserves_native_refusals()
 {
    use axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    };
    use tower::ServiceExt;

    checked(|w, backend, _, _| async move {
        let version = version(&w.store).await;
        w.reconcile_template(version.pin.version).await.unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut registration = w.registration.clone();
        registration.endpoint = format!("http://{}", listener.local_addr().unwrap());
        w.store.register_worker(&registration).await.unwrap();
        let router = w.router().unwrap();
        let (shutdown, stop) = tokio::sync::oneshot::channel();
        let mut server = tokio::spawn(async move {
            axum::serve(listener, router)
                .with_graceful_shutdown(async {
                    let _ = stop.await;
                })
                .await
                .unwrap();
        });
        let outcome = AssertUnwindSafe(async {
            let bootstrap = "allocation-router-fixture-bootstrap-token-0123456789";
            let api = crate::api::router(w.store.clone(), bootstrap).unwrap();
            let request = |key: &str| {
                Request::builder()
                    .method("POST")
                    .uri(format!(
                        "/v1/templates/{}/allocations",
                        version.pin.template
                    ))
                    .header("authorization", format!("Bearer {bootstrap}"))
                    .header("content-type", "application/json")
                    .header("idempotency-key", key)
                    .body(Body::from(
                        serde_json::to_vec(&AllocateTemplateVersion {
                            version_id: version.pin.version,
                        })
                        .unwrap(),
                    ))
                    .unwrap()
            };
            let response = api
                .clone()
                .oneshot(request("original-route"))
                .await
                .unwrap();
            let status = response.status();
            let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
            assert_eq!(
                status,
                StatusCode::ACCEPTED,
                "{}",
                String::from_utf8_lossy(&bytes)
            );
            let accepted: TemplateAllocation = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(accepted.version_id, version.pin.version);
            assert_eq!(accepted.version_sha256, version.pin.version_sha256);
            assert_eq!(accepted.operation.resource_id, accepted.sandbox.id);
            let response = api
                .clone()
                .oneshot(request("original-route"))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::ACCEPTED);
            let retry: TemplateAllocation =
                serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap())
                    .unwrap();
            assert_eq!(retry.sandbox.id, accepted.sandbox.id);
            assert_eq!(retry.operation.id, accepted.operation.id);
            assert_eq!(backend.verifications.load(Ordering::SeqCst), 2);
            backend.inspected_verified.store(true, Ordering::SeqCst);
            let response = api.oneshot(request("refused-route")).await.unwrap();
            assert_eq!(response.status(), StatusCode::CONFLICT);
            let error: ApiError =
                serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap())
                    .unwrap();
            assert_eq!(error.code, ErrorCode::InvalidState);
            assert!(!error.message.contains("pin"));
            assert!(
                w.store
                    .prior_template_allocation(
                        version.pin.template,
                        version.pin.version,
                        "refused-route"
                    )
                    .await
                    .unwrap()
                    .is_none()
            );
        })
        .catch_unwind()
        .await;
        let _ = shutdown.send(());
        if tokio::time::timeout(Duration::from_secs(3), &mut server)
            .await
            .is_err()
        {
            server.abort();
            let _ = server.await;
        }
        if let Err(error) = outcome {
            std::panic::resume_unwind(error);
        }
    })
    .await;
}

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
