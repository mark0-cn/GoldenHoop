//! Synthetic HTTP proves original version/target identity and exact retries.
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::Request,
    http::StatusCode,
};
use goldenhoop_client::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

struct Server(tokio::task::JoinHandle<()>);
impl Drop for Server {
    fn drop(&mut self) {
        self.0.abort();
    }
}
async fn server(router: Router) -> (Client, Server) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = Client::new(
        &format!("http://{}", listener.local_addr().unwrap()),
        "allocation-sdk-fixture-token-0123456789",
    )
    .unwrap();
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    (client, Server(task))
}
fn fixture() -> TemplateAllocation {
    let (template, version, target, op) = (
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
    );
    serde_json::from_value(json!({"template_id":template,"version_id":version,"version_sha256":"a".repeat(64),
        "sandbox":{"id":target,"profile":"fixture","image":"fixture-image","state":"pending","desired_state":"running","cleanup":"pending", "created_at":"2026-01-01T00:00:00Z","expires_at":"2026-01-01T00:05:00Z","observed_at":null,"resources":{"cpu_millis":500,"memory_bytes":268435456,"pids":64},"metadata":{},"reason":null},
        "operation":{"id":op,"resource_id":target,"state":"pending","created_at":"2026-01-01T00:00:00Z","finished_at":null,"error":null}})).unwrap()
}

fn startup(value: &TemplateAllocation) -> Execution {
    serde_json::from_value(json!({"id":Uuid::new_v4(),"sandbox_id":value.sandbox.id,
        "state":"running","exit_code":null,"created_at":"2026-01-01T00:00:00Z",
        "started_at":"2026-01-01T00:00:01Z","finished_at":null,"output_truncated":false,
        "cleanup":"pending","reason":null}))
    .unwrap()
}

#[tokio::test]
async fn allocation_retries_the_exact_version_and_key_and_reads_only_its_original_target() {
    let mut expected = fixture();
    expected.startup = Some(startup(&expected));
    let records = Arc::new(Mutex::new(Vec::new()));
    let seen = records.clone();
    let response = expected.clone();
    let router = Router::new().fallback(move |request: Request<Body>| {
        let seen = seen.clone();
        let response = response.clone();
        async move {
            let method = request.method().to_string();
            let path = request.uri().path().to_owned();
            let key = request
                .headers()
                .get("idempotency-key")
                .map(|s| s.to_str().unwrap().to_owned());
            let body = to_bytes(request.into_body(), 8192).await.unwrap();
            let mut records = seen.lock().unwrap();
            records.push((method.clone(), path.clone(), key, body.to_vec()));
            if method == "POST" {
                assert_eq!(
                    path,
                    format!("/v1/templates/{}/allocations", response.template_id)
                );
                assert_eq!(
                    serde_json::from_slice::<Value>(&body).unwrap(),
                    json!({"version_id":response.version_id})
                );
                if records.len() == 1 {
                    return (
                        StatusCode::SERVICE_UNAVAILABLE,
                        Json(json!(ApiError::new(
                            ErrorCode::BackendUnavailable,
                            "synthetic lost admission reply"
                        ))),
                    );
                }
            } else {
                assert_eq!(method, "GET");
                assert_eq!(
                    path,
                    format!("/v1/sandboxes/{}/template-allocation", response.sandbox.id)
                );
            }
            (StatusCode::OK, Json(json!(response)))
        }
    });
    let (client, _server) = server(router).await;
    assert!(matches!(
        client
            .allocate_template_version(
                expected.template_id,
                &AllocateTemplateVersion {
                    version_id: expected.version_id
                },
                "original-key"
            )
            .await,
        Err(Error::Api(_))
    ));
    let actual = client
        .allocate_template_version(
            expected.template_id,
            &AllocateTemplateVersion {
                version_id: expected.version_id,
            },
            "original-key",
        )
        .await
        .unwrap();
    assert_eq!(actual.sandbox.id, expected.sandbox.id);
    assert_eq!(
        actual.startup.as_ref().unwrap().id,
        expected.startup.as_ref().unwrap().id
    );
    assert_eq!(
        client
            .template_allocation(actual.sandbox.id)
            .await
            .unwrap()
            .operation
            .id,
        expected.operation.id
    );
    let records = records.lock().unwrap();
    assert_eq!(records.len(), 3);
    assert_eq!(records[0], records[1]);
}

#[tokio::test]
async fn crossed_version_target_operation_and_invalid_digest_are_rejected_without_followup_calls() {
    for field in [
        "template",
        "version",
        "target",
        "operation",
        "digest",
        "startup_target",
        "startup_nil",
        "startup_launch",
        "startup_success",
    ] {
        let mut expected = fixture();
        expected.startup = Some(startup(&expected));
        let mut response = expected.clone();
        match field {
            "template" => response.template_id = Uuid::new_v4(),
            "version" => response.version_id = Uuid::new_v4(),
            "target" => response.sandbox.id = Uuid::new_v4(),
            "operation" => response.operation.resource_id = Uuid::new_v4(),
            "digest" => response.version_sha256 = "A".repeat(64),
            "startup_target" => response.startup.as_mut().unwrap().sandbox_id = Uuid::new_v4(),
            "startup_nil" => response.startup.as_mut().unwrap().id = Uuid::nil(),
            "startup_launch" => response.startup.as_mut().unwrap().started_at = None,
            "startup_success" => {
                let value = response.startup.as_mut().unwrap();
                value.state = ExecutionState::Succeeded;
                value.exit_code = Some(0);
            }
            _ => unreachable!(),
        }
        let router = Router::new().fallback(move || {
            let response = response.clone();
            async move { Json(response) }
        });
        let (client, _server) = server(router).await;
        assert!(
            client
                .allocate_template_version(
                    expected.template_id,
                    &AllocateTemplateVersion {
                        version_id: expected.version_id
                    },
                    "original"
                )
                .await
                .is_err(),
            "{field}"
        );
    }
}
