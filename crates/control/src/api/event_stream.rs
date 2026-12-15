//! Coalesce live execution reads. Subscribers own their replay cursor and
//! never queue output in memory while their network connection is stalled.
use super::*;
use std::{
    collections::HashMap,
    fmt::Write,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use tokio::time::Instant;

const RECHECK: Duration = Duration::from_secs(2);
const MAX_STREAMS: usize = 128;

pub(super) struct Hub {
    slots: Arc<Semaphore>,
    active: Mutex<Registry>,
    cache_hits: AtomicU64,
    refreshes: AtomicU64,
}

#[derive(Default)]
struct Registry {
    feeds: HashMap<Uuid, (Arc<Feed>, usize)>,
    listener: Option<tokio::task::JoinHandle<()>>,
}

impl Default for Hub {
    fn default() -> Self {
        Self {
            slots: Arc::new(Semaphore::new(MAX_STREAMS)),
            active: Mutex::default(),
            cache_hits: AtomicU64::default(),
            refreshes: AtomicU64::default(),
        }
    }
}

#[derive(Default)]
struct Feed {
    revision: watch::Sender<u64>,
    latest: tokio::sync::Mutex<Option<Arc<Page>>>,
}

struct Page {
    after: u64,
    through: u64,
    events: Vec<ExecutionEvent>,
    terminal: bool,
    more: bool,
    revision: u64,
    expires: Instant,
}

struct Subscription {
    app: AppState,
    id: Uuid,
    feed: Arc<Feed>,
    _permit: OwnedSemaphorePermit,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let mut registry = self
            .app
            .event_streams
            .active
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (_, count) = registry
            .feeds
            .get_mut(&self.id)
            .expect("registered subscriber");
        *count -= 1;
        if *count == 0 {
            registry.feeds.remove(&self.id);
        }
        if registry.feeds.is_empty()
            && let Some(task) = registry.listener.take()
        {
            task.abort();
        }
    }
}

impl Hub {
    pub(super) fn metrics(&self, body: &mut String) {
        let distinct = self
            .active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .feeds
            .len();
        for (name, kind, value) in [
            (
                "connections",
                "gauge",
                (MAX_STREAMS - self.slots.available_permits()) as u64,
            ),
            ("executions", "gauge", distinct as u64),
            (
                "cache_hits_total",
                "counter",
                self.cache_hits.load(Ordering::Relaxed),
            ),
            (
                "refreshes_total",
                "counter",
                self.refreshes.load(Ordering::Relaxed),
            ),
        ] {
            writeln!(body, "# TYPE goldenhoop_execution_stream_{name} {kind}\ngoldenhoop_execution_stream_{name} {value}")
                .expect("writing to a string");
        }
    }

    fn subscribe(&self, app: AppState, id: Uuid, terminal: bool) -> Result<Subscription, ApiError> {
        let permit = self.slots.clone().try_acquire_owned().map_err(|_| {
            ApiError::new(
                ErrorCode::QuotaExceeded,
                "execution stream connection limit reached",
            )
        })?;
        let mut registry = self.active.lock().unwrap_or_else(|e| e.into_inner());
        if !terminal && registry.listener.is_none() {
            registry.listener = Some(tokio::spawn(listen(app.clone())));
        }
        let (feed, count) = registry.feeds.entry(id).or_default();
        *count += 1;
        Ok(Subscription {
            app,
            id,
            feed: feed.clone(),
            _permit: permit,
        })
    }

    fn invalidate(&self, id: Uuid) {
        let registry = self.active.lock().unwrap_or_else(|e| e.into_inner());
        let wake = |feed: &Arc<Feed>| feed.revision.send_modify(|v| *v = v.wrapping_add(1));
        if id.is_nil() {
            registry.feeds.values().for_each(|(feed, _)| wake(feed));
        } else if let Some((feed, _)) = registry.feeds.get(&id) {
            wake(feed);
        }
    }
}

async fn listen(app: AppState) {
    // Both roles can run in one process or in separate processes. In either case
    // losing a hint merely delays a read until its bounded fallback deadline.
    let mut local = app.store.execution_commits();
    let remote = async {
        loop {
            let retry_at = Instant::now() + RECHECK;
            let _ = receive_hints(&app).await;
            tokio::time::sleep_until(retry_at).await;
        }
    };
    tokio::pin!(remote);
    loop {
        tokio::select! {
            id = local.recv() => app.event_streams.invalidate(id),
            _ = &mut remote => return,
        }
    }
}

async fn receive_hints(app: &App) -> Option<()> {
    let workers = app.store.registered_workers().await.ok()?;
    let streams = workers
        .into_iter()
        .map(|worker| Box::pin(worker_hints(app, worker)));
    futures_util::future::select_all(streams).await;
    Some(())
}
async fn worker_hints(app: &App, worker: goldenhoop_store::WorkerRegistration) -> Option<()> {
    let mut response = worker_request(
        app,
        &worker,
        reqwest::Method::POST,
        "internal/execution-updates",
    )
    .ok()?
    .timeout(Duration::from_secs(60))
    .send()
    .await
    .ok()?
    .error_for_status()
    .ok()?;
    // HTTP frames do not necessarily align with the fixed-size UUID records.
    let mut frame = [0_u8; 16];
    let mut used = 0;
    while let Some(chunk) = response.chunk().await.ok()? {
        for byte in chunk {
            frame[used] = byte;
            used += 1;
            if used == frame.len() {
                app.event_streams.invalidate(Uuid::from_bytes(frame));
                used = 0;
            }
        }
    }
    Some(())
}

impl Subscription {
    async fn page(&self, after: u64, revision: u64) -> Result<Arc<Page>, ApiError> {
        let mut latest = self.feed.latest.lock().await;
        if let Some(page) = latest.as_ref()
            && after >= page.after
            && after <= page.through
            && (after < page.through
                || page.terminal
                || (!page.more && revision == page.revision && Instant::now() < page.expires))
        {
            self.app
                .event_streams
                .cache_hits
                .fetch_add(1, Ordering::Relaxed);
            return Ok(page.clone());
        }
        // A terminal snapshot and all its earlier output were committed atomically.
        self.app
            .event_streams
            .refreshes
            .fetch_add(1, Ordering::Relaxed);
        let (high, terminal) = self.app.store.execution_progress(self.id).await?;
        let events = if after < high {
            self.app
                .store
                .stream_execution_events(self.id, after)
                .await?
        } else {
            Vec::new()
        };
        let through = events.last().map_or(after, |e| e.sequence);
        if after > high
            || (after < high && events.is_empty())
            || events.iter().enumerate().any(|(i, event)| {
                event.execution_id != self.id
                    || event.sequence != after + i as u64 + 1
                    || (terminal && event.sequence > high)
            })
        {
            return Err(ApiError::new(
                ErrorCode::Internal,
                "event history does not match its persisted cursor",
            ));
        }
        let page = Arc::new(Page {
            after,
            through,
            events,
            terminal: terminal && through == high,
            more: through != high,
            revision,
            expires: Instant::now() + RECHECK,
        });
        // A late subscriber replaying older pages must not evict the live tail.
        if latest.as_ref().is_none_or(|prior| through >= prior.through) {
            *latest = Some(page.clone());
        }
        Ok(page)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct EventsQuery {
    pub(super) after: Option<u64>,
}
#[utoipa::path(
    get, path = "/v1/executions/{id}/events", operation_id = "streamExecutionEvents",
    summary = "Stream persisted command output and completion events",
    params(("id" = Uuid, Path, description = "Execution ID"), ("after" = Option<u64>, Query, description = "Sequence to resume after"), ("Last-Event-ID" = Option<String>, Header, description = "Execution UUID and sequence separated by a colon")),
    responses((status = 200, description = "Server-sent events; EOF alone does not establish success", body = String, content_type = "text/event-stream"),
        (status = "default", description = "Request rejected or a backend is unavailable", body = ApiError))
)]
pub(super) async fn events(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    headers: HeaderMap,
    ApiQuery(query): ApiQuery<EventsQuery>,
) -> Result<Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>>, HttpError> {
    let header_cursor = headers
        .get("last-event-id")
        .map(|value| {
            let (execution, sequence) = value
                .to_str()
                .ok()
                .and_then(|value| value.rsplit_once(':'))
                .ok_or_else(|| ApiError::new(ErrorCode::InvalidRequest, "invalid Last-Event-ID"))?;
            if Uuid::parse_str(execution).ok() != Some(id) {
                return Err(ApiError::new(
                    ErrorCode::InvalidRequest,
                    "Last-Event-ID belongs to another execution",
                ));
            }
            sequence.parse::<u64>().map_err(|_| {
                ApiError::new(ErrorCode::InvalidRequest, "invalid Last-Event-ID sequence")
            })
        })
        .transpose()?;
    if query
        .after
        .zip(header_cursor)
        .is_some_and(|(left, right)| left != right)
    {
        return Err(ApiError::new(ErrorCode::InvalidRequest, "event cursors disagree").into());
    }
    let mut cursor = header_cursor.or(query.after).unwrap_or(0);
    let (high, terminal) = app.store.execution_progress(id).await?;
    if cursor > high {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "event cursor is ahead of persisted history",
        )
        .into());
    }
    let subscription = app.event_streams.subscribe(app.clone(), id, terminal)?;
    let mut changes = subscription.feed.revision.subscribe();
    let stream = async_stream::stream! {
        loop {
            let revision = *changes.borrow_and_update();
            let page = match subscription.page(cursor, revision).await {
                Ok(page) => page,
                Err(error) => {
                    if let Ok(event) = Event::default().event("error").json_data(error) {
                        yield Ok(event);
                    }
                    break;
                }
            };
            for event in &page.events[(cursor - page.after) as usize..] {
                cursor = event.sequence;
                match Event::default().id(format!("{id}:{cursor}")).event("execution").json_data(event) {
                    Ok(event) => yield Ok::<Event, Infallible>(event),
                    Err(_) => return,
                }
            }
            if page.terminal { break; }
            if page.more || page.revision != revision { continue; }
            let _ = tokio::time::timeout_at(page.expires, changes.changed()).await;
        }
    };
    Ok(Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(10))
            .text("heartbeat"),
    ))
}
