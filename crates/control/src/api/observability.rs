use std::{fmt::Write, sync::Mutex, time::Duration};

use crate::worker::metrics::{Histogram, Sample};
use axum::{
    extract::State,
    http::{StatusCode, header},
    response::IntoResponse,
};
use chrono::Utc;
use goldenhoop_protocol::{ApiError, ErrorCode};
use goldenhoop_store::{LATENCY_MILLIS, Store};
use std::collections::BTreeMap;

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
    match tokio::time::timeout(SAMPLE_DEADLINE, app.store.worker_heartbeat()).await {
        Ok(Ok(Some(last))) if Store::is_worker_heartbeat_current(last, Utc::now()) => {
            StatusCode::NO_CONTENT
        }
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
    let (heartbeat, cleanup, operations, quota, jobs) =
        tokio::time::timeout(SAMPLE_DEADLINE, async {
            let heartbeat = app.store.worker_heartbeat().await?;
            let cleanup = app
                .store
                .cleanup_summary(now - chrono::Duration::seconds(STALE_SECONDS))
                .await?;
            let operations = app.store.operational_metrics(now).await?;
            let quota = app.store.installation_quota().await?.available;
            Ok::<_, ApiError>((
                heartbeat,
                cleanup,
                operations,
                quota,
                app.store.job_metrics(now).await?,
            ))
        })
        .await
        .map_err(|_| {
            ApiError::new(ErrorCode::BackendUnavailable, "metrics sampling timed out")
        })??;

    let age = heartbeat.map(|value| now.signed_duration_since(value).num_seconds());
    let ready = heartbeat.is_some_and(|value| Store::is_worker_heartbeat_current(value, now));
    let (requests, time) = *app
        .metrics
        .0
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let mut body = String::new();
    app.admission.metrics(&mut body);
    app.event_streams.metrics(&mut body);
    gauge(
        &mut body,
        "file_transfers_active",
        super::file_stream::TRANSFER_SLOTS - app.transfers.available_permits(),
    );
    for (name, value) in [
        ("worker_ready", i64::from(ready)),
        ("jobs_awaiting_approval", jobs[0]),
        ("jobs_scheduled", jobs[1]),
        ("jobs_running_or_cancelling", jobs[2]),
        ("jobs_oldest_due_seconds", jobs[3]),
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
    let mut histograms = BTreeMap::<(String, String), Histogram>::new();
    for bucket in operations.completed {
        histograms
            .entry((bucket.operation, bucket.outcome))
            .or_default()
            .add(bucket.upper_ms, bucket.count as u64, bucket.total_ms as u64);
    }
    if !histograms.is_empty() {
        body.push_str("# TYPE goldenhoop_lifecycle_seconds histogram\n");
        for ((op, outcome), histogram) in histograms {
            write_histogram(
                &mut body,
                "lifecycle",
                &format!("operation=\"{op}\",outcome=\"{outcome}\""),
                &histogram,
            );
        }
    }
    for (name, value) in [
        ("operations_pending", operations.pending_operations as u64),
        ("executions_pending", operations.pending_executions as u64),
        ("snapshots_retained", operations.retained_snapshots as u64),
        (
            "snapshots_cleanup_unconfirmed",
            operations.unconfirmed_snapshots as u64,
        ),
        (
            "artifacts_cleanup_unconfirmed",
            operations.unconfirmed_artifacts as u64,
        ),
        ("quota_sandboxes_available", quota.sandboxes),
        ("quota_cpu_millis_available", quota.cpu_millis),
        ("quota_memory_bytes_available", quota.memory_bytes),
        ("quota_pids_available", quota.pids),
    ] {
        gauge(&mut body, name, value);
    }
    gauge(
        &mut body,
        "oldest_cleanup_seconds",
        operations.oldest_cleanup_ms as f64 / 1000.0,
    );
    let (worker, nodes, disk) = tokio::join!(
        tokio::time::timeout(SAMPLE_DEADLINE, worker_samples(&app)),
        tokio::time::timeout(SAMPLE_DEADLINE, super::nodes::usage()),
        tokio::time::timeout(
            SAMPLE_DEADLINE,
            tokio::task::spawn_blocking(|| fs2::statvfs("/"))
        ),
    );
    if let Ok(Ok(Ok(disk))) = disk {
        gauge(&mut body, "disk_available_bytes", disk.available_space());
        gauge(
            &mut body,
            "disk_used_bytes",
            disk.total_space().saturating_sub(disk.free_space()),
        );
    }
    if let Ok(Ok(Some(usage))) = nodes {
        gauge(&mut body, "nodes_sampled", usage.count);
        if usage.count > 0 {
            gauge(&mut body, "nodes_cpu_millis", usage.cpu);
            gauge(&mut body, "nodes_memory_bytes", usage.ram);
            gauge(
                &mut body,
                "nodes_cpu_utilization_ratio",
                usage.cpu as f64 / usage.cpu_limit as f64,
            );
            gauge(
                &mut body,
                "nodes_memory_utilization_ratio",
                usage.ram as f64 / usage.ram_limit as f64,
            );
        }
    }
    if let Ok(Ok(worker)) = worker {
        render_worker(&mut body, worker);
    }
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

fn gauge(body: &mut String, name: &str, value: impl std::fmt::Display) {
    writeln!(
        body,
        "# TYPE goldenhoop_{name} gauge\ngoldenhoop_{name} {value}"
    )
    .unwrap();
}

fn write_histogram(body: &mut String, kind: &str, labels: &str, h: &Histogram) {
    let name = format!("goldenhoop_{kind}_seconds");
    for (upper, count) in LATENCY_MILLIS.iter().zip(&h.buckets) {
        writeln!(
            body,
            "{name}_bucket{{{labels},le=\"{}\"}} {count}",
            *upper as f64 / 1000.0
        )
        .unwrap();
    }
    writeln!(body, "{name}_bucket{{{labels},le=\"+Inf\"}} {}", h.count).unwrap();
    writeln!(body, "{name}_count{{{labels}}} {}", h.count).unwrap();
    writeln!(
        body,
        "{name}_sum{{{labels}}} {}",
        h.total_ms as f64 / 1000.0
    )
    .unwrap();
}

async fn worker_samples(app: &super::App) -> Result<Sample, ApiError> {
    let workers = app.store.registered_workers().await?;
    let samples = futures_util::future::try_join_all(
        workers
            .iter()
            .map(|worker| super::call_selected::<Sample>(app, worker, "/internal/metrics", &())),
    )
    .await?;
    let mut total = Sample::default();
    for sample in samples {
        total.cleanup_failures = total
            .cleanup_failures
            .saturating_add(sample.cleanup_failures);
        total.residues = total.residues.saturating_add(sample.residues);
        total.checkpoint_disk = total.checkpoint_disk.or(sample.checkpoint_disk);
        for (name, q) in sample.queues {
            let out = total.queues.entry(name).or_default();
            out.depth = out.depth.saturating_add(q.depth);
            out.active = out.active.saturating_add(q.active);
            out.limit = out.limit.saturating_add(q.limit);
            out.reduced |= q.reduced;
        }
        for (name, h) in sample.histograms {
            let out = total.histograms.entry(name).or_default();
            out.count = out.count.saturating_add(h.count);
            out.failures = out.failures.saturating_add(h.failures);
            out.total_ms = out.total_ms.saturating_add(h.total_ms);
            out.buckets.resize(LATENCY_MILLIS.len(), 0);
            for (slot, n) in out.buckets.iter_mut().zip(h.buckets) {
                *slot = slot.saturating_add(n);
            }
        }
    }
    Ok(total)
}

fn render_worker(body: &mut String, sample: Sample) {
    gauge(
        body,
        "scheduler_pressure",
        u8::from(sample.queues.values().any(|q| q.reduced)),
    );
    body.push_str("# TYPE goldenhoop_scheduler_inflight gauge\n");
    body.push_str("# HELP goldenhoop_scheduler_queue_depth Buffered IDs waiting for a worker slot, excluding durable backlog.\n# TYPE goldenhoop_scheduler_queue_depth gauge\n# TYPE goldenhoop_scheduler_concurrency_limit gauge\n");
    for (class, queue) in sample.queues {
        if matches!(
            class.as_str(),
            "command" | "cleanup" | "lifecycle" | "inspection" | "artifact"
        ) {
            writeln!(
                body,
                "goldenhoop_scheduler_inflight{{class=\"{class}\"}} {}",
                queue.active
            )
            .unwrap();
            writeln!(
                body,
                "goldenhoop_scheduler_queue_depth{{class=\"{class}\"}} {}",
                queue.depth
            )
            .unwrap();
            writeln!(
                body,
                "goldenhoop_scheduler_concurrency_limit{{class=\"{class}\"}} {}",
                queue.limit
            )
            .unwrap();
        }
    }
    if let Some((total, free, limit)) = sample.checkpoint_disk {
        gauge(body, "checkpoint_disk_bytes", total);
        gauge(body, "checkpoint_disk_available_bytes", free);
        gauge(body, "checkpoint_limit_bytes", limit);
    }
    writeln!(
        body,
        "# TYPE goldenhoop_cleanup_failures_total counter\ngoldenhoop_cleanup_failures_total {}",
        sample.cleanup_failures
    )
    .unwrap();
    writeln!(
        body,
        "# TYPE goldenhoop_artifact_residues_total counter\ngoldenhoop_artifact_residues_total {}",
        sample.residues
    )
    .unwrap();
    body.push_str("# TYPE goldenhoop_worker_action_seconds histogram\n# TYPE goldenhoop_worker_action_failures_total counter\n");
    for (kind, histogram) in sample.histograms {
        if !matches!(
            kind.as_str(),
            "s3_read"
                | "s3_write"
                | "s3_delete"
                | "s3_list"
                | "reconcile"
                | "placement"
                | "create_dispatch"
                | "command_dispatch"
        ) {
            continue;
        }
        let labels = format!("action=\"{kind}\"");
        write_histogram(body, "worker_action", &labels, &histogram);
        writeln!(
            body,
            "goldenhoop_worker_action_failures_total{{{labels}}} {}",
            histogram.failures
        )
        .unwrap();
    }
}
