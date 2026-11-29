//! Target authority, original retries and public redaction with synthetic IO.
use super::*;

#[tokio::test]
async fn original_startup_is_target_scoped_and_private_reasons_are_redacted_from_every_result_view()
{
    checked(|store, _| async move {
        let (source, snapshot, mut definition) = source(&store).await;
        definition.startup = Some(CommandSpec::new(["sh", "-c", "exec sleep 300"]));
        let mut capable = profile();
        capable.capabilities.insert(Capability::TemplateStartup);
        let catalog = store.create_template("startup-status", "catalog").await.unwrap();
        let version = store.create_template_version(catalog.id, snapshot, &definition, None, &capable, "version").await.unwrap();
        store.begin_template_publication(version.pin.version).await.unwrap();
        store.template_publication_ready(version.pin.version, &observation(&version, RootfsPinPhase::Held)).await.unwrap();
        let allocation = store.create_template_allocation(catalog.id, version.pin.version, &capable, "original").await.unwrap();
        let target = allocation.restoration.request.target.id;
        let execution = allocation.startup.unwrap().execution;
        let app = api::router(store.clone(), ADMIN).unwrap();
        let read = key(&store, KeyResources::Sandboxes([target].into()), [KeyPermission::Read]).await;
        let execute = key(&store, KeyResources::Sandboxes([target].into()), [KeyPermission::Execute]).await;
        let source_key = key(&store, KeyResources::Sandboxes([source].into()), [KeyPermission::Read, KeyPermission::Execute]).await;
        let path = format!("/v1/sandboxes/{target}/template-allocation");
        let result_path = format!("/v1/executions/{execution}");
        for route in [&path, &result_path] {
            assert_eq!(call(&app, &source_key, "GET", route, None, None).await.0, StatusCode::FORBIDDEN);
            assert_eq!(call(&app, &read, "GET", route, None, None).await.0, StatusCode::OK);
        }
        let (_, original) = call(&app, &read, "GET", &path, None, None).await;
        assert_eq!(original["startup"]["id"], execution.to_string());
        assert_eq!(original["startup"]["sandbox_id"], target.to_string());
        assert_eq!(original["startup"]["state"], "pending");
        let cancel = format!("{result_path}/cancel");
        for token in [&read, &source_key] {
            assert_eq!(call(&app, token, "POST", &cancel, None, None).await.0, StatusCode::FORBIDDEN);
        }
        assert_eq!(call(&app, &execute, "POST", &cancel, None, None).await.0, StatusCode::ACCEPTED);
        let pending = store.execution(execution).await.unwrap().execution;
        store.persist_execution(&pending, &[
            ExecutionEvent { execution_id: execution, sequence: 1, timestamp: Utc::now(), kind: EventKind::Diagnostic,
                data: json!({"reason":"PRIVATE_NATIVE_TRANSPORT","reported_result":{"reason":"PRIVATE_NATIVE_PATH"}}) },
            ExecutionEvent { execution_id: execution, sequence: 2, timestamp: Utc::now(), kind: EventKind::Stdout,
                data: json!({"data_base64":"c3RhcnR1cC1vdXRwdXQ="}) },
        ]).await.unwrap();
        store.finish_execution(execution, ExecutionState::Cancelled, "PRIVATE_NATIVE_COLLECTION_REASON").await.unwrap();
        store.rootfs_restoration_failed(target, &ApiError::new(ErrorCode::InvalidState,
            "PRIVATE_NATIVE_STARTUP_FAILURE")).await.unwrap();
        let restoration_path = format!("/v1/sandboxes/{target}/restoration");
        assert_eq!(call(&app, &source_key, "GET", &restoration_path, None, None).await.0, StatusCode::FORBIDDEN);
        let (status, restored) = call(&app, &read, "GET", &restoration_path, None, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(restored["operation"]["state"], "failed");
        assert!(!restored.to_string().contains("PRIVATE_NATIVE"));
        for (route, method, token) in [(&path, "GET", &read), (&result_path, "GET", &read), (&cancel, "POST", &execute)] {
            let (_, value) = call(&app, token, method, route, None, None).await;
            assert!(!value.to_string().contains("PRIVATE_NATIVE"));
            let result = if route == &path { &value["startup"] } else { &value };
            assert_eq!(result["id"], execution.to_string());
            assert_eq!(result["state"], "cancelled");
            assert_eq!(result["cleanup"], "complete");
        }
        let response = app.clone().oneshot(Request::builder().uri(format!("{result_path}/events"))
            .header("authorization", format!("Bearer {read}")).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
        let events = String::from_utf8(bytes.to_vec()).unwrap();
        assert!(!events.contains("PRIVATE_NATIVE"));
        assert!(events.contains("c3RhcnR1cC1vdXRwdXQ="));
        assert!(events.contains("original_template_startup_requires_reconciliation"));
        assert!(events.contains(&format!("{execution}:3")));
        assert_eq!(store.execution(execution).await.unwrap().execution.reason.as_deref(), Some("PRIVATE_NATIVE_COLLECTION_REASON"));
        assert!(store.events(execution, 0).await.unwrap()[0].data.to_string().contains("PRIVATE_NATIVE"));
        store.retire_template(catalog.id, "retire").await.unwrap();
        let (status, retry) = call(&app, ADMIN, "POST", &format!("/v1/templates/{}/allocations", catalog.id),
            Some(json!({"version_id":version.pin.version})), Some("original")).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(retry["startup"]["id"], original["startup"]["id"]);
        assert_eq!(retry["sandbox"]["id"], original["sandbox"]["id"]);
        assert_eq!(retry["operation"]["id"], original["operation"]["id"]);
        assert_eq!(retry["startup"]["state"], "cancelled");
        assert!(!retry.to_string().contains("PRIVATE_NATIVE"));
    }).await;
}
