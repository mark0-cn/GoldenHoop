//! Forward only the core, installation-independent operations. The upstream
//! receives its own scoped token and a gateway-specific replay key.
use super::*;
use goldenhoop_core::request_fingerprint;
use tokio::sync::OwnedSemaphorePermit;

const DIGEST: &str = "x-content-sha256";

impl Fleet {
    fn member(&self, id: Uuid) -> Result<&Worker, ApiError> {
        self.members.get(&id).ok_or_else(unavailable)
    }

    fn upstream_key(&self, key: &str) -> Result<String, ApiError> {
        fingerprint(&(self.store.installation_id(), key))
    }
}

fn streamed(response: reqwest::Response, permit: Option<OwnedSemaphorePermit>) -> Response {
    let mut result = Response::builder().status(response.status());
    for header in [
        "content-type",
        "content-length",
        "cache-control",
        "retry-after",
        "x-request-id",
        "etag",
        "content-range",
        "accept-ranges",
        DIGEST,
    ] {
        if let Some(value) = response.headers().get(header) {
            result = result.header(header, value);
        }
    }
    let stream = response.bytes_stream().map(move |chunk| {
        let _hold = &permit;
        chunk
    });
    result
        .body(Body::from_stream(stream))
        .expect("validated upstream headers")
}

pub(super) async fn create(
    State(fleet): State<Shared>,
    headers: HeaderMap,
    ApiJson(spec): ApiJson<CreateSandbox>,
) -> Result<Response, HttpError> {
    let key = http::idempotency_key(&headers)?;
    let digest = request_fingerprint(&spec)?;
    let existing = fleet.store.fleet_assignment(key, &digest).await?;
    let candidate = match existing {
        Some(id) => id,
        None => fleet.choose(&spec, key).await?,
    };
    let acquire = |id| {
        fleet
            .member(id)?
            .in_flight
            .clone()
            .try_acquire_owned()
            .map_err(|_| unavailable())
    };
    let mut permit = acquire(candidate)?;
    let owner = if existing.is_some() {
        candidate
    } else {
        fleet
            .store
            .assign_fleet_worker(key, &digest, candidate)
            .await?
    };
    if owner != candidate {
        drop(permit);
        permit = acquire(owner)?;
    }
    let worker = fleet.member(owner)?;
    let reply = worker
        .send(
            worker
                .request(Method::POST, "/v1/sandboxes")
                .header("idempotency-key", fleet.upstream_key(key)?)
                .json(&spec),
        )
        .await?;
    if reply.status() != StatusCode::ACCEPTED {
        return Ok(streamed(reply, Some(permit)));
    }
    let result: SandboxCreated = decode(reply).await?;
    if result.operation.resource_id != result.sandbox.id || result.sandbox.profile != spec.profile {
        return Err(unavailable().into());
    }
    if existing.is_none()
        && let Some(sample) = worker.sample.write().await.as_mut()
    {
        sample.account_for_create(result.sandbox.id, &spec);
    }
    fleet
        .store
        .bind_fleet_resources(
            owner,
            &[
                (FleetResource::Sandbox, result.sandbox.id),
                (FleetResource::Operation, result.operation.id),
            ],
        )
        .await?;
    Ok((StatusCode::ACCEPTED, Json(result)).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Page {
    after: Option<Uuid>,
    limit: Option<u32>,
    #[serde(default)]
    partial: bool,
}

#[derive(serde::Serialize)]
pub(super) struct FleetPage {
    #[serde(flatten)]
    page: SandboxPage,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    unavailable_ids: Vec<Uuid>,
}

async fn lookup(fleet: &Fleet, owner: Uuid, id: Uuid) -> Result<Sandbox, ApiError> {
    let worker = fleet.member(owner)?;
    let _slot = worker
        .list_slots
        .acquire()
        .await
        .map_err(|_| unavailable())?;
    let item: Sandbox = worker.fetch(&format!("/v1/sandboxes/{id}")).await?;
    if item.id != id {
        return Err(unavailable());
    }
    Ok(item)
}

pub(super) async fn list(
    State(fleet): State<Shared>,
    ApiQuery(query): ApiQuery<Page>,
) -> Result<Json<FleetPage>, HttpError> {
    let limit = query.limit.unwrap_or(100);
    if !(1..=1000).contains(&limit) {
        return Err(invalid("page limit must be 1..1000").into());
    }
    // The public limit is a maximum, not a required page size. One fleet
    // page must not turn into thousands of concurrent backend requests.
    let limit = limit.min(100);
    let rows = fleet.store.fleet_sandboxes(query.after, limit + 1).await?;
    let more = rows.len() > limit as usize;
    // Advance by the scanned ledger rows even if the whole page is offline.
    // Existing SDKs require complete pages. Partial results are opt-in.
    let next_cursor = more.then(|| rows[limit as usize - 1].0);
    let deadline = Instant::now() + CONTROL_TIMEOUT;
    let fleet = &fleet;
    let mut pending = stream::iter(rows.into_iter().take(limit as usize))
        .map(|(id, owner)| async move {
            let result = tokio::time::timeout_at(deadline, lookup(fleet, owner, id)).await;
            (id, result)
        })
        .buffered(8);
    let mut items = Vec::new();
    let mut unavailable_ids = Vec::new();
    while let Some((id, result)) = pending.next().await {
        match result {
            Ok(Ok(item)) => items.push(item),
            _ if query.partial => unavailable_ids.push(id),
            _ => return Err(unavailable().into()),
        }
    }
    Ok(Json(FleetPage {
        page: SandboxPage { items, next_cursor },
        unavailable_ids,
    }))
}

pub(super) async fn forward(
    State(fleet): State<Shared>,
    ApiPath(id): ApiPath<Uuid>,
    request: Request,
) -> Result<Response, HttpError> {
    let path = request.uri().path();
    let kind = if path.starts_with("/v1/executions/") {
        FleetResource::Execution
    } else if path.starts_with("/v1/operations/") {
        FleetResource::Operation
    } else {
        FleetResource::Sandbox
    };
    let owner = fleet.store.fleet_owner(kind, id).await?;
    let worker = fleet.member(owner)?;
    let method = request.method().clone();
    let command = method == Method::POST && path.ends_with("/commands");
    let transition = matches!(kind, FleetResource::Sandbox)
        && (method == Method::DELETE && path.split('/').count() == 4
            || method == Method::POST && (path.ends_with("/pause") || path.ends_with("/resume")));
    let priority = method == Method::DELETE || path.ends_with("/cancel");
    let permit = if priority {
        None
    } else {
        let slots = if path.ends_with("/events") {
            &worker.events
        } else if path.ends_with("/files") || path.contains("/files/") {
            &worker.transfers
        } else {
            &worker.in_flight
        };
        Some(
            slots
                .clone()
                .try_acquire_owned()
                .map_err(|_| unavailable())?,
        )
    };
    let target = request
        .uri()
        .path_and_query()
        .ok_or_else(|| invalid("invalid route"))?
        .as_str();
    let mut pending = worker.request(method.clone(), target);
    if command || transition {
        pending = pending.header(
            "idempotency-key",
            fleet.upstream_key(http::idempotency_key(request.headers())?)?,
        );
    }
    for key in ["content-type", "last-event-id", "if-match", "range", DIGEST] {
        if request.headers().get_all(key).iter().count() > 1 {
            return Err(invalid("duplicated request header").into());
        }
        if let Some(value) = request.headers().get(key) {
            pending = pending.header(key, value);
        }
    }
    if method == Method::POST || method == Method::PUT {
        pending = pending.body(reqwest::Body::wrap_stream(
            request.into_body().into_data_stream(),
        ));
    }
    let deadline = if method == Method::PUT {
        Duration::from_secs(120)
    } else {
        CONTROL_TIMEOUT
    };
    let response = worker.send_with_deadline(pending, deadline).await?;
    if response.status() == StatusCode::ACCEPTED && command {
        let execution: Execution = decode(response).await?;
        if execution.sandbox_id != id {
            return Err(unavailable().into());
        }
        fleet
            .store
            .bind_fleet_resources(owner, &[(FleetResource::Execution, execution.id)])
            .await?;
        return Ok((StatusCode::ACCEPTED, Json(execution)).into_response());
    }
    if response.status() == StatusCode::ACCEPTED && transition {
        let operation: Operation = decode(response).await?;
        if operation.resource_id != id {
            return Err(unavailable().into());
        }
        fleet
            .store
            .bind_fleet_resources(owner, &[(FleetResource::Operation, operation.id)])
            .await?;
        return Ok((StatusCode::ACCEPTED, Json(operation)).into_response());
    }
    Ok(streamed(response, permit))
}
