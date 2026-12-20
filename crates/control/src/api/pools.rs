use super::*;
use goldenhoop_store::POOL_CREATE_SCOPE;

#[utoipa::path(
    post, path = "/v1/sandbox-pools", operation_id = "poolsCreate", tag = "optional",
    request_body = CreateSandboxPool,
    params(("idempotency-key" = String, Header)),
    responses((status = 202, description = "Accepted for processing", body = SandboxPool),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
pub(super) async fn create(
    State(app): State<AppState>,
    headers: HeaderMap,
    catalog: Option<axum::Extension<crate::qemu::Registry>>,
    expanded: Option<axum::Extension<WorkbenchAdmission>>,
    ApiJson(spec): ApiJson<CreateSandboxPool>,
) -> Result<(StatusCode, Json<SandboxPool>), HttpError> {
    if expanded.is_none() && spec.idle_replicas > MAX_SANDBOX_POOL_IDLE {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "Use the workbench for a larger pool",
        )
        .into());
    }
    check_public_disk(catalog.as_deref(), &spec.template)?;
    let key = idempotency_key(&headers)?;
    if let Some(id) = app
        .store
        .idempotent_resource(POOL_CREATE_SCOPE, key, &fingerprint(&spec)?)
        .await?
    {
        return Ok((
            StatusCode::ACCEPTED,
            Json(app.store.sandbox_pool(id).await?),
        ));
    }
    let profile = profile(&app, &spec.template.profile, Some(Capability::WarmPool)).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(app.store.create_sandbox_pool(&profile, &spec, key).await?),
    ))
}

#[utoipa::path(
    get, path = "/v1/sandbox-pools/{id}", operation_id = "poolsInspect", tag = "optional",
    params(("id" = Uuid, Path)),
    responses((status = 200, description = "Current result", body = SandboxPool),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
pub(super) async fn inspect(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<SandboxPool>, HttpError> {
    Ok(Json(app.store.sandbox_pool(id).await?))
}

#[utoipa::path(
    get, path = "/v1/sandbox-pools", operation_id = "poolsList", tag = "optional",
    params(("after" = Option<Uuid>, Query), ("limit" = Option<u32>, Query)),
    responses((status = 200, description = "Current result", body = SandboxPoolPage),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
pub(super) async fn list(
    State(app): State<AppState>,
    ApiQuery(page): ApiQuery<PageQuery>,
) -> Result<Json<SandboxPoolPage>, HttpError> {
    Ok(Json(
        app.store
            .sandbox_pools(page.after, page.limit.unwrap_or(20))
            .await?,
    ))
}

#[utoipa::path(
    post, path = "/v1/sandbox-pools/{id}/claims", operation_id = "poolsClaim", tag = "optional",
    params(("id" = Uuid, Path), ("idempotency-key" = String, Header)),
    responses((status = 200, description = "Current result", body = SandboxPoolClaim),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
pub(super) async fn claim(
    State(app): State<AppState>,
    scope: Option<axum::Extension<goldenhoop_store::capacity::Scope>>,
    ApiPath(id): ApiPath<Uuid>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<SandboxPoolClaim>), HttpError> {
    let key = idempotency_key(&headers)?;
    Ok((
        StatusCode::OK,
        Json(
            app.store
                .claim_scoped_pool(id, key, scope.as_ref().map(|s| &s.0))
                .await?,
        ),
    ))
}

#[utoipa::path(
    delete, path = "/v1/sandbox-pools/{id}", operation_id = "poolsRetire", tag = "optional",
    params(("id" = Uuid, Path), ("idempotency-key" = String, Header)),
    responses((status = 202, description = "Accepted for processing", body = SandboxPool),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
pub(super) async fn retire(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<SandboxPool>), HttpError> {
    idempotency_key(&headers)?;
    Ok((
        StatusCode::ACCEPTED,
        Json(app.store.retire_sandbox_pool(id).await?),
    ))
}
