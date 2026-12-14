use std::{collections::VecDeque, sync::Mutex};

use axum::{Json, Router, extract::Request, http::StatusCode, routing::get};
use goldenhoop_client::{ApiError, Client, DesktopTransport, Error, ErrorCode};
use serde_json::{Value, json};
use uuid::Uuid;

/// Exercise the real authenticated client against a changing desktop binding. Unknown server
/// fields cannot redirect clients; the SDK constructs the path from the validated generation.
#[tokio::test]
async fn desktop_metadata_is_bound_to_the_requested_workspace() {
    let workspace = Uuid::new_v4();
    let first = Uuid::new_v4();
    let next = Uuid::new_v4();
    let binding = |generation: u64, id: Uuid| {
        json!({"workspace_id": workspace, "sandbox_id": id, "generation": generation,
               "transport": "novnc", "url": "https://example.invalid/"})
    };
    let mut responses = VecDeque::from([
        (StatusCode::OK, binding(1, first)),
        (StatusCode::OK, binding(u64::MAX, next)),
        (
            StatusCode::FORBIDDEN,
            json!(ApiError::new(ErrorCode::Forbidden, "desktop access denied")),
        ),
    ]);
    let invalid: [(&str, Value); 9] = [
        ("workspace_id", json!(next)),
        ("sandbox_id", json!(Uuid::nil())),
        ("sandbox_id", json!("unexpected-id")),
        ("generation", json!(0)),
        ("generation", json!(-1)),
        ("generation", json!(true)),
        ("generation", json!(1.5)),
        (
            "generation",
            serde_json::from_str("18446744073709551616").unwrap(),
        ),
        ("transport", json!("vnc://example.invalid")),
    ];
    for (field, value) in &invalid {
        let mut doc = binding(2, next);
        doc[field] = value.clone();
        responses.push_back((StatusCode::OK, doc));
    }
    let responses = std::sync::Arc::new(Mutex::new(responses));
    let replies = responses.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = Client::new(
        &format!("http://{}/installation", listener.local_addr().unwrap()),
        "desktop-test-token-0123456789abcdef",
    )
    .unwrap();
    let app = Router::new().route(
        &format!("/installation/v1/workspaces/{workspace}/desktop"),
        get(move |request: Request| {
            let (status, value) = replies.lock().unwrap().pop_front().unwrap();
            async move {
                assert!(request.uri().query().is_none());
                assert_eq!(
                    request.headers()["authorization"],
                    "Bearer desktop-test-token-0123456789abcdef"
                );
                (status, Json(value))
            }
        }),
    );
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    assert!(matches!(
        client.workspace_desktop(Uuid::nil()).await,
        Err(Error::Protocol(_))
    ));
    for (sandbox, generation) in [(first, 1), (next, u64::MAX)] {
        let desktop = client.workspace_desktop(workspace).await.unwrap();
        assert_eq!(desktop.workspace_id, workspace);
        assert_eq!(desktop.sandbox_id, sandbox);
        assert_eq!(desktop.generation.get(), generation);
        assert_eq!(desktop.transport, DesktopTransport::Novnc);
        assert_eq!(
            desktop.socket_path(),
            format!("/v1/workspaces/{workspace}/desktop/{generation}/socket")
        );
    }
    assert!(matches!(
        client.workspace_desktop(workspace).await,
        Err(Error::Api(ApiError {
            code: ErrorCode::Forbidden,
            ..
        }))
    ));
    for (field, value) in invalid {
        assert!(
            matches!(
                client.workspace_desktop(workspace).await,
                Err(Error::Protocol(_))
            ),
            "accepted {field}={value}"
        );
    }
    assert!(responses.lock().unwrap().is_empty());
    task.abort();
}

#[tokio::test]
async fn browser_link_pins_the_generation_and_never_transmits_its_secret_in_a_url() {
    use axum::routing::post;
    use goldenhoop_client::WorkspaceDesktop;
    use std::{num::NonZeroU64, sync::Arc};

    let wid = Uuid::new_v4();
    let binding = WorkspaceDesktop {
        workspace_id: wid,
        sandbox_id: Uuid::new_v4(),
        generation: NonZeroU64::new(2).unwrap(),
        transport: DesktopTransport::Novnc,
    };
    let ticket = "a1".repeat(32);
    let bearer = "b2".repeat(32);
    let replies = Arc::new(Mutex::new(VecDeque::from([
        json!({"ticket": ticket}),
        json!({"ticket": ticket, "url": "https://foreign.invalid/"}),
        json!({"ticket": "a1#ticket=next"}),
        json!({"ticket": bearer}),
    ])));
    let pending = replies.clone();
    let auth = format!("Bearer {bearer}");
    let prefix = "/edge/team";
    let path = format!("{prefix}/v1/workspaces/{wid}/desktop");
    let app = Router::new()
        .route(&path, get(move || async move { Json(binding) }))
        .route(
            &format!("{path}/2/tickets"),
            post(move |request: Request| {
                let result = pending
                    .lock()
                    .unwrap()
                    .pop_front()
                    .expect("unexpected ticket request");
                assert!(request.uri().query().is_none());
                assert_eq!(request.headers()["authorization"], auth);
                assert!(request.headers().get("idempotency-key").is_none());
                async move {
                    assert!(
                        axum::body::to_bytes(request.into_body(), 1024)
                            .await
                            .unwrap()
                            .is_empty()
                    );
                    Json(result)
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let sdk = Client::new(&format!("{origin}{prefix}"), &bearer).unwrap();
    let serving = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    for stale in [
        WorkspaceDesktop {
            generation: NonZeroU64::MIN,
            ..binding
        },
        WorkspaceDesktop {
            sandbox_id: Uuid::new_v4(),
            ..binding
        },
    ] {
        assert!(matches!(
            sdk.desktop_viewer_link(&stale).await,
            Err(Error::Protocol(_))
        ));
    }
    let link = sdk.desktop_viewer_link(&binding).await.unwrap();
    assert_eq!(
        link.as_str(),
        format!("{origin}{path}/2/viewer#ticket={ticket}")
    );
    assert!(!format!("{link:?}").contains(&ticket));
    for _ in 0..3 {
        let failure = sdk.desktop_viewer_link(&binding).await.unwrap_err();
        assert!(matches!(failure, Error::Protocol(_)));
        assert!(!failure.to_string().contains(&ticket));
        assert!(!failure.to_string().contains(&bearer));
    }
    assert!(replies.lock().unwrap().is_empty());
    serving.abort();
}

#[tokio::test]
async fn hibernation_and_resume_use_the_recorded_generation() {
    use goldenhoop_client::DesktopPhase;
    let wid = Uuid::new_v4();
    let sid = Uuid::new_v4();
    let base = format!("/edge/v1/workspaces/{wid}/desktop");
    let replies = std::sync::Arc::new(Mutex::new(VecDeque::from([
        ("GET", "-state", wid, 1, "hibernated"),
        ("POST", "/1/hibernate", wid, 1, "hibernating"),
        ("POST", "/1/resume", sid, 2, "active"),
        ("POST", "/1/resume", sid, 3, "active"),
        ("GET", "-state", sid, 1, "active"),
        ("POST", "/1/discard", wid, 1, "discarding"),
        ("POST", "/1/discard", wid, 1, "discarded"),
        ("POST", "/1/discard", wid, 1, "active"),
    ])));
    let q = replies.clone();
    let app=Router::new().fallback(move |req:Request|{
        let (method,suffix,sandbox,generation,phase)=q.lock().unwrap().pop_front().unwrap();
        assert_eq!(req.method().as_str(),method);assert_eq!(req.uri().path(),format!("{base}{suffix}"));assert!(req.headers().get("idempotency-key").is_none());
        async move {Json(json!({"workspace_id":wid,"sandbox_id":sandbox,"generation":generation,"phase":phase}))}
    });
    let sock = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let c = Client::new(
        &format!("http://{}/edge", sock.local_addr().unwrap()),
        "desktop-test-token-0123456789abcdef",
    )
    .unwrap();
    let task = tokio::spawn(async move { axum::serve(sock, app).await.unwrap() });
    let g = std::num::NonZeroU64::MIN;
    assert_eq!(
        c.workspace_desktop_state(wid).await.unwrap().phase,
        DesktopPhase::Hibernated
    );
    assert_eq!(
        c.hibernate_workspace(wid, g).await.unwrap().phase,
        DesktopPhase::Hibernating
    );
    assert_eq!(c.resume_workspace(wid, g).await.unwrap().sandbox_id, sid);
    assert!(matches!(
        c.resume_workspace(wid, g).await,
        Err(Error::Protocol(_))
    ));
    assert!(matches!(
        c.workspace_desktop_state(wid).await,
        Err(Error::Protocol(_))
    ));
    assert_eq!(
        c.discard_workspace(wid, g).await.unwrap().phase,
        DesktopPhase::Discarding
    );
    assert_eq!(
        c.discard_workspace(wid, g).await.unwrap().phase,
        DesktopPhase::Discarded
    );
    assert!(c.discard_workspace(wid, g).await.is_err());
    assert!(replies.lock().unwrap().is_empty());
    task.abort();
    let _ = task.await;
}
#[tokio::test]
async fn desktop_actions_use_verified_target_literal_argv_and_terminal_command_status() {
    use axum::routing::post;
    use goldenhoop_client::WorkspaceDesktop;
    use std::num::NonZeroU64;
    let workspace = Uuid::new_v4();
    let target = Uuid::new_v4();
    let id = Uuid::new_v4();
    let d = WorkspaceDesktop {
        workspace_id: workspace,
        sandbox_id: target,
        generation: NonZeroU64::new(2).unwrap(),
        transport: DesktopTransport::Novnc,
    };
    let requests = std::sync::Arc::new(Mutex::new(Vec::new()));
    let sent = requests.clone();
    let exec = |done: bool| json!({"id":id,"sandbox_id":target,"state":if done {"succeeded"}else{"pending"},"exit_code":if done {Some(0)}else{None},"created_at":"2026-01-01T00:00:00Z","started_at":null,"finished_at":null,"output_truncated":false,"cleanup":if done {"complete"}else{"pending"},"reason":null});
    let pending = exec(false);
    let good = exec(true);
    let mut truncated = good.clone();
    truncated["output_truncated"] = json!(true);
    let mut nonzero = good.clone();
    nonzero["exit_code"] = json!(1);
    let terminals = std::sync::Arc::new(Mutex::new(VecDeque::from([
        good.clone(),
        good.clone(),
        good.clone(),
        good.clone(),
        good,
        nonzero,
        truncated,
    ])));
    let app=Router::new()
      .route(&format!("/v1/workspaces/{workspace}/desktop"),get(move||async move{Json(d)}))
      .route(&format!("/v1/sandboxes/{target}/commands"),post(move|headers:axum::http::HeaderMap,Json(body):Json<Value>|{
         sent.lock().unwrap().push((headers["idempotency-key"].to_str().unwrap().to_owned(),body["argv"].clone()));
         let p=pending.clone();async move {Json(p)}
      })).route(&format!("/v1/executions/{id}/events"),get(move||{let t=terminals.lock().unwrap().pop_front().unwrap();async move {
         let event=json!({"execution_id":id,"sequence":1,"kind":"completed","data":t,"timestamp":"2026-01-01T00:00:00Z"});
         ([("content-type","text/event-stream")],format!("id: {id}:1\nevent: execution\ndata: {event}\n\n"))
      }}));
    let sock = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let c = Client::new(
        &format!("http://{}", sock.local_addr().unwrap()),
        "desktop-test-token-0123456789abcdef",
    )
    .unwrap();
    let task = tokio::spawn(async move { axum::serve(sock, app).await.unwrap() });
    assert!(c.desktop_click(&d, 1024, 0, 1, "x").await.is_err());
    assert!(c.desktop_launch(&d, "/bin/sh", "x").await.is_err());
    assert!(c.desktop_key(&d, "ctrl+Return;other", "x").await.is_err());
    assert!(c.desktop_key(&d, "ctrl+CTRL+a", "x").await.is_err());
    assert!(
        c.desktop_type(
            &WorkspaceDesktop {
                generation: NonZeroU64::MIN,
                ..d
            },
            "not sent",
            "x"
        )
        .await
        .is_err()
    );
    assert!(requests.lock().unwrap().is_empty());
    c.desktop_type(&d, "--help '$ PATH'", "write-once")
        .await
        .unwrap();
    c.desktop_click(&d, 1023, 767, 3, "click-once")
        .await
        .unwrap();
    c.desktop_key(&d, "ctrl+End", "press-once").await.unwrap();
    c.desktop_launch(&d, "xterm", "launch-once").await.unwrap();
    assert!(c.desktop_screenshot(&d, "missing-frame").await.is_err());
    assert!(c.desktop_key(&d, "Tab", "failed-guest").await.is_err());
    assert!(c.desktop_key(&d, "Tab", "truncated").await.is_err());
    let seen = requests.lock().unwrap().clone();
    let helper = "/usr/local/bin/goldenhoop-desktop";
    assert_eq!(
        seen[0],
        (
            "write-once".into(),
            json!([helper, "type", "--", "--help '$ PATH'"])
        )
    );
    assert_eq!(seen[1].1, json!([helper, "click", "1023", "767", "3"]));
    assert_eq!(seen[2].1, json!([helper, "key", "ctrl+End"]));
    assert_eq!(seen[3].1, json!([helper, "launch", "xterm"]));
    assert_eq!(seen[4].1, json!([helper, "screenshot"]));
    task.abort();
    let _ = task.await;
}
