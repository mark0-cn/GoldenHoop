use goldenhoop_store::BATCH_CREATE_SCOPE;

use super::*;

pub(super) async fn create(
    State(app): State<AppState>,
    axum::Extension(principal): axum::Extension<crate::security::Principal>,
    headers: HeaderMap,
    ApiJson(request): ApiJson<CreateSandboxBatch>,
) -> Result<(StatusCode, Json<SandboxBatch>), HttpError> {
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

pub(super) async fn inspect(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<SandboxBatch>, HttpError> {
    Ok(Json(app.store.sandbox_batch(id).await?))
}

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

pub(super) async fn terminate(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<SandboxBatch>), HttpError> {
    idempotency_key(&headers)?;
    let batch = app.store.terminate_sandbox_batch(id).await?;
    Ok((StatusCode::ACCEPTED, Json(batch)))
}
