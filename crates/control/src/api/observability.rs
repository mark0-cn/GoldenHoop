use std::{fmt::Write, sync::Mutex, time::Duration};

use axum::{
    extract::State,
    http::{StatusCode, header},
    response::IntoResponse,
};
use chrono::Utc;
use goldenhoop_protocol::{ApiError, ErrorCode};
use goldenhoop_store::Store;

use super::{AppState, HttpError};

const SAMPLE_DEADLINE: Duration = Duration::from_secs(2);
const STALE_SECONDS: i64 = 300;

#[derive(Default)]
pub(super) struct CreateMetrics(Mutex<(u64, Duration)>);

impl CreateMetrics {
    pub(super) fn observe(&self, elapsed: Duration) {
        let mut values = self.0.lock().unwrap_or_else(|error| error.into_inner());
        values.0 = values.0.saturating_add(1);
        values.1 = values.1.saturating_add(elapsed);
    }
}

#[utoipa::path(
    get, path = "/livez", operation_id = "getLiveness", security(),
    summary = "Check whether the API process is responding",
    responses((status = 204, description = "API process is responding"))
)]
pub(super) async fn live() -> StatusCode {
    StatusCode::NO_CONTENT
}

#[utoipa::path(
    get, path = "/readyz", operation_id = "getReadiness",
    summary = "Check metadata access and a current worker registration",
    responses((status = 204, description = "A current worker is registered"),
        (status = 503, description = "Worker or metadata store is unavailable"),
        (status = "default", description = "Authorization failure", body = ApiError))
)]
pub(super) async fn ready(State(app): State<AppState>) -> StatusCode {
    match tokio::time::timeout(SAMPLE_DEADLINE, app.store.worker()).await {
        Ok(Ok(_)) => StatusCode::NO_CONTENT,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    }
}

#[utoipa::path(
    get, path = "/metrics", operation_id = "getMetrics",
    summary = "Read aggregate metrics with an installation-wide read key",
    responses((status = 200, description = "Prometheus text format", body = String, content_type = "text/plain"),
        (status = "default", description = "Authorization or sampling failure", body = ApiError))
)]
pub(super) async fn metrics(State(app): State<AppState>) -> Result<impl IntoResponse, HttpError> {
    let now = Utc::now();
    let (heartbeat, cleanup) = tokio::time::timeout(SAMPLE_DEADLINE, async {
        let heartbeat = app.store.worker_heartbeat().await?;
        let cleanup = app
            .store
            .cleanup_summary(now - chrono::Duration::seconds(STALE_SECONDS))
            .await?;
        Ok::<_, ApiError>((heartbeat, cleanup))
    })
    .await
    .map_err(|_| ApiError::new(ErrorCode::BackendUnavailable, "metrics sampling timed out"))??;

    let age = heartbeat.map(|value| now.signed_duration_since(value).num_seconds());
    let ready = heartbeat.is_some_and(|value| Store::is_worker_heartbeat_current(value, now));
    let (requests, time) = *app
        .metrics
        .0
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let mut body = String::new();
    for (name, value) in [
        ("worker_ready", i64::from(ready)),
        ("cleanup_unknown", cleanup.unknown),
        ("termination_cleanup_pending", cleanup.pending_termination),
        ("termination_observation_stale", cleanup.stale_termination),
        (
            "termination_observation_missing",
            cleanup.unobserved_termination,
        ),
    ] {
        writeln!(
            body,
            "# TYPE goldenhoop_{name} gauge\ngoldenhoop_{name} {value}"
        )
        .expect("String writes are infallible");
    }
    if let Some(age) = age {
        writeln!(
            body,
            "# TYPE goldenhoop_worker_heartbeat_age_seconds gauge\ngoldenhoop_worker_heartbeat_age_seconds {age}"
        )
        .expect("String writes are infallible");
    }
    writeln!(
        body,
        "# HELP goldenhoop_create_request_duration_seconds Time spent accepting a valid create request, not runtime startup.\n\
         # TYPE goldenhoop_create_request_duration_seconds summary\n\
         goldenhoop_create_request_duration_seconds_count {requests}\n\
         goldenhoop_create_request_duration_seconds_sum {}",
        time.as_secs_f64()
    )
    .expect("String writes are infallible");
    Ok((
        [
            (
                header::CONTENT_TYPE,
                "text/plain; version=0.0.4; charset=utf-8",
            ),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body,
    ))
}
