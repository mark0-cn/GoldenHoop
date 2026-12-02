use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

/// Stable category for API errors. For instance, refresh a stale revision on [`Self::Conflict`]
/// or select a different profile on [`Self::UnsupportedCapability`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidRequest,
    Unauthorized,
    Forbidden,
    NotFound,
    /// The request conflicts with a stored revision, identity or another request.
    Conflict,
    /// The resource's current lifecycle does not permit this operation.
    InvalidState,
    /// The selected runtime or configuration cannot supply the requested feature.
    UnsupportedCapability,
    BackendUnavailable,
    QuotaExceeded,
    DeadlineExceeded,
    Internal,
}

/// Structured error returned by GoldenHoop. Branch on the code and retain the request ID when
/// reporting an issue.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ApiError {
    pub code: ErrorCode,
    /// Human-readable explanation. Its wording can change between releases.
    pub message: String,
    /// Request correlation identifier assigned by the service, when available.
    pub request_id: Option<Uuid>,
    /// Whether retrying may help. Reuse the original idempotency key when replaying a mutation.
    pub retryable: bool,
}

impl ApiError {
    /// Create an error without a request ID. Backend unavailability and exceeded quota set the
    /// retry hint by default.
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            request_id: None,
            retryable: matches!(
                code,
                ErrorCode::BackendUnavailable | ErrorCode::QuotaExceeded
            ),
        }
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}: {}", self.code, self.message)
    }
}

impl std::error::Error for ApiError {}
