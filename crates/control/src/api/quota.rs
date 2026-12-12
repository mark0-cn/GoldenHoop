//! Global readers can inspect capacity. The bootstrap principal controls updates.
use super::*;

#[utoipa::path(get, path="/v1/quota", operation_id="getInstallationQuota",
    summary="Read installation limits, current reservations and remaining budget",
    responses((status=200,description="Resource budget",body=InstallationQuotaStatus),
              (status="default",description="Unable to read quota",body=ApiError)))]
pub(super) async fn read(
    State(app): State<AppState>,
) -> Result<Json<InstallationQuotaStatus>, HttpError> {
    Ok(Json(app.store.installation_quota().await?))
}

#[utoipa::path(put, path="/v1/quota", operation_id="updateInstallationQuota",
    summary="Replace installation limits using the bootstrap token and the last observed revision",
    request_body=UpdateInstallationQuota,
    responses((status=200,description="Committed resource budget",body=InstallationQuotaStatus),
              (status="default",description="Update refused or unavailable",body=ApiError)))]
pub(super) async fn update(
    State(app): State<AppState>,
    ApiJson(spec): ApiJson<UpdateInstallationQuota>,
) -> Result<Json<InstallationQuotaStatus>, HttpError> {
    Ok(Json(app.store.update_installation_quota(&spec).await?))
}
