use super::{Body, Request, StatusCode, Store, TOKEN, api};
use axum::{Router, response::Response};
use chrono::Utc;
use futures_util::{FutureExt, Stream, StreamExt, pin_mut};
use goldenhoop_protocol::{
    Availability, Capability, CleanupState, CommandSpec, CreateSandbox, EventKind, Execution,
    ExecutionEvent, ExecutionState, Isolation, Placement, RuntimeProfile, SandboxState,
};
use serde_json::json;
use std::time::Duration;
use tower::ServiceExt;
use uuid::Uuid;

async fn fixture() -> (Store, Router, Execution) {
    let store = Store::memory().await.unwrap();
    let profile = RuntimeProfile {
        id: "event-stream".into(),
        placement: Placement::Local,
        isolation: Isolation::Gvisor,
        availability: Availability::Available,
        capabilities: [Capability::Commands, Capability::NetworkIsolation].into(),
        code_languages: Default::default(),
        max_resources: Default::default(),
        max_ttl_seconds: 3600,
        reason: None,
    };
    let sandbox = store
        .create_sandbox(
            &profile,
            &CreateSandbox::new(&profile.id, "fixture"),
            "sandbox",
        )
        .await
        .unwrap()
        .sandbox;
    for state in [SandboxState::Starting, SandboxState::Running] {
        let mut saved = store.sandbox(sandbox.id).await.unwrap();
        saved.sandbox.state = state;
        store.observe(saved).await.unwrap();
    }
    let execution = store
        .create_execution(sandbox.id, &CommandSpec::new(["true"]), "command")
        .await
        .unwrap();
    let app = api::router(store.clone(), TOKEN).unwrap();
    (store, app, execution)
}

fn output(id: Uuid, sequence: u64) -> ExecutionEvent {
    ExecutionEvent {
        execution_id: id,
        sequence,
        timestamp: Utc::now(),
        kind: EventKind::Stdout,
        data: json!({"encoding":"base64","data":"eA=="}),
    }
}

// The worker commits its final output and terminal record atomically.
async fn finish(
    store: &Store,
    execution: &mut Execution,
    mut output: Vec<ExecutionEvent>,
    sequence: u64,
) {
    execution.state = ExecutionState::Succeeded;
    execution.exit_code = Some(0);
    execution.finished_at = Some(Utc::now());
    execution.cleanup = CleanupState::Complete;
    output.push(ExecutionEvent {
        execution_id: execution.id,
        sequence,
        timestamp: Utc::now(),
        kind: EventKind::Completed,
        data: json!(execution),
    });
    store.persist_execution(execution, &output).await.unwrap();
}

async fn get(app: &Router, id: Uuid, after: Option<u64>, header: Option<(Uuid, u64)>) -> Response {
    let mut path = format!("/v1/executions/{id}/events");
    if let Some(cursor) = after {
        path.push_str(&format!("?after={cursor}"));
    }
    let mut req = Request::builder()
        .uri(path)
        .header("authorization", format!("Bearer {TOKEN}"));
    if let Some((id, cursor)) = header {
        req = req.header("last-event-id", format!("{id}:{cursor}"));
    }
    app.clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

fn events(response: Response) -> impl Stream<Item = ExecutionEvent> {
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    async_stream::stream! {
        let mut body = response.into_body().into_data_stream();
        let mut pending = Vec::new();
        while let Some(bytes) = body.next().await {
            pending.extend_from_slice(&bytes.unwrap());
            while let Some(pos) = pending.windows(2).position(|s| s == b"\n\n") {
                let bytes = pending.drain(..pos+2).collect::<Vec<_>>();
                let text = std::str::from_utf8(&bytes).unwrap();
                if text.starts_with(':') { continue; }
                let field = |name: &str| text.lines().find_map(|s| s.strip_prefix(name)).unwrap().trim_start();
                assert_eq!(field("event:"), "execution");
                let event: ExecutionEvent = serde_json::from_str(field("data:")).unwrap();
                assert_eq!(field("id:"), format!("{}:{}",event.execution_id,event.sequence));
                yield event;
            }
        }
        assert!(pending.is_empty(), "truncated SSE frame");
    }
}

#[tokio::test]
async fn terminal_replay_drains_every_page_and_closes_on_the_last_frame() {
    let (store, app, mut execution) = fixture().await;
    let id = execution.id;
    // Two full store pages of output, then a third page containing only Completed.
    let last = 513;
    finish(
        &store,
        &mut execution,
        (1..last).map(|seq| output(id, seq)).collect(),
        last,
    )
    .await;
    for (after, header) in [
        (Some(last + 1), None),
        (None, Some((Uuid::new_v4(), 0))),
        (Some(1), Some((id, 2))),
    ] {
        let response = get(&app, id, after, header).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body).unwrap()["code"],
            "invalid_request"
        );
    }
    for (query, header, after) in [
        (None, None, 0),
        (None, Some((id, 256)), 256),
        (Some(512), None, 512),
        (Some(last), Some((id, last)), last),
    ] {
        let stream = events(get(&app, id, query, header).await);
        pin_mut!(stream);
        for seq in after + 1..=last {
            let event = stream.next().await.expect("missing event");
            assert_eq!((event.execution_id, event.sequence), (id, seq));
            if seq == last {
                assert_eq!(event.kind, EventKind::Completed);
                assert_eq!(event.data, json!(&execution));
            } else {
                assert_eq!(event.kind, EventKind::Stdout);
                assert_eq!(event.data["data"], "eA==");
            }
        }
        if after == last {
            // This request has not read its first snapshot yet; it may await SQLite.
            assert!(stream.next().await.is_none());
            continue;
        }
        assert!(
            matches!(stream.next().now_or_never(), Some(None)),
            "known terminal cursor must end the body on the next poll"
        );
    }
    store.close().await;
}

#[tokio::test]
async fn live_subscriber_receives_the_output_and_completion_committed_after_its_first_read() {
    let (store, app, mut execution) = fixture().await;
    let id = execution.id;
    execution.state = ExecutionState::Running;
    execution.started_at = Some(Utc::now());
    store
        .persist_execution(&execution, &[output(id, 1)])
        .await
        .unwrap();
    let stream = events(get(&app, id, None, None).await);
    pin_mut!(stream);
    let first = stream.next().await.unwrap();
    assert_eq!(
        (first.execution_id, first.sequence, first.kind),
        (id, 1, EventKind::Stdout)
    );
    assert!(
        stream.next().now_or_never().is_none(),
        "a caught-up running execution must remain subscribed"
    );
    finish(&store, &mut execution, vec![output(id, 2)], 3).await;
    // Only a deadlock guard for a lost terminal frame; no latency threshold.
    let tail = tokio::time::timeout(Duration::from_secs(10), stream.collect::<Vec<_>>())
        .await
        .unwrap();
    assert_eq!(
        tail.iter()
            .map(|e| (e.execution_id, e.sequence, e.kind))
            .collect::<Vec<_>>(),
        [(id, 2, EventKind::Stdout), (id, 3, EventKind::Completed)]
    );
    assert_eq!(tail[1].data, json!(&execution));
    store.close().await;
}

#[tokio::test]
async fn slow_consumers_have_bounded_slots_and_keep_independent_replay_cursors() {
    let (store, app, mut execution) = fixture().await;
    let id = execution.id;
    let mut held = Vec::new();
    for _ in 0..128 {
        let response = get(&app, id, None, None).await;
        assert_eq!(response.status(), StatusCode::OK);
        held.push(response);
    }
    assert_eq!(
        get(&app, id, None, None).await.status(),
        StatusCode::TOO_MANY_REQUESTS
    );
    let slow = held.pop().unwrap();
    drop(held);
    finish(
        &store,
        &mut execution,
        (1..99).map(|n| output(id, n)).collect(),
        99,
    )
    .await;
    let tail = events(get(&app, id, None, Some((id, 97))).await)
        .map(|e| e.sequence)
        .collect::<Vec<_>>()
        .await;
    assert_eq!(tail, [98, 99]);
    let all = events(slow).map(|e| e.sequence).collect::<Vec<_>>().await;
    assert_eq!(all, (1..=99).collect::<Vec<_>>());
    store.close().await;
}

#[tokio::test]
async fn subscribers_share_the_persisted_page_without_sharing_cursors() {
    let (store, app, mut execution) = fixture().await;
    let id = execution.id;
    finish(
        &store,
        &mut execution,
        vec![output(id, 1), output(id, 2)],
        3,
    )
    .await;
    let mut first = Box::pin(events(get(&app, id, None, None).await));
    let mut second = Box::pin(events(get(&app, id, Some(1), None).await));
    assert_eq!(first.next().await.unwrap().sequence, 1);
    assert_eq!(second.next().await.unwrap().sequence, 2);
    let response = app
        .oneshot(
            Request::builder()
                .uri("/metrics")
                .header("authorization", format!("Bearer {TOKEN}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    let metrics = std::str::from_utf8(&bytes).unwrap();
    for sample in [
        "goldenhoop_execution_stream_connections 2",
        "goldenhoop_execution_stream_executions 1",
        "goldenhoop_execution_stream_refreshes_total 1",
        "goldenhoop_execution_stream_cache_hits_total 1",
    ] {
        assert!(
            metrics.lines().any(|line| line == sample),
            "missing {sample}"
        );
    }
    assert!(!metrics.contains(&id.to_string()));
    assert_eq!(second.next().await.unwrap().kind, EventKind::Completed);
    assert_eq!(first.next().await.unwrap().sequence, 2);
    drop((first, second));
    store.close().await;
}
