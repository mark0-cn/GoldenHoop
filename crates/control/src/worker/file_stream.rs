//! HTTP transports carry raw bytes. Adapt a single bounded chunk to the
//! existing authenticated, newline-delimited agent RPC at the runtime boundary.
use super::*;
use axum::{
    body::Bytes,
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
};
use base64::{Engine, engine::general_purpose::STANDARD};

fn unexpected() -> ApiError {
    ApiError::new(
        ErrorCode::BackendUnavailable,
        "unexpected file chunk response",
    )
}

async fn chunk(
    worker: Arc<Worker>,
    sandbox_id: Uuid,
    id: Uuid,
    request: FileTransfer,
) -> Result<AgentResponse, HttpError> {
    let call = InternalFileCall {
        sandbox_id,
        request: AgentRequest::Transfer { id, request },
    };
    Ok(workload_io(worker, call, Capability::Files).await?.0)
}

pub(super) async fn write(
    State(worker): State<Arc<Worker>>,
    ApiPath((sandbox, id, offset)): ApiPath<(Uuid, Uuid, u64)>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<Response, HttpError> {
    if let Some(binding) = headers.get("x-upload-binding") {
        let request = FileTransfer::Resumable {
            binding: binding.to_str().map_err(|_| unexpected())?.to_owned(),
            step: UploadStep::Append {
                offset,
                prefix_sha256: headers
                    .get("x-upload-prefix")
                    .and_then(|v| v.to_str().ok())
                    .ok_or_else(unexpected)?
                    .to_owned(),
                data_base64: STANDARD.encode(bytes),
            },
        };
        return match chunk(worker, sandbox, id, request).await? {
            AgentResponse::UploadProgress(progress) => Ok(Json(progress).into_response()),
            _ => Err(unexpected().into()),
        };
    }
    let request = FileTransfer::Write {
        offset,
        data_base64: STANDARD.encode(bytes),
    };
    match chunk(worker, sandbox, id, request).await? {
        AgentResponse::Ok => Ok(StatusCode::NO_CONTENT.into_response()),
        _ => Err(unexpected().into()),
    }
}

pub(super) async fn read(
    State(worker): State<Arc<Worker>>,
    ApiPath((sandbox, id, offset)): ApiPath<(Uuid, Uuid, u64)>,
) -> Result<Bytes, HttpError> {
    let response = chunk(worker, sandbox, id, FileTransfer::Read { offset }).await?;
    let AgentResponse::File { data_base64 } = response else {
        return Err(unexpected().into());
    };
    if data_base64.len() > FILE_CHUNK_BYTES.div_ceil(3) * 4 {
        return Err(unexpected().into());
    }
    let bytes = STANDARD.decode(data_base64).map_err(|_| unexpected())?;
    if bytes.is_empty() || bytes.len() > FILE_CHUNK_BYTES {
        return Err(unexpected().into());
    }
    Ok(Bytes::from(bytes))
}
