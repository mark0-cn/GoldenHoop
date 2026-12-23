use goldenhoop_store::BATCH_CREATE_SCOPE;

use super::*;

#[utoipa::path(
    post, path = "/v1/sandbox-batches", operation_id = "batchesCreate", tag = "optional",
    request_body = CreateSandboxBatch,
    params(("idempotency-key" = String, Header)),
    responses((status = 202, description = "Accepted for processing", body = SandboxBatch),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
pub(super) async fn create(
    State(app): State<AppState>,
    axum::Extension(principal): axum::Extension<crate::security::Principal>,
    headers: HeaderMap,
    catalog: Option<axum::Extension<crate::qemu::Registry>>,
    expanded: Option<axum::Extension<WorkbenchAdmission>>,
    ApiJson(request): ApiJson<CreateSandboxBatch>,
) -> Result<(StatusCode, Json<SandboxBatch>), HttpError> {
    if expanded.is_none() && request.replicas > MAX_SANDBOX_BATCH_REPLICAS {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "Use the workbench for a larger batch",
        )
        .into());
    }
    check_public_disk(catalog.as_deref(), &request.template)?;
    if request.template.network != NetworkPolicy::default() {
        principal.require(KeyPermission::Network)?;
    }
    let key = idempotency_key(&headers)?;
    let fingerprint = fingerprint(&request)?;
    if let Some(id) = app
        .store
        .idempotent_resource(BATCH_CREATE_SCOPE, key, &fingerprint)
        .await?
    {
        return Ok((
            StatusCode::ACCEPTED,
            Json(app.store.sandbox_batch(id).await?),
        ));
    }
    let profile = profile(&app, &request.template.profile, None).await?;
    let batch = app
        .store
        .create_sandbox_batch(&profile, &request, key)
        .await?;
    Ok((StatusCode::ACCEPTED, Json(batch)))
}

#[utoipa::path(
    get, path = "/v1/sandbox-batches/{id}", operation_id = "batchesInspect", tag = "optional",
    params(("id" = Uuid, Path)),
    responses((status = 200, description = "Current result", body = SandboxBatch),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
pub(super) async fn inspect(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<SandboxBatch>, HttpError> {
    Ok(Json(app.store.sandbox_batch(id).await?))
}

#[utoipa::path(
    get, path = "/v1/sandbox-batches", operation_id = "batchesList", tag = "optional",
    params(("after" = Option<Uuid>, Query), ("limit" = Option<u32>, Query)),
    responses((status = 200, description = "Current result", body = SandboxBatchPage),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
pub(super) async fn list(
    State(app): State<AppState>,
    ApiQuery(query): ApiQuery<PageQuery>,
) -> Result<Json<SandboxBatchPage>, HttpError> {
    Ok(Json(
        app.store
            .sandbox_batches(query.after, query.limit.unwrap_or(20))
            .await?,
    ))
}

#[utoipa::path(
    delete, path = "/v1/sandbox-batches/{id}", operation_id = "batchesTerminate", tag = "optional",
    params(("id" = Uuid, Path), ("idempotency-key" = String, Header)),
    responses((status = 202, description = "Accepted for processing", body = SandboxBatch),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
pub(super) async fn terminate(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<SandboxBatch>), HttpError> {
    idempotency_key(&headers)?;
    let batch = app.store.terminate_sandbox_batch(id).await?;
    Ok((StatusCode::ACCEPTED, Json(batch)))
}
