use super::*;

#[utoipa::path(
    post, path = "/v1/sandboxes/{id}/isolated-sessions", operation_id = "isolatedCreate", tag = "optional",
    request_body = CreateIsolatedSession,
    params(("id" = Uuid, Path), ("idempotency-key" = String, Header)),
    responses((status = 202, description = "Accepted for processing", body = IsolatedSessionCreated),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
pub(super) async fn create(
    State(app): State<AppState>,
    axum::Extension(principal): axum::Extension<crate::security::Principal>,
    ApiPath(parent): ApiPath<Uuid>,
    headers: HeaderMap,
    ApiJson(spec): ApiJson<CreateIsolatedSession>,
) -> Result<(StatusCode, Json<IsolatedSessionCreated>), HttpError> {
    if spec
        .network
        .as_ref()
        .is_some_and(|policy| *policy != NetworkPolicy::default())
    {
        principal.require(KeyPermission::Network)?;
    }
    let key = idempotency_key(&headers)?;
    if let Some(id) = app
        .store
        .idempotent_resource(
            &format!("sandboxes:{parent}:isolated:create"),
            key,
            &fingerprint(&spec)?,
        )
        .await?
    {
        let created = app.store.created(id).await?;
        return Ok((
            StatusCode::ACCEPTED,
            Json(IsolatedSessionCreated {
                sandbox: created.sandbox,
                scope: app.store.sandbox_scope(id).await?,
                operation: created.operation,
            }),
        ));
    }
    let source = app.store.sandbox(parent).await?.sandbox;
    let profile = profile(&app, &source.profile, Some(Capability::IsolatedSessions)).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(
            app.store
                .create_isolated_session(&profile, parent, &spec, key)
                .await?,
        ),
    ))
}

#[utoipa::path(
    get, path = "/v1/sandboxes/{id}/isolated-sessions", operation_id = "isolatedList", tag = "optional",
    params(("id" = Uuid, Path), ("after" = Option<Uuid>, Query), ("limit" = Option<u32>, Query)),
    responses((status = 200, description = "Current result", body = SandboxPage),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
pub(super) async fn list(
    State(app): State<AppState>,
    ApiPath(parent): ApiPath<Uuid>,
    ApiQuery(query): ApiQuery<PageQuery>,
) -> Result<Json<SandboxPage>, HttpError> {
    Ok(Json(
        app.store
            .isolated_sessions(parent, query.after, query.limit.unwrap_or(100))
            .await?,
    ))
}

#[utoipa::path(
    get, path = "/v1/sandboxes/{id}/scope", operation_id = "isolatedScope", tag = "optional",
    params(("id" = Uuid, Path)),
    responses((status = 200, description = "Current result", body = SandboxScope),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
pub(super) async fn scope(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<SandboxScope>, HttpError> {
    Ok(Json(app.store.sandbox_scope(id).await?))
}
