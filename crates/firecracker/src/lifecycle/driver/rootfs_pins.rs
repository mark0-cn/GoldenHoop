//! Private logical version references; they allocate no VM or launch authority.
use super::*;
use crate::rootfs::{
    RootfsManifest,
    storage::{RootfsContentPin, RootfsContentPinPhase, RootfsContentPinStatus},
};

fn error(value: Box<dyn std::error::Error + Send + Sync>) -> ApiError {
    value
        .downcast_ref::<ApiError>()
        .cloned()
        .unwrap_or_else(|| unavailable(value))
}

impl NativeEngine {
    fn validate_rootfs_pin_identity(
        &self,
        pin: &RootfsContentPin,
    ) -> std::result::Result<(), ApiError> {
        pin.validate().map_err(|_| {
            ApiError::new(
                ErrorCode::InvalidRequest,
                "rootfs content-pin identity differs",
            )
        })?;
        if pin.reference.installation != self.inner.cfg.installation_id {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "rootfs content pin belongs to another installation",
            ));
        }
        Ok(())
    }
    pub(in crate::lifecycle) async fn rootfs_content_pin(
        &self,
        pin: &RootfsContentPin,
    ) -> std::result::Result<RootfsContentPinStatus, ApiError> {
        let result: Result<RootfsContentPinStatus> = async {
            self.validate_rootfs_pin_identity(pin)?;
            let store = self.inner.cfg.rootfs_store()?;
            match store.inspect_content_pin(pin) {
                Ok(status) if status.phase == RootfsContentPinPhase::Closed => return Ok(status),
                Ok(_) => {}
                Err(value)
                    if value
                        .downcast_ref::<ApiError>()
                        .is_some_and(|e| e.code == ErrorCode::NotFound) => {}
                Err(value) => return Err(value),
            }
            let preview: RootfsManifest =
                serde_json::from_value(store.inspect(pin.reference.capture)?["manifest"].clone())?;
            let boot = self
                .inner
                .cfg
                .rootfs_boot_contract_for_origin(&preview.intent.origin)?;
            // Publish the original hold before yielding. A lost IPC waiter can
            // never leave a later untracked pin writer or release this reference.
            let status = store.reserve_content_pin(pin, &boot)?;
            if status.phase == RootfsContentPinPhase::Closed {
                return Ok(status);
            }
            let permit = self
                .inner
                .capture_slot
                .clone()
                .try_acquire_owned()
                .map_err(|_| {
                    let mut value = ApiError::new(
                        ErrorCode::BackendUnavailable,
                        "rootfs pin verification worker is reserved",
                    );
                    value.retryable = true;
                    value
                })?;
            let pin = pin.clone();
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                store.verify_content_pin(&pin, &boot)
            })
            .await?
        }
        .await;
        result.map_err(error)
    }
    pub(in crate::lifecycle) fn rootfs_content_pin_inspect(
        &self,
        pin: &RootfsContentPin,
    ) -> std::result::Result<RootfsContentPinStatus, ApiError> {
        self.validate_rootfs_pin_identity(pin)?;
        self.inner
            .cfg
            .rootfs_store()
            .and_then(|store| store.inspect_content_pin(pin))
            .map_err(error)
    }
    pub(in crate::lifecycle) fn rootfs_content_pin_close(
        &self,
        pin: &RootfsContentPin,
    ) -> std::result::Result<RootfsContentPinStatus, ApiError> {
        self.validate_rootfs_pin_identity(pin)?;
        self.inner
            .cfg
            .rootfs_store()
            .and_then(|store| store.close_content_pin(pin))
            .map_err(error)
    }
}
