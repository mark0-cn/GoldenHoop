//! The job API binds commands to their original sandbox and delegates execution to its worker.
use super::*;
use crate::security::Principal;
use axum::Extension;

fn actor(principal: &Principal) -> Result<Option<Uuid>, ApiError> {
    principal.require(KeyPermission::Read)?;
    Ok(principal.key.as_ref().map(|key| key.id))
}

#[utoipa::path(get,path="/v1/jobs",operation_id="listJobs",tag="optional",
    params(("after"=Option<Uuid>,Query),("limit"=Option<u32>,Query)),
    responses((status=200,description="Visible jobs in this installation",body=JobPage),
        (status="default",description="Unavailable",body=ApiError)))]
pub(super) async fn all(
    State(app): State<AppState>,
    ApiQuery(query): ApiQuery<PageQuery>,
) -> Result<Json<JobPage>, HttpError> {
    Ok(Json(
        app.store
            .jobs(None, query.after, query.limit.unwrap_or(50))
            .await?,
    ))
}

#[utoipa::path(get,path="/v1/sandboxes/{id}/jobs",operation_id="listSandboxJobs",tag="optional",
    params(("id"=Uuid,Path),("after"=Option<Uuid>,Query),("limit"=Option<u32>,Query)),
    responses((status=200,description="Job history without command arguments",body=JobPage),
        (status="default",description="Unavailable",body=ApiError)))]
pub(super) async fn list(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    ApiQuery(query): ApiQuery<PageQuery>,
) -> Result<Json<JobPage>, HttpError> {
    Ok(Json(
        app.store
            .jobs(Some(id), query.after, query.limit.unwrap_or(50))
            .await?,
    ))
}

#[utoipa::path(post,path="/v1/sandboxes/{id}/jobs",operation_id="submitJob",tag="optional",
    params(("id"=Uuid,Path),("idempotency-key"=String,Header)),request_body=JobSpec,
    responses((status=202,description="Accepted schedule, execution is asynchronous",body=Job),
        (status="default",description="Unavailable",body=ApiError)))]
pub(super) async fn submit(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    Extension(principal): Extension<Principal>,
    headers: HeaderMap,
    ApiJson(spec): ApiJson<JobSpec>,
) -> Result<(StatusCode, Json<Job>), HttpError> {
    let actor = actor(&principal)?;
    let sandbox = app.store.sandbox(id).await?.sandbox;
    profile(&app, &sandbox.profile, Some(Capability::Commands)).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(
            app.store
                .submit_job(id, &spec, idempotency_key(&headers)?, actor)
                .await?,
        ),
    ))
}

#[utoipa::path(get,path="/v1/sandboxes/{id}/jobs/{job}",operation_id="reviewJobCommand",tag="optional",
    params(("id"=Uuid,Path),("job"=Uuid,Path)),
    responses((status=200,description="Exact command for operator review",body=CommandSpec),
        (status="default",description="Unavailable",body=ApiError)))]
pub(super) async fn review(
    State(app): State<AppState>,
    ApiPath((id, job)): ApiPath<(Uuid, Uuid)>,
    Extension(principal): Extension<Principal>,
) -> Result<Json<CommandSpec>, HttpError> {
    Ok(Json(
        app.store.job_command(id, job, actor(&principal)?).await?,
    ))
}

#[utoipa::path(post,path="/v1/sandboxes/{id}/jobs/{job}",operation_id="controlJob",tag="optional",
    params(("id"=Uuid,Path),("job"=Uuid,Path),("idempotency-key"=String,Header)),request_body=JobControl,
    responses((status=200,description="Confirmed schedule state. Cancellation may still be pending",body=Job),
        (status="default",description="Unavailable",body=ApiError)))]
pub(super) async fn control(
    State(app): State<AppState>,
    ApiPath((id, job)): ApiPath<(Uuid, Uuid)>,
    Extension(principal): Extension<Principal>,
    headers: HeaderMap,
    ApiJson(change): ApiJson<JobControl>,
) -> Result<Json<Job>, HttpError> {
    Ok(Json(
        app.store
            .control_job(
                id,
                job,
                &change,
                idempotency_key(&headers)?,
                actor(&principal)?,
            )
            .await?,
    ))
}

#[utoipa::path(get,path="/v1/sandboxes/{id}/handoff",operation_id="getHandoff",tag="optional",
    params(("id"=Uuid,Path)),responses((status=200,description="Current admission hold",body=Handoff),
        (status="default",description="Unavailable",body=ApiError)))]
pub(super) async fn handoff(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<Handoff>, HttpError> {
    Ok(Json(app.store.handoff(id).await?))
}

#[utoipa::path(post,path="/v1/sandboxes/{id}/handoff",operation_id="setHandoff",tag="optional",
    params(("id"=Uuid,Path),("idempotency-key"=String,Header)),request_body=ChangeHandoff,
    responses((status=200,description="Operator-only control window",body=Handoff),
        (status="default",description="Unavailable",body=ApiError)))]
pub(super) async fn change_handoff(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    Extension(principal): Extension<Principal>,
    headers: HeaderMap,
    ApiJson(change): ApiJson<ChangeHandoff>,
) -> Result<Json<Handoff>, HttpError> {
    if principal.key.is_some() {
        return Err(ApiError::new(
            ErrorCode::Forbidden,
            "only an administrator can change human control",
        )
        .into());
    }
    let value = app
        .store
        .change_handoff(id, &change, idempotency_key(&headers)?)
        .await?;
    ack(
        &app.store,
        id,
        if value.active {
            ActivityKind::HumanControl
        } else {
            ActivityKind::AgentControl
        },
        None,
    )
    .await;
    Ok(Json(value))
}

// Never encourage repeating a completed filesystem mutation if its display record failed.
pub(super) async fn ack(store: &Store, id: Uuid, kind: ActivityKind, path: Option<String>) {
    if store.record_activity(id, kind, path).await.is_err() {
        eprintln!("sandbox timeline update unavailable");
    }
}
#[utoipa::path(get,path="/v1/sandboxes/{id}/timeline",operation_id="sandboxTimeline",tag="optional",
    params(("id"=Uuid,Path)),responses((status=200,description="Command outcomes and recent file and desktop operations",body=SandboxTimeline),
        (status="default",description="Unavailable",body=ApiError)))]
pub(super) async fn timeline(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<SandboxTimeline>, HttpError> {
    Ok(Json(app.store.sandbox_timeline(id).await?))
}
