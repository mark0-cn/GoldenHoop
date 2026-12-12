use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode},
};
use serde_json::Value;
use tower::ServiceExt;

#[test]
fn checked_in_api_contract_matches_the_handlers() {
    let shipped: Value = serde_json::from_str(include_str!("../../../spec/domain.openapi.json"))
        .expect("static OpenAPI must be valid JSON");
    let generated = serde_json::to_value(goldenhoop_control::api::openapi()).unwrap();
    assert!(
        shipped == generated,
        "Regenerate spec/domain.openapi.json with the export_api example after a core API change"
    );
}

#[tokio::test]
async fn every_documented_operation_is_mounted() {
    let store = goldenhoop_store::Store::memory().await.unwrap();
    let token = "openapi-contract-bootstrap-token-0123456789abcdef";
    let app = goldenhoop_control::api::router(store, token).unwrap();
    let contract = serde_json::to_value(goldenhoop_control::api::openapi()).unwrap();
    for (path, operations) in contract["paths"].as_object().unwrap() {
        let endpoint = path
            .replace("{id}", "9fbdb3dc-5eac-4ba2-84e7-539cbcc9a356")
            .replace("{version}", "557e8004-e66d-4419-91fa-995d28228641")
            .replace("{binding}", "5444a477-8dfc-43f5-9628-3560ac3d6f80")
            .replace("{sequence}", "1")
            .replace("{generation}", "1");
        for verb in operations.as_object().unwrap().keys() {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(Method::from_bytes(verb.to_ascii_uppercase().as_bytes()).unwrap())
                        .uri(&endpoint)
                        .header("authorization", format!("Bearer {token}"))
                        .header("content-type", "application/json")
                        .header("idempotency-key", "openapi-contract-request")
                        .body(Body::from("{}"))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_ne!(
                response.status(),
                StatusCode::METHOD_NOT_ALLOWED,
                "{verb} {path}"
            );
            if response.status() == StatusCode::NOT_FOUND {
                let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
                let error: Value = serde_json::from_slice(&bytes).unwrap();
                assert_ne!(error["message"], "endpoint not found", "{verb} {path}");
            }
        }
    }
}
