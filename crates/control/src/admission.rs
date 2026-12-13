//! One admission budget for the service, shared across routes. A burst of
//! creates or uploads must leave capacity to cancel jobs and release sandboxes.
use crate::http::HttpError;
use axum::{
    body::{Body, HttpBody as _},
    extract::{Request, State},
    http::{Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use futures_util::StreamExt;
use goldenhoop_protocol::{ApiError, ErrorCode};
use std::{
    fmt::Write,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Semaphore, SemaphorePermit};

const MAX_WAIT: Duration = Duration::from_millis(100);
const BODY_IDLE: Duration = Duration::from_secs(25);
const BODY_WAIT: Duration = Duration::from_secs(300);

pub(crate) struct Admission {
    work: Semaphore,
    waiting: Semaphore,
    cleanup: Semaphore,
    management: Semaphore,
    limit: usize,
    reserved: usize,
    body_idle: Duration,
    rejected: AtomicU64,
    queue_timeouts: AtomicU64,
    body_timeouts: AtomicU64,
}

impl Admission {
    pub(crate) fn configured() -> Result<Arc<Self>, ApiError> {
        let limit = match std::env::var("GOLDENHOOP_API_CONCURRENCY") {
            Err(std::env::VarError::NotPresent) => 64,
            value => value
                .ok()
                .and_then(|s| s.parse().ok())
                .filter(|n| (1..=4096).contains(n))
                .ok_or_else(|| {
                    ApiError::new(
                        ErrorCode::InvalidRequest,
                        "GOLDENHOOP_API_CONCURRENCY must be an integer from 1 to 4096",
                    )
                })?,
        };
        Ok(Arc::new(Self::with_limit(limit)))
    }

    fn with_limit(limit: usize) -> Self {
        let reserved = (limit / 8).clamp(1, 16);
        Self {
            work: Semaphore::new(limit),
            waiting: Semaphore::new(limit),
            cleanup: Semaphore::new(reserved),
            management: Semaphore::new(reserved),
            limit,
            reserved,
            body_idle: BODY_IDLE,
            rejected: AtomicU64::new(0),
            queue_timeouts: AtomicU64::new(0),
            body_timeouts: AtomicU64::new(0),
        }
    }

    async fn enter(&self, method: &Method, path: &str) -> Option<SemaphorePermit<'_>> {
        let reserve = if method == Method::DELETE
            || (method == Method::POST
                && (path.ends_with("/cancel") || path.ends_with("/hibernate")))
        {
            Some(&self.cleanup)
        } else if matches!(path, "/healthz" | "/readyz" | "/metrics" | "/v1/quota") {
            Some(&self.management)
        } else {
            None
        };
        if let Some(permit) = reserve.and_then(|pool| pool.try_acquire().ok()) {
            return Some(permit);
        }
        if let Ok(permit) = self.work.try_acquire() {
            return Some(permit);
        }
        let _queued = self.waiting.try_acquire().ok()?;
        match tokio::time::timeout(MAX_WAIT, self.work.acquire()).await {
            Ok(permit) => permit.ok(),
            Err(_) => {
                self.queue_timeouts.fetch_add(1, Ordering::Relaxed);
                None
            }
        }
    }

    pub(crate) fn metrics(&self, output: &mut String) {
        for (name, kind, value) in [
            ("concurrency_limit", "gauge", self.limit as u64),
            ("reserved_per_class", "gauge", self.reserved as u64),
            (
                "cleanup_inflight",
                "gauge",
                (self.reserved - self.cleanup.available_permits()) as u64,
            ),
            (
                "management_inflight",
                "gauge",
                (self.reserved - self.management.available_permits()) as u64,
            ),
            (
                "inflight",
                "gauge",
                (self.limit - self.work.available_permits()) as u64,
            ),
            (
                "queued",
                "gauge",
                (self.limit - self.waiting.available_permits()) as u64,
            ),
            (
                "rejected_total",
                "counter",
                self.rejected.load(Ordering::Relaxed),
            ),
            (
                "queue_timeouts_total",
                "counter",
                self.queue_timeouts.load(Ordering::Relaxed),
            ),
            (
                "body_timeouts_total",
                "counter",
                self.body_timeouts.load(Ordering::Relaxed),
            ),
        ] {
            writeln!(
                output,
                "# TYPE goldenhoop_api_{name} {kind}\ngoldenhoop_api_{name} {value}"
            )
            .expect("writing to a string");
        }
    }
}

pub(crate) async fn limit(
    State(budget): State<Arc<Admission>>,
    request: Request,
    next: Next,
) -> Response {
    let Some(_permit) = budget.enter(request.method(), request.uri().path()).await else {
        budget.rejected.fetch_add(1, Ordering::Relaxed);
        let mut error = ApiError::new(
            ErrorCode::QuotaExceeded,
            "request queue is full; retry with the same request key",
        );
        error.retryable = true;
        return HttpError::from(error).into_response();
    };
    if !matches!(*request.method(), Method::POST | Method::PUT) || request.body().is_end_stream() {
        return next.run(request).await;
    }
    let timed_out = Arc::new(AtomicBool::new(false));
    let request = request.map(|body| bounded_input(body, budget.body_idle, timed_out.clone()));
    let result = next.run(request).await;
    if timed_out.load(Ordering::Acquire) {
        budget.body_timeouts.fetch_add(1, Ordering::Relaxed);
        let mut error = ApiError::new(
            ErrorCode::DeadlineExceeded,
            "timed out reading the request body",
        );
        error.retryable = true;
        return HttpError(error, Some(StatusCode::REQUEST_TIMEOUT)).into_response();
    }
    result
}

// Charge only time spent awaiting client bytes. Authorization, storage, and
// runtime calls between chunks must not consume the client's read budget.
fn bounded_input(body: Body, idle: Duration, expired: Arc<AtomicBool>) -> Body {
    let mut incoming = body.into_data_stream();
    Body::from_stream(async_stream::stream! {
        let mut remaining = BODY_WAIT;
        loop {
            let before = tokio::time::Instant::now();
            let next = tokio::time::timeout(idle.min(remaining), incoming.next()).await;
            remaining = remaining.saturating_sub(before.elapsed());
            match next {
                Ok(None) => break,
                Ok(Some(frame)) if !remaining.is_zero() => yield frame,
                _ => {
                    expired.store(true, Ordering::Release);
                    yield Err(axum::Error::new(std::io::Error::from(std::io::ErrorKind::TimedOut)));
                    break;
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router, middleware,
        routing::{get, post},
    };
    use tower::ServiceExt;

    #[tokio::test]
    async fn queued_requests_are_fifo_and_cancellation_releases_the_slot() {
        let budget = Admission::with_limit(2);
        let first = budget.work.acquire().await.unwrap();
        let second = budget.work.acquire().await.unwrap();
        let mut left = Box::pin(budget.enter(&Method::GET, "/v1/profiles"));
        let mut right = Box::pin(budget.enter(&Method::GET, "/v1/profiles"));
        assert!(futures_util::poll!(&mut left).is_pending());
        assert!(futures_util::poll!(&mut right).is_pending());
        assert_eq!(budget.waiting.available_permits(), 0);
        drop(first);
        assert!(futures_util::poll!(&mut right).is_pending());
        let admitted = left.await.unwrap();
        drop(right);
        assert_eq!(budget.waiting.available_permits(), 2);
        drop((admitted, second));
        assert_eq!(budget.work.available_permits(), 2);
    }

    fn routes(budget: Arc<Admission>) -> Router {
        Router::new()
            .route("/work", post(|_: String| async { StatusCode::NO_CONTENT }))
            .route("/readyz", get(|| async { StatusCode::NO_CONTENT }))
            .layer(middleware::from_fn_with_state(budget, limit))
    }

    #[tokio::test]
    async fn a_stalled_body_releases_capacity_and_does_not_time_out_handler_work() {
        let mut account = Admission::with_limit(1);
        account.body_idle = Duration::from_millis(20);
        let account = Arc::new(account);
        let router = routes(account.clone());
        let body = Body::from_stream(futures_util::stream::pending::<
            Result<String, std::io::Error>,
        >());
        let request = Request::post("/work").body(body).unwrap();
        let response = router.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::REQUEST_TIMEOUT);
        assert_eq!(account.body_timeouts.load(Ordering::Relaxed), 1);
        assert_eq!(account.work.available_permits(), 1);
        let request = Request::post("/work").body(Body::from("complete")).unwrap();
        assert_eq!(
            router.oneshot(request).await.unwrap().status(),
            StatusCode::NO_CONTENT
        );
        let flag = Arc::new(AtomicBool::new(false));
        let mut input = bounded_input(
            Body::from("delayed handler"),
            account.body_idle,
            flag.clone(),
        )
        .into_data_stream();
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert!(input.next().await.unwrap().is_ok());
        assert!(!flag.load(Ordering::Acquire));
    }

    #[tokio::test]
    async fn queue_deadline_reports_retryable_overload_and_then_recovers() {
        let budget = Arc::new(Admission::with_limit(1));
        let router = routes(budget.clone());
        let occupied = budget.work.acquire().await.unwrap();
        let request = Request::post("/work").body(Body::from("body")).unwrap();
        let response = router.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(response.headers()["retry-after"], "1");
        let bytes = axum::body::to_bytes(response.into_body(), 2048)
            .await
            .unwrap();
        let error: ApiError = serde_json::from_slice(&bytes).unwrap();
        assert!(error.retryable);
        let request = Request::get("/readyz").body(Body::empty()).unwrap();
        assert_eq!(
            router.oneshot(request).await.unwrap().status(),
            StatusCode::NO_CONTENT
        );
        drop(occupied);
        let mut metrics = String::new();
        budget.metrics(&mut metrics);
        for name in [
            "inflight 0",
            "queued 0",
            "rejected_total 1",
            "queue_timeouts_total 1",
        ] {
            assert!(metrics.contains(&format!("goldenhoop_api_{name}\n")));
        }
    }

    #[tokio::test]
    async fn full_request_queue_keeps_cleanup_and_health_available() {
        let budget = Admission::with_limit(1);
        let request = budget.enter(&Method::POST, "/v1/sandboxes").await.unwrap();
        let queued = budget.waiting.acquire().await.unwrap();
        assert!(budget.enter(&Method::GET, "/v1/profiles").await.is_none());
        let cleanup = budget
            .enter(&Method::DELETE, "/v1/sandboxes/1")
            .await
            .unwrap();
        let inspect = budget.enter(&Method::GET, "/readyz").await.unwrap();
        assert!(
            budget
                .enter(&Method::POST, "/v1/executions/1/cancel")
                .await
                .is_none()
        );
        drop((request, queued, cleanup, inspect));
        assert!(budget.enter(&Method::POST, "/v1/sandboxes").await.is_some());
    }
}
