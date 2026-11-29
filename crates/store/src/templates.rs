//! Immutable catalog intent and source reservations. Native effects are observed
//! separately; failure, process death or missing replies never release content.
use super::*;
mod allocation_public;
mod allocations;
mod execution_public;
pub use allocations::StoredTemplateAllocation;

/// Public API boundaries preserve typed errors without private backend text.
pub fn template_public_error(error: &ApiError) -> ApiError {
    public::public_error(error)
}
mod public;
mod publication;
mod records;
use records::*;
mod retirement;
mod startups;
use retirement::retire_version;
pub use startups::StoredTemplateStartup;
pub(crate) use startups::copy_continuation as copy_startup_continuation;
pub(crate) use startups::require_activation as require_startup_activation;
#[cfg(test)]
mod tests;
mod types;
pub use types::{
    FrozenTemplateDefinition, StoredTemplate, StoredTemplateVersion, TemplateDefinition,
    TemplateVersionPhase,
};

pub(super) async fn require_unreferenced(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    snapshot: Uuid,
) -> Result<(), ApiError> {
    let retained: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM template_versions WHERE snapshot_id=? AND source_reserved=1)",
    )
    .bind(snapshot.to_string())
    .fetch_one(&mut **tx)
    .await
    .map_err(db)?;
    if retained {
        return Err(ApiError::new(
            ErrorCode::InvalidState,
            "snapshot content has pending template version references",
        ));
    }
    Ok(())
}

fn conflict(message: &str) -> ApiError {
    ApiError::new(ErrorCode::Conflict, message)
}
