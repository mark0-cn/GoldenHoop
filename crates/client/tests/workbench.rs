use axum::{Json, Router, body::to_bytes, extract::Request};
use goldenhoop_client::{Client, Error, LaunchSandbox, SandboxPersistence, SandboxVariables};
use serde_json::{Value, json};
use uuid::Uuid;

#[tokio::test]
async fn launches_are_idempotent_and_only_modify_known_runs() {
    let id = Uuid::new_v4();
    let sid = Uuid::new_v4();
    let api = Router::new().fallback(move |req: Request| async move {
        let row = json!({"id":id,"sandbox_id":sid,"generation":2,"name":"sample","state":"running",
            "environment":"python","desktop":false,"persistence":"files"});
        let path = req.uri().path().to_owned();
        if path == "/tenant/v1/sandboxes/launch" {
            assert_eq!(req.headers()["idempotency-key"], "one");
            let data: Value =
                serde_json::from_slice(&to_bytes(req.into_body(), 8192).await.unwrap()).unwrap();
            assert_eq!(data["environment"], "python");
            return Json(row);
        }
        if path == "/tenant/v1/sandbox-inventory" {
            return Json(json!({"items":[{"binding":row}]}));
        }
        if path.ends_with("/binding") {
            return Json(row);
        }
        let mut update: Value =
            serde_json::from_slice(&to_bytes(req.into_body(), 8192).await.unwrap()).unwrap();
        assert_eq!(update["generation"], 2);
        assert_eq!(update["sandbox_id"], sid.to_string());
        if path == format!("/tenant/v1/sandboxes/{id}/variables") {
            update["id"] = json!(id);
            update["settings_revision"] = json!(1);
            return Json(update);
        }
        assert_eq!(path, format!("/tenant/v1/sandboxes/{id}/lifecycle"));
        let mut next = row;
        next["state"] = json!("stopped");
        next["sandbox_id"] = Value::Null;
        Json(next)
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = Client::new(
        &format!("http://{}/tenant/", listener.local_addr().unwrap()),
        "workbench-test-token-long-enough-000000",
    )
    .unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, api).await.unwrap() });
    let mut spec = LaunchSandbox::new("python");
    spec.persistence = SandboxPersistence::Files;
    let record = client.launch_sandbox(&spec, "one").await.unwrap();
    assert_eq!(record.id, id);
    assert_eq!(record.sandbox_id, Some(sid));
    assert_eq!(
        client.sandbox_inventory().await.unwrap()["items"][0]["binding"]["id"],
        id.to_string()
    );
    assert_eq!(client.sandbox_binding(id).await.unwrap().generation, 2);
    assert!(matches!(
        client.sandbox_binding(sid).await,
        Err(Error::Protocol(_))
    ));
    let change = SandboxVariables {
        generation: 2,
        sandbox_id: Some(sid),
        expected_revision: 0,
        connections: None,
        variables: [("MODE".into(), "test".into())].into(),
    };
    assert_eq!(
        client.set_sandbox_variables(id, &change).await.unwrap()["settings_revision"],
        1
    );
    assert!(
        client
            .sandbox_action(id, &record.action("close"))
            .await
            .unwrap()
            .unwrap()
            .sandbox_id
            .is_none()
    );
    server.abort();
}

#[tokio::test]
async fn qemu_hibernation_is_graphical_and_keeps_the_selected_version() {
    let image = Uuid::new_v4();
    let id = Uuid::new_v4();
    let sid = Uuid::new_v4();
    let api = Router::new().fallback(move |req: Request| async move {
        assert_eq!(req.uri().path(), "/v1/sandboxes/launch");
        assert_eq!(req.headers()["idempotency-key"], "guest-resume");
        let body: Value =
            serde_json::from_slice(&to_bytes(req.into_body(), 8192).await.unwrap()).unwrap();
        assert_eq!(body["environment"], format!("qemu-{}", image.simple()));
        assert_eq!(body["desktop"], true);
        assert_eq!(body["persistence"], "memory");
        Json(
            json!({"id":id,"sandbox_id":sid,"generation":1,"name":"guest","state":"running",
            "environment":body["environment"],"desktop":true,"persistence":"memory"}),
        )
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = Client::new(
        &format!("http://{}/", listener.local_addr().unwrap()),
        "workbench-test-token-long-enough-000000",
    )
    .unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, api).await.unwrap() });
    let mut spec = LaunchSandbox::new("");
    spec.persistence = SandboxPersistence::Memory;
    assert!(
        client
            .launch_qemu(image, spec.clone(), "guest-resume")
            .await
            .is_err()
    );
    spec.desktop = true;
    let result = client
        .launch_qemu(image, spec, "guest-resume")
        .await
        .unwrap();
    assert_eq!(result.sandbox_id, Some(sid));
    server.abort();
}
