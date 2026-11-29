//! Public wire identities and explicit retry/closure semantics; synthetic HTTP.
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::Request,
    http::StatusCode,
};
use goldenhoop_client::*;
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use uuid::Uuid;

struct Server(tokio::task::JoinHandle<()>);
impl Drop for Server {
    fn drop(&mut self) {
        self.0.abort();
    }
}
async fn server(router: Router) -> (Client, Server) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    (
        Client::new(&url, "template-client-fixture-token-0123456789").unwrap(),
        Server(task),
    )
}
fn operation(id: Uuid, resource: Uuid, state: OperationState) -> Operation {
    Operation {
        id,
        resource_id: resource,
        state,
        created_at: "2026-01-01T00:00:00Z".parse().unwrap(),
        finished_at: state
            .is_terminal()
            .then(|| "2026-01-01T00:00:00Z".parse().unwrap()),
        error: None,
    }
}
#[derive(Clone)]
struct Fixture {
    template: Template,
    version: TemplateVersion,
    request: PublishTemplateVersion,
}
impl Fixture {
    fn new() -> Self {
        let (id, version, snapshot, publication) = (
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        );
        let definition = TemplateSpec {
            defaults: CreateSandbox::new("fixture", "fixture-image"),
            startup: None,
        };
        Self {
            template: Template {
                id,
                name: "catalog".into(),
                created_at: "2026-01-01T00:00:00Z".parse().unwrap(),
                state: TemplateState::Active,
                current_version: None,
                create_operation: Uuid::new_v4(),
                retire_operation: None,
            },
            version: TemplateVersion {
                id: version,
                template_id: id,
                snapshot_id: snapshot,
                definition: definition.clone(),
                version_sha256: "a".repeat(64),
                expected_current: None,
                state: TemplateVersionState::Pending,
                created_at: "2026-01-01T00:00:00Z".parse().unwrap(),
                publication_operation: publication,
                retire_operation: None,
                error: None,
            },
            request: PublishTemplateVersion {
                snapshot_id: snapshot,
                definition,
                expected_current: None,
            },
        }
    }
    fn created(&self) -> TemplateVersionCreated {
        TemplateVersionCreated {
            version: self.version.clone(),
            operation: operation(
                self.version.publication_operation,
                self.version.id,
                OperationState::Pending,
            ),
        }
    }
}

#[tokio::test]
async fn catalog_management_keeps_exact_retry_intent_and_original_resource_operations() {
    let fixture = Fixture::new();
    let observed = Arc::new(Mutex::new(Vec::new()));
    let seen = observed.clone();
    let expected = fixture.clone();
    let router = Router::new().fallback(move |request: Request<Body>| {
        let fixture = expected.clone();
        let seen = seen.clone();
        async move {
            let method = request.method().as_str().to_owned();
            let path = request.uri().path().to_owned();
            let key = request
                .headers()
                .get("idempotency-key")
                .map(|v| v.to_str().unwrap().to_owned());
            let body = to_bytes(request.into_body(), 131_072).await.unwrap();
            if method == "POST" && path.ends_with("/versions") {
                let mut seen = seen.lock().unwrap();
                seen.push((key, body.to_vec()));
                assert_eq!(
                    serde_json::from_slice::<Value>(&body).unwrap(),
                    json!(fixture.request)
                );
                if seen.len() == 1 {
                    return (
                        StatusCode::SERVICE_UNAVAILABLE,
                        Json(json!(ApiError::new(
                            ErrorCode::BackendUnavailable,
                            "synthetic lost publication reply"
                        ))),
                    );
                }
                return (StatusCode::ACCEPTED, Json(json!(fixture.created())));
            }
            let value = if method == "POST" {
                json!(TemplateCreated {
                    template: fixture.template.clone(),
                    operation: operation(
                        fixture.template.create_operation,
                        fixture.template.id,
                        OperationState::Succeeded
                    )
                })
            } else if method == "DELETE" {
                json!(operation(
                    Uuid::new_v4(),
                    if path.ends_with(&fixture.version.id.to_string()) {
                        fixture.version.id
                    } else {
                        fixture.template.id
                    },
                    OperationState::Running
                ))
            } else if path == "/v1/templates" {
                json!(TemplatePage {
                    items: vec![fixture.template.clone()],
                    next_cursor: None
                })
            } else if path.ends_with("/versions") {
                json!(TemplateVersionPage {
                    items: vec![fixture.version.clone()],
                    next_cursor: None
                })
            } else if path.ends_with(&fixture.version.id.to_string()) {
                json!(fixture.version)
            } else {
                json!(fixture.template)
            };
            (StatusCode::OK, Json(value))
        }
    });
    let (client, _server) = server(router).await;
    let id = fixture.template.id;
    let version = fixture.version.id;
    assert_eq!(
        client
            .create_template(
                &CreateTemplate {
                    name: " catalog ".into()
                },
                "catalog"
            )
            .await
            .unwrap()
            .template
            .id,
        id
    );
    assert!(matches!(
        client
            .publish_template_version(id, &fixture.request, "original-key")
            .await,
        Err(Error::Api(_))
    ));
    assert_eq!(
        client
            .publish_template_version(id, &fixture.request, "original-key")
            .await
            .unwrap()
            .version
            .id,
        version
    );
    assert_eq!(client.template(id).await.unwrap().id, id);
    assert_eq!(client.list_templates(None, 1).await.unwrap().items.len(), 1);
    assert_eq!(
        client.template_version(id, version).await.unwrap().id,
        version
    );
    assert_eq!(
        client
            .list_template_versions(id, None, 1)
            .await
            .unwrap()
            .items
            .len(),
        1
    );
    assert_eq!(
        client
            .retire_template_version(id, version, "close")
            .await
            .unwrap()
            .state,
        OperationState::Running
    );
    assert_eq!(
        client
            .retire_template(id, "retire")
            .await
            .unwrap()
            .resource_id,
        id
    );
    let seen = observed.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0], seen[1]);
    assert_eq!(seen[0].0.as_deref(), Some("original-key"));
}

#[tokio::test]
async fn publication_replies_cannot_change_defaults_parent_source_or_operation() {
    let fixture = Fixture::new();
    let selected = Arc::new(AtomicUsize::new(0));
    let mode = selected.clone();
    let expected = fixture.clone();
    let router = Router::new().fallback(move || {
        let fixture = expected.clone();
        let mode = mode.clone();
        async move {
            let mut value = fixture.created();
            match mode.load(Ordering::SeqCst) {
                0 => value.version.template_id = Uuid::new_v4(),
                1 => value.version.snapshot_id = Uuid::new_v4(),
                2 => value.version.expected_current = Some(Uuid::new_v4()),
                3 => value.version.definition.defaults.resources.pids += 1,
                4 => value.operation.id = Uuid::new_v4(),
                5 => value.version.state = TemplateVersionState::Closed,
                6 => value.version.version_sha256 = "A".repeat(64),
                _ => value.operation.state = OperationState::Succeeded,
            }
            Json(value)
        }
    });
    let (client, _server) = server(router).await;
    for variant in 0..8 {
        selected.store(variant, Ordering::SeqCst);
        assert!(matches!(
            client
                .publish_template_version(fixture.template.id, &fixture.request, "original-key")
                .await,
            Err(Error::Protocol(_))
        ));
    }
}

#[tokio::test]
async fn repeated_pages_and_foreign_retirement_operations_are_protocol_errors() {
    let fixture = Fixture::new();
    let selected = Arc::new(AtomicUsize::new(0));
    let mode = selected.clone();
    let expected = fixture.clone();
    let router = Router::new().fallback(move |request: Request<Body>| {
        let fixture = expected.clone();
        let mode = mode.clone();
        async move {
            if request.method() == axum::http::Method::DELETE {
                return Json(json!(operation(
                    Uuid::new_v4(),
                    Uuid::new_v4(),
                    OperationState::Running
                )));
            }
            Json(if mode.load(Ordering::SeqCst) == 0 {
                json!(TemplatePage {
                    items: vec![fixture.template.clone()],
                    next_cursor: Some(Uuid::new_v4())
                })
            } else {
                json!(TemplatePage {
                    items: vec![fixture.template.clone(), fixture.template],
                    next_cursor: None
                })
            })
        }
    });
    let (client, _server) = server(router).await;
    assert!(matches!(
        client.list_templates(None, 1).await,
        Err(Error::Protocol(_))
    ));
    selected.store(1, Ordering::SeqCst);
    assert!(matches!(
        client.list_templates(None, 2).await,
        Err(Error::Protocol(_))
    ));
    assert!(matches!(
        client
            .retire_template_version(fixture.template.id, fixture.version.id, "close")
            .await,
        Err(Error::Protocol(_))
    ));
}
