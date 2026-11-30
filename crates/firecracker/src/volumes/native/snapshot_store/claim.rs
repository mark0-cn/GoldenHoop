//! A capture reservation and an unused-ID closure compete for the same
//! immutable name. A late or older producer cannot create a second claim.
use super::*;
use crate::checkpoint::CaptureIdentity;
use goldenhoop_protocol::{ApiError, ErrorCode, MAX_SANDBOX_VOLUMES};
use goldenhoop_runtime::volume_snapshots::{VolumeCaptureBinding, VolumeCaptureRefusalReceipt};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Closed {
    pub(super) receipt: VolumeCaptureRefusalReceipt,
    pub(super) source: CaptureIdentity,
    pub(super) source_store: Uuid,
}

impl Closed {
    fn validate(&self, root: &Root) -> Result<()> {
        let ids = [
            self.source.installation,
            self.source.sandbox,
            self.source.source_generation,
            self.source.capture,
            self.source_store,
            self.receipt.store,
        ];
        if ids.iter().any(Uuid::is_nil)
            || ids
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != ids.len()
            || self.source.installation != root.installation()
            || self.receipt.installation != self.source.installation
            || self.receipt.capture != self.source.capture
            || self.receipt.store != root.store()
            || self.receipt.format != 1
            || !sha(&self.source.request_sha256)
            || !sha(&self.receipt.request_sha256)
        {
            return Err(invalid("volume snapshot closed claim identity differs").into());
        }
        Ok(())
    }
}

/// The capture representation intentionally retains the original header wire
/// shape. An older binary cannot interpret the alternate claim as a capture.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(super) enum Claim {
    Capture(Box<Header>),
    Closed(Closed),
}

impl Claim {
    pub(super) fn id(&self) -> Uuid {
        match self {
            Self::Capture(header) => header.id(),
            Self::Closed(closed) => closed.source.capture,
        }
    }

    pub(super) fn validate(&self, root: &Root, scope: &Scope, id: Uuid) -> Result<()> {
        if !scope.contains(id) || self.id() != id {
            return Err(invalid("volume snapshot claim is outside its original scope").into());
        }
        match self {
            Self::Capture(header) => {
                bound_header(root, scope, id, header)?;
            }
            Self::Closed(closed) => {
                closed.validate(root)?;
                require_empty(scope, id)?;
            }
        }
        Ok(())
    }
}

pub(super) fn require_empty(scope: &Scope, id: Uuid) -> Result<()> {
    if scope.exists(&record_name(id))? {
        return Err(invalid("volume snapshot record contradicts a closed claim").into());
    }
    for i in 0..MAX_SANDBOX_VOLUMES {
        if scope.exists(&object_name(id, i))? {
            return Err(invalid("volume snapshot object contradicts a closed claim").into());
        }
    }
    Ok(())
}

impl VolumeSnapshotStore {
    /// Called under the original VM lock, with the original hold excluded.
    /// None means the exact original reservation already owns this name.
    pub(crate) fn close_unstarted(
        &self,
        binding: &VolumeCaptureBinding,
        source: CaptureIdentity,
        source_store: Uuid,
    ) -> Result<Option<VolumeCaptureRefusalReceipt>> {
        let receipt = VolumeCaptureRefusalReceipt::for_binding(binding)?;
        if binding.request.source.sandbox_id != source.sandbox
            || binding.request.source.backend_ref
                != format!("fc1:{}:{}", source.installation, source.source_generation)
            || binding.request.source.profile != crate::lifecycle::PROFILE
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "original volume capture source differs",
            )
            .into());
        }
        let closed = Closed {
            source,
            source_store,
            receipt,
        };
        closed.validate(&self.root)?;
        let _quota = self.root.quota(true)?;
        let id = closed.source.capture;
        let scope = self.root.scope(id)?;
        self.recover_headers(&scope)?;
        match self.claim(&scope, id)? {
            Some(Claim::Capture(original)) => {
                if original.intent.source != closed.source
                    || original.intent.source_store != closed.source_store
                    || !original
                        .intent
                        .slots
                        .iter()
                        .map(|slot| &slot.attachment)
                        .eq(&binding.request.attachments)
                {
                    return Err(ApiError::new(
                        ErrorCode::Conflict,
                        "volume capture is reserved for a different source",
                    )
                    .into());
                }
                Ok(None)
            }
            Some(Claim::Closed(original)) if original == closed => Ok(Some(original.receipt)),
            Some(Claim::Closed(_)) => Err(ApiError::new(
                ErrorCode::Conflict,
                "closed volume capture belongs to a different request",
            )
            .into()),
            None => {
                require_empty(&scope, id)?;
                let (_, _, history) = self.inventory()?;
                if history >= MAX_HISTORY {
                    return Err(ApiError::new(
                        ErrorCode::QuotaExceeded,
                        "volume snapshot capture history is full",
                    )
                    .into());
                }
                scope.write(&header_name(id), &closed, false)?;
                self.root.current()?;
                match self.claim(&scope, id)? {
                    Some(Claim::Closed(original)) if original == closed => {
                        Ok(Some(original.receipt))
                    }
                    _ => {
                        Err(invalid("original closed volume snapshot claim is unconfirmed").into())
                    }
                }
            }
        }
    }
}
