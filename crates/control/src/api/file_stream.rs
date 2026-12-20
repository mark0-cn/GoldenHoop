//! Raw workspace streaming with an application-wide slot held for the whole
//! transfer. Only one bounded RPC can be outstanding for each stream.
use super::*;
use crate::security::Principal;
use axum::{
    Extension,
    body::{Body, Bytes},
};
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use tokio::sync::OwnedSemaphorePermit;

pub(super) mod resumable;

const DIGEST: &str = "x-content-sha256";
/// The semaphore is an independent process backstop for buffers. Policy
/// accounts for the shared installation, owner and template.
pub(super) fn transfer_slots() -> usize {
    std::thread::available_parallelism().map_or(8, |n| n.get().saturating_mul(4).clamp(8, 256))
}

struct Transfer {
    app: AppState,
    sandbox: Uuid,
    id: Uuid,
    active: bool,
    slot: Option<(
        OwnedSemaphorePermit,
        Option<goldenhoop_store::capacity::Transient>,
    )>,
}

fn invalid(message: &'static str) -> ApiError {
    ApiError::new(ErrorCode::InvalidRequest, message)
}

fn invalid_reply() -> ApiError {
    ApiError::new(
        ErrorCode::BackendUnavailable,
        "invalid workspace transfer reply",
    )
}

fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

impl Transfer {
    async fn new(app: AppState, sandbox: Uuid) -> Result<Self, ApiError> {
        let slot = app.transfers.clone().try_acquire_owned().map_err(|_| {
            ApiError::new(
                ErrorCode::QuotaExceeded,
                "all workspace transfer slots are busy",
            )
        })?;
        let quota = app.store.reserve_transfer(sandbox).await?;
        Ok(Self {
            app,
            sandbox,
            id: Uuid::new_v4(),
            active: true,
            slot: Some((slot, quota)),
        })
    }

    async fn control(&self, request: FileTransfer) -> Result<AgentResponse, ApiError> {
        file_call(
            &self.app,
            self.sandbox,
            AgentRequest::Transfer {
                id: self.id,
                request,
            },
        )
        .await
    }

    async fn request(
        &self,
        method: reqwest::Method,
        offset: u64,
    ) -> Result<reqwest::RequestBuilder, ApiError> {
        worker_request(
            &self.app,
            &self.app.store.worker_for_sandbox(self.sandbox).await?,
            method,
            &format!("internal/file-chunks/{}/{}/{offset}", self.sandbox, self.id),
        )
    }

    async fn write(
        &self,
        offset: u64,
        bytes: Vec<u8>,
        principal: &Principal,
    ) -> Result<(), ApiError> {
        principal.check(&self.app.store).await?;
        let request = self
            .request(reqwest::Method::PUT, offset)
            .await?
            .body(bytes);
        if worker_response(request).await?.status() != StatusCode::NO_CONTENT {
            return Err(invalid_reply());
        }
        Ok(())
    }

    async fn read(&self, offset: u64, remaining: u64) -> Result<Bytes, ApiError> {
        let request = self.request(reqwest::Method::GET, offset).await?;
        let response = worker_response(request).await?;
        let expected = remaining.min(FILE_CHUNK_BYTES as u64);
        if response.content_length() != Some(expected) {
            return Err(invalid_reply());
        }
        let chunk = response.bytes().await.map_err(|_| invalid_reply())?;
        if chunk.len() as u64 != expected {
            return Err(invalid_reply());
        }
        Ok(chunk)
    }
}

impl Drop for Transfer {
    fn drop(&mut self) {
        if self.active
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            // A dropped HTTP body cannot await cleanup. Keep the slot charged
            // until abort returns. The agent also expires abandoned IDs.
            let (app, sandbox, id, slot) =
                (self.app.clone(), self.sandbox, self.id, self.slot.take());
            runtime.spawn(async move {
                let _slot = slot;
                let _ = file_call(
                    &app,
                    sandbox,
                    AgentRequest::Transfer {
                        id,
                        request: FileTransfer::Abort,
                    },
                )
                .await;
            });
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct UploadQuery {
    path: String,
}

#[utoipa::path(
    put, path = "/v1/sandboxes/{id}/files/content", operation_id = "uploadFile", tag = "optional",
    summary = "Stream up to 16 MiB and atomically replace a workspace file after digest verification",
    request_body(content = Vec<u8>, content_type = "application/octet-stream"),
    params(("id" = Uuid, Path), ("path" = String, Query), ("X-Content-SHA256" = Option<String>, Header, description = "Expected lowercase hexadecimal SHA-256")),
    responses((status = 204, description = "File committed", headers(("X-Content-SHA256" = String, description = "Verified lowercase hexadecimal SHA-256"))),
        (status = "default", description = "Upload rejected or unavailable", body = ApiError))
)]
pub(super) async fn upload(
    State(app): State<AppState>,
    Extension(principal): Extension<Principal>,
    ApiPath(sandbox): ApiPath<Uuid>,
    ApiQuery(query): ApiQuery<UploadQuery>,
    headers: HeaderMap,
    body: Body,
) -> Result<(StatusCode, HeaderMap), HttpError> {
    if headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        != Some("application/octet-stream")
    {
        return Err(invalid("expected application/octet-stream").into());
    }
    let expected = headers
        .get(DIGEST)
        .map(|v| v.to_str().map_err(|_| invalid("invalid SHA-256")))
        .transpose()?;
    if headers.get_all(DIGEST).iter().count() > 1 || expected.is_some_and(|s| !valid_digest(s)) {
        return Err(invalid("expected one lowercase hexadecimal SHA-256").into());
    }
    let length = headers
        .get(header::CONTENT_LENGTH)
        .map(|v| {
            v.to_str()
                .ok()
                .and_then(|s| s.parse::<u64>().ok())
                .ok_or_else(|| invalid("invalid Content-Length"))
        })
        .transpose()?;
    if length.is_some_and(|n| n > WORKSPACE_FILE_LIMIT) {
        return Err(invalid("file exceeds 16 MiB transfer limit").into());
    }
    let mut transfer = Transfer::new(app, sandbox).await?;
    if !matches!(
        transfer
            .control(FileTransfer::Upload {
                path: query.path.clone()
            })
            .await?,
        AgentResponse::Ok
    ) {
        return Err(invalid_reply().into());
    }
    let mut input = body.into_data_stream();
    let mut offset = 0_u64;
    let mut hash = Sha256::new();
    let mut pending = Vec::new();
    while let Some(frame) = tokio::time::timeout(Duration::from_secs(30), input.next())
        .await
        .map_err(|_| ApiError::new(ErrorCode::DeadlineExceeded, "upload stalled"))?
    {
        let bytes = frame.map_err(|_| invalid("upload interrupted"))?;
        if offset + pending.len() as u64 + bytes.len() as u64 > WORKSPACE_FILE_LIMIT {
            return Err(invalid("file exceeds 16 MiB transfer limit").into());
        }
        hash.update(&bytes);
        let mut rest = bytes.as_ref();
        while !rest.is_empty() {
            let take = rest.len().min(FILE_CHUNK_BYTES - pending.len());
            pending.extend_from_slice(&rest[..take]);
            rest = &rest[take..];
            if pending.len() == FILE_CHUNK_BYTES {
                transfer
                    .write(offset, std::mem::take(&mut pending), &principal)
                    .await?;
                offset += FILE_CHUNK_BYTES as u64;
            }
        }
    }
    let size = offset + pending.len() as u64;
    let sha256 = format!("{:x}", hash.finalize());
    if length.is_some_and(|n| n != size) || expected.is_some_and(|s| s != sha256) {
        return Err(invalid("upload length or SHA-256 mismatch").into());
    }
    if !pending.is_empty() {
        transfer.write(offset, pending, &principal).await?;
    }
    principal.check(&transfer.app.store).await?;
    let mut result = HeaderMap::new();
    result.insert(
        DIGEST,
        HeaderValue::from_str(&sha256).map_err(|_| invalid_reply())?,
    );
    if !matches!(
        transfer
            .control(FileTransfer::Commit { size, sha256 })
            .await?,
        AgentResponse::Ok
    ) {
        return Err(invalid_reply().into());
    }
    transfer.active = false;
    super::jobs::ack(
        &transfer.app.store,
        sandbox,
        goldenhoop_protocol::ActivityKind::FileWritten,
        Some(query.path),
    )
    .await;
    Ok((StatusCode::NO_CONTENT, result))
}

fn resume_offset(headers: &HeaderMap) -> Result<Option<u64>, ApiError> {
    if headers.get_all(header::RANGE).iter().count() > 1
        || headers.get_all(header::IF_MATCH).iter().count() > 1
    {
        return Err(invalid("duplicate download preconditions"));
    }
    let Some(range) = headers.get(header::RANGE) else {
        return Ok(None);
    };
    if !headers.contains_key(header::IF_MATCH) {
        return Err(invalid(
            "resuming a download requires the original ETag in If-Match",
        ));
    }
    let offset = range
        .to_str()
        .ok()
        .and_then(|s| s.strip_prefix("bytes="))
        .and_then(|s| s.strip_suffix('-'))
        .filter(|s| s.bytes().all(|c| c.is_ascii_digit()))
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| invalid("expected a single open-ended byte range"))?;
    Ok(Some(offset))
}

#[utoipa::path(
    get, path = "/v1/sandboxes/{id}/files/content", operation_id = "downloadFile", tag = "optional",
    summary = "Stream a workspace file with a verified length and SHA-256",
    params(("id" = Uuid, Path), ("path" = String, Query), ("max_bytes" = Option<u64>, Query),
        ("Range" = Option<String>, Header, description = "A single bytes=N- range requires If-Match"),
        ("If-Match" = Option<String>, Header, description = "Strong ETag of the original file")),
    responses((status = 200, description = "Workspace bytes", body = Vec<u8>, content_type = "application/octet-stream",
        headers(("X-Content-SHA256" = String, description = "Expected lowercase hexadecimal SHA-256"), ("ETag" = String, description = "Strong digest validator"))),
        (status = 206, description = "Verified suffix", body = Vec<u8>, content_type = "application/octet-stream",
            headers(("Content-Range" = String), ("X-Content-SHA256" = String), ("ETag" = String))),
        (status = 412, description = "File changed", body = ApiError),
        (status = 416, description = "Download offset outside file", body = ApiError),
        (status = "default", description = "Download rejected or unavailable", body = ApiError))
)]
pub(super) async fn download(
    State(app): State<AppState>,
    Extension(principal): Extension<Principal>,
    ApiPath(sandbox): ApiPath<Uuid>,
    ApiQuery(query): ApiQuery<FileQuery>,
    headers: HeaderMap,
) -> Result<Response, HttpError> {
    let resume_at = resume_offset(&headers)?;
    let offset = resume_at.unwrap_or(0);
    let max_bytes = query.max_bytes.unwrap_or(WORKSPACE_FILE_LIMIT);
    if !(1..=WORKSPACE_FILE_LIMIT).contains(&max_bytes) {
        return Err(invalid("file read limit must be 1..16777216").into());
    }
    let mut transfer = Transfer::new(app, sandbox).await?;
    let info = transfer
        .control(FileTransfer::Download {
            path: query.path,
            max_bytes,
            resume_at,
        })
        .await?;
    let AgentResponse::TransferInfo {
        size,
        sha256,
        suffix_sha256,
    } = info
    else {
        return Err(invalid_reply().into());
    };
    if size > max_bytes || !valid_digest(&sha256) || (size == 0 && sha256 != fingerprint_bytes(&[]))
    {
        return Err(invalid_reply().into());
    }
    transfer.active = size > offset;
    let etag = format!("\"{sha256}\"");
    if headers
        .get(header::IF_MATCH)
        .is_some_and(|value| value.as_bytes() != etag.as_bytes())
    {
        return Err(HttpError(
            ApiError::new(ErrorCode::Conflict, "workspace file changed"),
            Some(StatusCode::PRECONDITION_FAILED),
        ));
    }
    if resume_at.is_some() && offset >= size {
        use axum::response::IntoResponse;
        let mut response = HttpError(
            invalid("download offset is outside the file"),
            Some(StatusCode::RANGE_NOT_SATISFIABLE),
        )
        .into_response();
        response.headers_mut().insert(
            header::CONTENT_RANGE,
            HeaderValue::from_str(&format!("bytes */{size}")).map_err(|_| invalid_reply())?,
        );
        return Ok(response);
    }
    let mut response = Response::builder()
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::ETAG, etag)
        .header(header::CONTENT_LENGTH, size - offset)
        .header(DIGEST, &sha256);
    if resume_at.is_some() {
        response = response.status(StatusCode::PARTIAL_CONTENT).header(
            header::CONTENT_RANGE,
            format!("bytes {offset}-{}/{size}", size - 1),
        );
    }
    let body_digest = if offset == 0 {
        sha256
    } else {
        suffix_sha256
            .filter(|digest| valid_digest(digest))
            .ok_or_else(invalid_reply)?
    };
    response
        .body(Body::from_stream(download_chunks(
            transfer,
            principal,
            offset,
            size,
            body_digest,
        )))
        .map_err(|_| invalid_reply().into())
}

fn download_chunks(
    mut transfer: Transfer,
    principal: Principal,
    mut offset: u64,
    size: u64,
    sha256: String,
) -> impl futures_util::Stream<Item = std::io::Result<Bytes>> {
    async_stream::try_stream! {
        let mut hash = Sha256::new();
        while offset < size {
            principal.check(&transfer.app.store).await.map_err(|_| std::io::Error::other("transfer authorization expired"))?;
            let chunk = transfer.read(offset, size - offset).await.map_err(|_| std::io::Error::other("file read failed"))?;
            hash.update(&chunk);
            offset += chunk.len() as u64;
            if offset == size {
                if format!("{:x}", hash.finalize_reset()) != sha256 {
                    Err(std::io::Error::other("file digest mismatch"))?;
                }
                transfer.active = false;
            }
            yield chunk;
        }
    }
}
