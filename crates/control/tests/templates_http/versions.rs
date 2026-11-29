use super::*;

#[tokio::test]
async fn template_version_pages_advance_without_crossing_the_requested_parent() {
    checked(|store, _| async move {
        let (_, snapshot, definition) = source(&store).await;
        let a = store.create_template("a", "a").await.unwrap();
        let b = store.create_template("b", "b").await.unwrap();
        for key in ["a1", "a2", "a3"] {
            store
                .create_template_version(a.id, snapshot, &definition, None, &profile(), key)
                .await
                .unwrap();
        }
        let foreign = store
            .create_template_version(b.id, snapshot, &definition, None, &profile(), "b1")
            .await
            .unwrap();
        let app = api::router(store.clone(), ADMIN).unwrap();
        let path = format!("/v1/templates/{}/versions?limit=2", a.id);
        let (status, first) = call(&app, ADMIN, "GET", &path, None, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(first["items"].as_array().unwrap().len(), 2);
        let cursor = first["next_cursor"].as_str().unwrap();
        assert_eq!(first["items"][1]["id"], cursor);
        let (_, next) = call(
            &app,
            ADMIN,
            "GET",
            &format!("{path}&after={cursor}"),
            None,
            None,
        )
        .await;
        assert_eq!(next["items"].as_array().unwrap().len(), 1);
        assert!(next["next_cursor"].is_null());
        for value in first["items"]
            .as_array()
            .unwrap()
            .iter()
            .chain(next["items"].as_array().unwrap())
        {
            assert_eq!(value["template_id"], a.id.to_string());
        }
        assert_eq!(
            call(
                &app,
                ADMIN,
                "GET",
                &format!("/v1/templates/{}/versions/{}", a.id, foreign.pin.version),
                None,
                None
            )
            .await
            .0,
            StatusCode::NOT_FOUND
        );
        let (_, catalogs) = call(&app, ADMIN, "GET", "/v1/templates?limit=1", None, None).await;
        let cursor = catalogs["next_cursor"].as_str().unwrap();
        let (_, next) = call(
            &app,
            ADMIN,
            "GET",
            &format!("/v1/templates?limit=1&after={cursor}"),
            None,
            None,
        )
        .await;
        assert_ne!(next["items"][0]["id"], catalogs["items"][0]["id"]);
        assert!(next["next_cursor"].is_null());
    })
    .await;
}

#[tokio::test]
async fn publication_retry_survives_worker_retirement_and_closure_remains_positive() {
    checked(|store, _| async move {
        let (_, snapshot, definition) = source(&store).await;
        let mut registration = WorkerRegistration {
            id: Uuid::new_v4(),
            endpoint: "http://127.0.0.1:1".into(),
            token: "template-http-private-worker-token-0123456789".into(),
            heartbeat: Utc::now(),
            profiles: vec![profile()],
        };
        store.register_worker(&registration).await.unwrap();
        let app = api::router(store.clone(), ADMIN).unwrap();
        let (_, catalog) = call(
            &app,
            ADMIN,
            "POST",
            "/v1/templates",
            Some(json!({"name":"published"})),
            Some("catalog"),
        )
        .await;
        let template: Uuid = serde_json::from_value(catalog["template"]["id"].clone()).unwrap();
        let request =
            json!({"snapshot_id":snapshot,"definition":definition,"expected_current":null});
        let path = format!("/v1/templates/{template}/versions");
        let (status, created) = call(
            &app,
            ADMIN,
            "POST",
            &path,
            Some(request.clone()),
            Some("publish"),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(created["version"]["state"], "pending");
        let version: Uuid = serde_json::from_value(created["version"]["id"].clone()).unwrap();
        registration.heartbeat = Utc::now() - chrono::Duration::minutes(5);
        store.register_worker(&registration).await.unwrap();
        assert_eq!(
            call(
                &app,
                ADMIN,
                "POST",
                &path,
                Some(request.clone()),
                Some("publish")
            )
            .await
            .1,
            created
        );
        let mut changed = request.clone();
        changed["definition"]["defaults"]["ttl_seconds"] = json!(1);
        assert_eq!(
            call(&app, ADMIN, "POST", &path, Some(changed), Some("publish"))
                .await
                .0,
            StatusCode::CONFLICT
        );
        assert_eq!(
            call(
                &app,
                ADMIN,
                "POST",
                &path,
                Some(request),
                Some("new-request")
            )
            .await
            .0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        let value = store.begin_template_publication(version).await.unwrap();
        store
            .template_reconciliation_error(
                version,
                &ApiError::new(
                    ErrorCode::BackendUnavailable,
                    "PRIVATE_HOST_PATH and PRIVATE_NATIVE_GENERATION",
                ),
            )
            .await
            .unwrap();
        let detail = format!("{path}/{version}");
        let (_, public) = call(&app, ADMIN, "GET", &detail, None, None).await;
        let (_, op) = call(
            &app,
            ADMIN,
            "GET",
            &format!("/v1/operations/{}", value.pin.publication),
            None,
            None,
        )
        .await;
        for text in [public.to_string(), op.to_string()] {
            assert!(!text.contains("PRIVATE_"));
            for private in [
                "source_handle",
                "source_reference",
                "profile_ceiling",
                "receipt",
                "pin_request",
            ] {
                assert!(!text.contains(private));
            }
        }
        store
            .template_publication_ready(version, &observation(&value, RootfsPinPhase::Held))
            .await
            .unwrap();
        assert_eq!(
            call(&app, ADMIN, "GET", &detail, None, None).await.1["state"],
            "ready"
        );
        let (_, retire) = call(&app, ADMIN, "DELETE", &detail, None, Some("retire")).await;
        assert_eq!(retire["state"], "running");
        assert_eq!(
            call(&app, ADMIN, "DELETE", &detail, None, Some("retire"))
                .await
                .1,
            retire
        );
        assert!(store.delete_snapshot(snapshot, "not-closed").await.is_err());
        assert!(
            store
                .template_publication_ready(version, &observation(&value, RootfsPinPhase::Held))
                .await
                .is_err()
        );
        store
            .template_version_closed(version, &observation(&value, RootfsPinPhase::Closed))
            .await
            .unwrap();
        assert_eq!(
            call(&app, ADMIN, "GET", &detail, None, None).await.1["state"],
            "closed"
        );
        assert_eq!(
            call(
                &app,
                ADMIN,
                "GET",
                &format!("/v1/operations/{}", retire["id"].as_str().unwrap()),
                None,
                None
            )
            .await
            .1["state"],
            "succeeded"
        );
        store.delete_snapshot(snapshot, "closed").await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn stored_operation_kind_precedes_a_colliding_sandbox_uuid() {
    checked(|store, peer| async move {
        let (sandbox, _, _) = source(&store).await;
        let catalog = store.create_template("collision", "catalog").await.unwrap();
        let mut op = store.operation(catalog.create_operation).await.unwrap();
        op.resource_id = sandbox;
        sqlx::query("UPDATE templates SET id=? WHERE id=?")
            .bind(sandbox.to_string())
            .bind(catalog.id.to_string())
            .execute(&peer)
            .await
            .unwrap();
        sqlx::query("UPDATE operations SET resource_id=?,payload=? WHERE id=?")
            .bind(sandbox.to_string())
            .bind(serde_json::to_string(&op).unwrap())
            .bind(op.id.to_string())
            .execute(&peer)
            .await
            .unwrap();
        assert_eq!(
            store.sandbox(sandbox).await.unwrap().sandbox.id,
            store.template(sandbox).await.unwrap().id
        );
        let app = api::router(store.clone(), ADMIN).unwrap();
        let scoped = key(
            &store,
            KeyResources::Sandboxes([sandbox].into()),
            [KeyPermission::Read, KeyPermission::Templates],
        )
        .await;
        let plain = key(&store, KeyResources::All, [KeyPermission::Read]).await;
        let manager = key(
            &store,
            KeyResources::All,
            [KeyPermission::Read, KeyPermission::Templates],
        )
        .await;
        let path = format!("/v1/operations/{}", op.id);
        for token in [&scoped, &plain] {
            assert_eq!(
                call(&app, token, "GET", &path, None, None).await.0,
                StatusCode::FORBIDDEN
            );
        }
        assert_eq!(
            call(&app, &manager, "GET", &path, None, None).await.0,
            StatusCode::OK
        );
        assert_eq!(
            call(
                &app,
                &scoped,
                "GET",
                &format!("/v1/sandboxes/{sandbox}"),
                None,
                None
            )
            .await
            .0,
            StatusCode::OK
        );
    })
    .await;
}

#[tokio::test]
async fn older_content_only_ready_key_projects_unverified_and_keeps_exact_closure_identity() {
    checked(|store, peer| async move {
        let (_, snapshot, definition) = source(&store).await;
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
        store
            .begin_template_publication(value.pin.version)
            .await
            .unwrap();
        store
            .template_publication_ready(
                value.pin.version,
                &observation(&value, RootfsPinPhase::Held),
            )
            .await
            .unwrap();
        value.pin.defaults = None;
        let original = value.pin.fingerprint().unwrap();
        sqlx::raw_sql("DROP TRIGGER template_version_immutable")
            .execute(&peer)
            .await
            .unwrap();
        sqlx::query("UPDATE template_versions SET pin_request=?,pin_request_sha256=? WHERE id=?")
            .bind(serde_json::to_string(&value.pin).unwrap())
            .bind(&original)
            .bind(value.pin.version.to_string())
            .execute(&peer)
            .await
            .unwrap();
        let app = api::router(store.clone(), ADMIN).unwrap();
        let path = format!(
            "/v1/templates/{}/versions/{}",
            catalog.id, value.pin.version
        );
        let (_, public) = call(&app, ADMIN, "GET", &path, None, None).await;
        assert_eq!(public["state"], "legacy_unverified");
        assert_eq!(public["error"]["code"], "unsupported_capability");
        assert_eq!(
            store
                .template_version(value.pin.version)
                .await
                .unwrap()
                .pin
                .fingerprint()
                .unwrap(),
            original
        );
        call(&app, ADMIN, "DELETE", &path, None, Some("retire")).await;
        store
            .template_version_closed(
                value.pin.version,
                &observation(&value, RootfsPinPhase::Closed),
            )
            .await
            .unwrap();
        assert_eq!(
            call(&app, ADMIN, "GET", &path, None, None).await.1["state"],
            "closed"
        );
        assert_eq!(
            store
                .template_version(value.pin.version)
                .await
                .unwrap()
                .pin
                .fingerprint()
                .unwrap(),
            original
        );
    })
    .await;
}
