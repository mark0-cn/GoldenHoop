//! Catalog management uses global authority; allocation has its own module/grant.
use super::*;

pub(super) async fn create(
    State(app): State<AppState>,
    headers: HeaderMap,
    ApiJson(request): ApiJson<CreateTemplate>,
) -> Result<(StatusCode, Json<TemplateCreated>), HttpError> {
    let value = app
        .store
        .create_template(&request.name, idempotency_key(&headers)?)
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(app.store.template_created_view(value.id).await?),
    ))
}
pub(super) async fn list(
    State(app): State<AppState>,
    ApiQuery(query): ApiQuery<PageQuery>,
) -> Result<Json<TemplatePage>, HttpError> {
    Ok(Json(
        app.store
            .list_templates(query.after, query.limit.unwrap_or(100))
            .await?,
    ))
}
pub(super) async fn inspect(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<Template>, HttpError> {
    Ok(Json(app.store.template_view(id).await?))
}
pub(super) async fn retire(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<Operation>), HttpError> {
    let op = app
        .store
        .retire_template(id, idempotency_key(&headers)?)
        .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(app.store.public_operation(op.id).await?),
    ))
}
pub(super) async fn publish(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    headers: HeaderMap,
    ApiJson(request): ApiJson<PublishTemplateVersion>,
) -> Result<(StatusCode, Json<TemplateVersionCreated>), HttpError> {
    let key = idempotency_key(&headers)?;
    let definition = goldenhoop_store::TemplateDefinition::from(&request.definition);
    if let Some(previous) = app
        .store
        .prior_template_version_request(
            id,
            request.snapshot_id,
            &definition,
            request.expected_current,
            key,
        )
        .await?
    {
        return Ok((
            StatusCode::ACCEPTED,
            Json(
                app.store
                    .template_version_created_view(id, previous.pin.version)
                    .await?,
            ),
        ));
    }
    let profile = profile(
        &app,
        &definition.defaults.profile,
        Some(Capability::RootfsSnapshot),
    )
    .await?;
    let value = app
        .store
        .create_template_version(
            id,
            request.snapshot_id,
            &definition,
            request.expected_current,
            &profile,
            key,
        )
        .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(
            app.store
                .template_version_created_view(id, value.pin.version)
                .await?,
        ),
    ))
}
pub(super) async fn versions(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    ApiQuery(query): ApiQuery<PageQuery>,
) -> Result<Json<TemplateVersionPage>, HttpError> {
    Ok(Json(
        app.store
            .list_template_versions(id, query.after, query.limit.unwrap_or(100))
            .await?,
    ))
}
pub(super) async fn version(
    State(app): State<AppState>,
    ApiPath((id, version)): ApiPath<(Uuid, Uuid)>,
) -> Result<Json<TemplateVersion>, HttpError> {
    Ok(Json(app.store.template_version_view(id, version).await?))
}
pub(super) async fn retire_version(
    State(app): State<AppState>,
    ApiPath((id, version)): ApiPath<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<Operation>), HttpError> {
    app.store.template_version_view(id, version).await?;
    let op = app
        .store
        .retire_template_version(version, idempotency_key(&headers)?)
        .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(app.store.public_operation(op.id).await?),
    ))
}
