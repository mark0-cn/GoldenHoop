use super::*;
use goldenhoop_store::POOL_CREATE_SCOPE;

pub(super) async fn create(
    State(app): State<AppState>,
    headers: HeaderMap,
    ApiJson(spec): ApiJson<CreateSandboxPool>,
) -> Result<(StatusCode, Json<SandboxPool>), HttpError> {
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

pub(super) async fn inspect(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<SandboxPool>, HttpError> {
    Ok(Json(app.store.sandbox_pool(id).await?))
}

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

pub(super) async fn claim(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<SandboxPoolClaim>), HttpError> {
    let key = idempotency_key(&headers)?;
    Ok((
        StatusCode::OK,
        Json(app.store.claim_sandbox_pool(id, key).await?),
    ))
}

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
