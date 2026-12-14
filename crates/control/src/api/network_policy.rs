use super::*;

#[utoipa::path(
    get, path = "/v1/sandboxes/{id}/network-policy", operation_id = "networkPolicyGetPolicy", tag = "optional",
    params(("id" = Uuid, Path)),
    responses((status = 200, description = "Current result", body = NetworkPolicyState),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
pub(super) async fn get_policy(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<NetworkPolicyState>, HttpError> {
    Ok(Json(app.store.public_network_policy(id).await?))
}

#[utoipa::path(
    put, path = "/v1/sandboxes/{id}/network-policy", operation_id = "networkPolicySetPolicy", tag = "optional",
    request_body = SetNetworkPolicy,
    params(("id" = Uuid, Path), ("idempotency-key" = String, Header)),
    responses((status = 202, description = "Accepted for processing", body = NetworkPolicyChanged),
        (status = "default", description = "Rejected or unavailable", body = ApiError))
)]
pub(super) async fn set_policy(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    headers: HeaderMap,
    ApiJson(request): ApiJson<SetNetworkPolicy>,
) -> Result<(StatusCode, Json<NetworkPolicyChanged>), HttpError> {
    let key = idempotency_key(&headers)?;
    Ok((
        StatusCode::ACCEPTED,
        Json(
            app.store
                .set_public_network_policy(id, &request, key)
                .await?,
        ),
    ))
}
