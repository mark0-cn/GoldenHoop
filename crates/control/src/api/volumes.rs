use super::*;
use goldenhoop_runtime::volumes::ManagedVolumeSpec;

#[utoipa::path(
    post, path = "/v1/volumes", operation_id = "volumesCreate", tag = "optional",
    request_body = CreateVolume,
    params(("idempotency-key" = String, Header)),
    responses((status = 202, description = "Accepted for processing", body = Volume),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
pub(super) async fn create(
    State(app): State<AppState>,
    headers: HeaderMap,
    ApiJson(request): ApiJson<CreateVolume>,
) -> Result<(StatusCode, Json<Volume>), HttpError> {
    let key = idempotency_key(&headers)?;
    let spec = ManagedVolumeSpec::from(request.clone());
    if let Some(stored) = app.store.prior_managed_volume(&spec, key).await? {
        return Ok((StatusCode::ACCEPTED, Json(stored.public())));
    }
    let runtime = profile(&app, &request.profile, Some(Capability::ManagedVolumes)).await?;
    if runtime.availability != Availability::Available {
        return Err(ApiError::new(
            ErrorCode::BackendUnavailable,
            "volume profile is unavailable",
        )
        .into());
    }
    let reply: Volume = worker_call(
        &app,
        "internal/volumes",
        &crate::InternalVolumeCall {
            request,
            idempotency_key: key.to_owned(),
        },
    )
    .await?;
    let stored = app
        .store
        .prior_managed_volume(&spec, key)
        .await?
        .filter(|stored| stored.request.volume == reply.id)
        .ok_or_else(|| {
            ApiError::new(
                ErrorCode::BackendUnavailable,
                "volume admission has no matching durable record",
            )
        })?;
    Ok((StatusCode::ACCEPTED, Json(stored.public())))
}

#[utoipa::path(
    get, path = "/v1/volumes", operation_id = "volumesList", tag = "optional",
    params(("after" = Option<Uuid>, Query), ("limit" = Option<u32>, Query)),
    responses((status = 200, description = "Current result", body = VolumePage),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
pub(super) async fn list(
    State(app): State<AppState>,
    ApiQuery(query): ApiQuery<PageQuery>,
) -> Result<Json<VolumePage>, HttpError> {
    Ok(Json(
        app.store
            .list_managed_volumes(query.after, query.limit.unwrap_or(100))
            .await?,
    ))
}

#[utoipa::path(
    get, path = "/v1/volumes/{id}", operation_id = "volumesInspect", tag = "optional",
    params(("id" = Uuid, Path)),
    responses((status = 200, description = "Current result", body = Volume),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
pub(super) async fn inspect(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<Volume>, HttpError> {
    Ok(Json(app.store.managed_volume(id).await?.public()))
}

#[utoipa::path(
    delete, path = "/v1/volumes/{id}", operation_id = "volumesDelete", tag = "optional",
    params(("id" = Uuid, Path)),
    responses((status = 202, description = "Accepted for processing", body = Volume),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
pub(super) async fn delete(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<(StatusCode, Json<Volume>), HttpError> {
    app.store.delete_managed_volume(id).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(app.store.managed_volume(id).await?.public()),
    ))
}
