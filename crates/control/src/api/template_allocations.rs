//! Template use never confers catalog management or private source authority.
use super::*;
use goldenhoop_store::template_public_error;

#[utoipa::path(
    post, path = "/v1/templates/{id}/allocations", operation_id = "templateAllocationsCreate", tag = "optional",
    request_body = AllocateTemplateVersion,
    params(("id" = Uuid, Path), ("idempotency-key" = String, Header)),
    responses((status = 202, description = "Accepted for processing", body = TemplateAllocation),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
pub(super) async fn create(
    State(app): State<AppState>,
    ApiPath(template): ApiPath<Uuid>,
    headers: HeaderMap,
    ApiJson(request): ApiJson<AllocateTemplateVersion>,
) -> Result<(StatusCode, Json<TemplateAllocation>), HttpError> {
    let key = idempotency_key(&headers)?;
    let result: Result<TemplateAllocation, ApiError> = async {
        if let Some(previous) = app
            .store
            .prior_template_allocation(template, request.version_id, key)
            .await?
        {
            return app
                .store
                .template_allocation_view(previous.restoration.request.target.id)
                .await;
        }
        let version = app.store.template_version(request.version_id).await?;
        if version.pin.template != template {
            return Err(ApiError::new(
                ErrorCode::NotFound,
                "template version not found",
            ));
        }
        let _ = profile(
            &app,
            &version.definition.definition.defaults.profile,
            Some(Capability::RootfsSnapshot),
        )
        .await?;
        let reply: TemplateAllocation = worker_call(
            &app,
            "internal/template-allocations",
            &crate::InternalTemplateAllocationCall {
                template_id: template,
                request: request.clone(),
                idempotency_key: key.into(),
            },
        )
        .await?;
        let original = app
            .store
            .prior_template_allocation(template, request.version_id, key)
            .await?
            .ok_or_else(|| {
                ApiError::new(
                    ErrorCode::BackendUnavailable,
                    "original allocation has no durable binding",
                )
            })?;
        let value = app
            .store
            .template_allocation_view(original.restoration.request.target.id)
            .await?;
        if reply.template_id != value.template_id
            || reply.version_id != value.version_id
            || reply.version_sha256 != value.version_sha256
            || reply.sandbox.id != value.sandbox.id
            || reply.operation.id != value.operation.id
            || reply.operation.resource_id != value.sandbox.id
            || reply.startup.as_ref().map(|execution| execution.id)
                != value.startup.as_ref().map(|execution| execution.id)
        {
            return Err(ApiError::new(
                ErrorCode::BackendUnavailable,
                "allocation reply differs from its original target",
            ));
        }
        Ok(value)
    }
    .await;
    Ok((
        StatusCode::ACCEPTED,
        Json(result.map_err(|error| template_public_error(&error))?),
    ))
}

#[utoipa::path(
    get, path = "/v1/sandboxes/{id}/template-allocation", operation_id = "templateAllocationsInspect", tag = "optional",
    params(("id" = Uuid, Path)),
    responses((status = 200, description = "Current result", body = TemplateAllocation),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
pub(super) async fn inspect(
    State(app): State<AppState>,
    ApiPath(target): ApiPath<Uuid>,
) -> Result<Json<TemplateAllocation>, HttpError> {
    Ok(Json(
        app.store
            .template_allocation_view(target)
            .await
            .map_err(|error| template_public_error(&error))?,
    ))
}
