//! Continuations use the same authorization and runtime capability check on
//! every request. Only an opaque, request-scoped binding crosses into the guest.
use super::*;

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub(in crate::api) struct UploadQuery {
    upload_id: Uuid,
    path: String,
    size: u64,
    sha256: String,
    offset: Option<u64>,
    prefix_sha256: Option<String>,
}

impl UploadQuery {
    async fn bind(
        &self,
        app: AppState,
        sandbox: Uuid,
        principal: &Principal,
        headers: &HeaderMap,
    ) -> Result<(Transfer, String), ApiError> {
        if self.upload_id.is_nil()
            || self.size > WORKSPACE_FILE_LIMIT
            || !valid_digest(&self.sha256)
            || self.path.is_empty()
            || self.path.len() > 4096
        {
            return Err(invalid(
                "invalid upload ID, workspace path, size or SHA-256",
            ));
        }
        let credential = headers
            .get(header::AUTHORIZATION)
            .ok_or_else(|| invalid("missing credential"))?;
        let binding = fingerprint(&(
            app.store.installation_id(),
            sandbox,
            principal.key.as_ref().map(|key| key.id),
            fingerprint_bytes(credential.as_bytes()),
            self.upload_id,
            &self.path,
            self.size,
            &self.sha256,
        ))?;
        let mut transfer = Transfer::new(app, sandbox).await?;
        transfer.id = self.upload_id;
        // Session state is retained across HTTP requests and expires at the
        // agent. Dropping a disconnected request must not cancel the session.
        transfer.active = false;
        Ok((transfer, binding))
    }
}

#[utoipa::path(
    put, path = "/v1/sandboxes/{id}/files/upload", operation_id = "uploadFilePart", tag = "optional",
    summary = "Start or inspect a resumable upload with an empty body, or send the next 1 MiB or smaller part",
    request_body(content = Vec<u8>, content_type = "application/octet-stream"),
    params(("id" = Uuid, Path), UploadQuery),
    responses((status = 200, description = "Verified prefix or complete file", body = UploadProgress),
        (status = "default", description = "Upload rejected or unavailable", body = ApiError))
)]
pub(in crate::api) async fn part(
    State(app): State<AppState>,
    Extension(principal): Extension<Principal>,
    ApiPath(sandbox): ApiPath<Uuid>,
    ApiQuery(query): ApiQuery<UploadQuery>,
    headers: HeaderMap,
    body: Body,
) -> Result<Json<UploadProgress>, HttpError> {
    if headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        != Some("application/octet-stream")
    {
        return Err(invalid("expected application/octet-stream").into());
    }
    let (transfer, binding) = query.bind(app, sandbox, &principal, &headers).await?;
    let bytes = axum::body::to_bytes(body, FILE_CHUNK_BYTES)
        .await
        .map_err(|_| invalid("expected one complete upload part up to 1 MiB"))?;
    principal.check(&transfer.app.store).await?;
    let result = match (query.offset, query.prefix_sha256) {
        (None, None) if bytes.is_empty() => {
            let step = UploadStep::Open {
                path: query.path,
                size: query.size,
                sha256: query.sha256.clone(),
            };
            let reply = transfer
                .control(FileTransfer::Resumable { binding, step })
                .await?;
            let AgentResponse::UploadProgress(progress) = reply else {
                return Err(invalid_reply().into());
            };
            progress
        }
        (Some(offset), Some(prefix))
            if !bytes.is_empty()
                && valid_digest(&prefix)
                && offset <= query.size
                && bytes.len() as u64 <= query.size - offset =>
        {
            let end = offset + bytes.len() as u64;
            let request = transfer
                .request(reqwest::Method::PUT, offset)
                .await?
                .header("x-upload-binding", binding)
                .header("x-upload-prefix", prefix)
                .body(bytes);
            let progress: UploadProgress = worker_response(request)
                .await?
                .json()
                .await
                .map_err(|_| invalid_reply())?;
            if progress.offset != end {
                return Err(invalid_reply().into());
            }
            progress
        }
        _ => return Err(invalid("invalid upload part or prefix").into()),
    };
    if result.upload_id != query.upload_id
        || result.offset > query.size
        || !valid_digest(&result.prefix_sha256)
        || result.complete != (result.offset == query.size)
        || (result.complete && result.prefix_sha256 != query.sha256)
    {
        return Err(invalid_reply().into());
    }
    Ok(Json(result))
}

#[utoipa::path(
    delete, path = "/v1/sandboxes/{id}/files/upload", operation_id = "cancelFileUpload", tag = "optional",
    summary = "Discard the pending file for this exact upload without removing the destination",
    params(("id" = Uuid, Path), UploadQuery),
    responses((status = 204, description = "Pending transfer removed or already absent"),
        (status = "default", description = "Upload rejected or unavailable", body = ApiError))
)]
pub(in crate::api) async fn cancel(
    State(app): State<AppState>,
    Extension(principal): Extension<Principal>,
    ApiPath(sandbox): ApiPath<Uuid>,
    ApiQuery(query): ApiQuery<UploadQuery>,
    headers: HeaderMap,
) -> Result<StatusCode, HttpError> {
    if query.offset.is_some() || query.prefix_sha256.is_some() {
        return Err(invalid("cancelling requires the original upload identity only").into());
    }
    let (transfer, binding) = query.bind(app, sandbox, &principal, &headers).await?;
    let reply = transfer
        .control(FileTransfer::Resumable {
            binding,
            step: UploadStep::Cancel,
        })
        .await?;
    match reply {
        AgentResponse::Ok => Ok(StatusCode::NO_CONTENT),
        _ => Err(invalid_reply().into()),
    }
}
