//! A generation selects exactly one capture and one restore. Mutations forward
//! a store-derived key to the worker, then verify its durable record.
use super::*;
use crate::security::Principal;
use axum::Extension;
use std::num::NonZeroU64;

pub(crate) const STATE_PATH: &str = "/v1/workspaces/{id}/desktop-state";
pub(crate) const HIBERNATE_PATH: &str = "/v1/workspaces/{id}/desktop/{generation}/hibernate";
pub(crate) const RESUME_PATH: &str = "/v1/workspaces/{id}/desktop/{generation}/resume";
pub(crate) const DISCARD_PATH: &str = "/v1/workspaces/{id}/desktop/{generation}/discard";

pub(crate) fn is_route(path: &str) -> bool {
    matches!(
        path,
        STATE_PATH | HIBERNATE_PATH | RESUME_PATH | DISCARD_PATH
    )
}

fn scope(principal: &Principal) -> &KeyResources {
    principal
        .key
        .as_ref()
        .map_or(&KeyResources::All, |key| &key.resources)
}

#[utoipa::path(get, path="/v1/workspaces", operation_id="listDesktopWorkspaces",
    summary="List desktop workspaces, including hibernated generations",
    params(("after"=Option<Uuid>, Query, description="Previous page cursor"),
           ("limit"=Option<u32>, Query, description="Page size, 1 to 100")),
    responses((status=200, description="Current desktop states", body=DesktopPage),
              (status="default", description="Unavailable or denied", body=ApiError)))]
pub(super) async fn list(
    State(app): State<AppState>,
    Extension(p): Extension<Principal>,
    ApiQuery(query): ApiQuery<PageQuery>,
) -> Result<Json<DesktopPage>, HttpError> {
    if !matches!(scope(&p), KeyResources::All) {
        return Err(ApiError::new(
            ErrorCode::Forbidden,
            "listing workspaces requires global read access",
        )
        .into());
    }
    Ok(Json(
        app.store
            .visible_desktops(query.after, query.limit.unwrap_or(30), p.key.is_none())
            .await?,
    ))
}

#[utoipa::path(get, path="/v1/workspaces/{id}/desktop-state", operation_id="getDesktopLifecycle",
    summary="Read a workspace across hibernation and restoration",
    params(("id"=Uuid, Path, description="Stable workspace ID")),
    responses((status=200,description="Current durable state",body=DesktopLifecycleState),
              (status="default",description="Rejected or unavailable",body=ApiError)))]
pub(super) async fn state(
    State(app): State<AppState>,
    Extension(p): Extension<Principal>,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<DesktopLifecycleState>, HttpError> {
    Ok(Json(app.store.scoped_desktop_state(id, scope(&p)).await?))
}

#[utoipa::path(post, path="/v1/workspaces/{id}/desktop/{generation}/hibernate", operation_id="hibernateDesktop",
    summary="Capture the current workspace and collect its source VM",
    params(("id"=Uuid,Path,description="Workspace"),("generation"=u64,Path,minimum=1,description="Expected generation")),
    responses((status=202,description="Capture admitted or replayed; poll the workspace state",body=DesktopLifecycleState),
              (status="default",description="Rejected or unavailable",body=ApiError)))]
pub(super) async fn hibernate(
    State(app): State<AppState>,
    Extension(p): Extension<Principal>,
    ApiPath((id, generation)): ApiPath<(Uuid, NonZeroU64)>,
) -> Result<(StatusCode, Json<DesktopLifecycleState>), HttpError> {
    let resources = scope(&p);
    if let Some(plan) = app
        .store
        .desktop_hibernate_plan(id, generation, resources)
        .await?
    {
        let request = CreateSnapshot {
            kind: SnapshotKind::MemoryAndDisk,
        };
        let reply: SnapshotCreated = worker_call(
            &app,
            "internal/snapshots",
            &crate::InternalSnapshotCall {
                sandbox_id: plan.source_id,
                request: request.clone(),
                idempotency_key: plan.idempotency_key.clone(),
            },
        )
        .await?;
        let stored = app
            .store
            .prior_snapshot_request(plan.source_id, &request, &plan.idempotency_key)
            .await?;
        if stored.is_none_or(|s| {
            s.snapshot.id != reply.snapshot.id
                || s.operation.id != reply.operation.id
                || s.snapshot.source_sandbox_id != plan.source_id
                || s.snapshot.kind != SnapshotKind::MemoryAndDisk
        }) {
            return Err(ApiError::new(
                ErrorCode::BackendUnavailable,
                "desktop capture is not durably bound",
            )
            .into());
        }
    }
    let state = app.store.scoped_desktop_state(id, resources).await?;
    if state.generation == generation && state.phase == DesktopPhase::Active {
        return Err(ApiError::new(
            ErrorCode::BackendUnavailable,
            "workspace has not recorded its capture",
        )
        .into());
    }
    super::jobs::ack(
        &app.store,
        state.sandbox_id,
        ActivityKind::DesktopHibernate,
        None,
    )
    .await;
    Ok((StatusCode::ACCEPTED, Json(state)))
}

#[utoipa::path(post, path="/v1/workspaces/{id}/desktop/{generation}/discard", operation_id="discardDesktop",
    summary="Permanently collect a hibernated workspace without starting a VM",
    params(("id"=Uuid,Path,description="Workspace"),("generation"=u64,Path,minimum=1,description="Hibernated generation")),
    responses((status=202,description="Collection admitted or replayed; poll for Discarded",body=DesktopLifecycleState),
              (status="default",description="Rejected or unavailable",body=ApiError)))]
pub(super) async fn discard(
    State(app): State<AppState>,
    Extension(p): Extension<Principal>,
    ApiPath((id, generation)): ApiPath<(Uuid, NonZeroU64)>,
) -> Result<(StatusCode, Json<DesktopLifecycleState>), HttpError> {
    let state = app.store.discard_desktop(id, generation, scope(&p)).await?;
    super::jobs::ack(
        &app.store,
        state.sandbox_id,
        ActivityKind::DesktopDiscard,
        None,
    )
    .await;
    Ok((StatusCode::ACCEPTED, Json(state)))
}

#[utoipa::path(post, path="/v1/workspaces/{id}/desktop/{generation}/resume", operation_id="resumeDesktop",
    summary="Restore a hibernated workspace into its one continuation VM",
    params(("id"=Uuid,Path,description="Workspace"),("generation"=u64,Path,minimum=1,description="Hibernated generation")),
    responses((status=202,description="Restore admitted or replayed; poll for the next active generation",body=DesktopLifecycleState),
              (status="default",description="Rejected or unavailable",body=ApiError)))]
pub(super) async fn resume(
    State(app): State<AppState>,
    Extension(p): Extension<Principal>,
    ApiPath((id, generation)): ApiPath<(Uuid, NonZeroU64)>,
) -> Result<(StatusCode, Json<DesktopLifecycleState>), HttpError> {
    let resources = scope(&p);
    if !matches!(resources, KeyResources::All) {
        return Err(
            ApiError::new(ErrorCode::Forbidden, "desktop restore creates a sandbox").into(),
        );
    }
    if let Some(plan) = app
        .store
        .desktop_resume_plan(id, generation, resources)
        .await?
    {
        let reply: SnapshotRestored = worker_call(
            &app,
            "internal/restorations",
            &crate::InternalRestoreCall {
                snapshot_id: plan.snapshot_id,
                request: plan.request.clone(),
                idempotency_key: plan.idempotency_key.clone(),
            },
        )
        .await?;
        let stored = app
            .store
            .prior_restoration(plan.snapshot_id, &plan.request, &plan.idempotency_key)
            .await?;
        if stored.is_none_or(|s| {
            s.sandbox.id != reply.sandbox.id
                || s.operation.id != reply.operation.id
                || reply.snapshot_id != plan.snapshot_id
        }) {
            return Err(ApiError::new(
                ErrorCode::BackendUnavailable,
                "desktop restore is not durably bound",
            )
            .into());
        }
    }
    let state = app.store.scoped_desktop_state(id, resources).await?;
    if state.generation == generation && state.phase == DesktopPhase::Hibernated {
        return Err(ApiError::new(
            ErrorCode::BackendUnavailable,
            "workspace has not recorded its restoration",
        )
        .into());
    }
    super::jobs::ack(
        &app.store,
        state.sandbox_id,
        ActivityKind::DesktopResume,
        None,
    )
    .await;
    Ok((StatusCode::ACCEPTED, Json(state)))
}
