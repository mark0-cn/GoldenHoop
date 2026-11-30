//! Only the original volume store may resolve a dispatched capture.
use super::*;
use goldenhoop_runtime::volume_snapshots::{VolumeCaptureAction as Action, VolumeCaptureState};

impl Worker {
    pub(super) async fn reconcile_volume_snapshot(
        &self,
        stored: StoredSnapshot,
        driver: &dyn WorkerDriver,
    ) -> Result<(), ApiError> {
        let id = stored.snapshot.id;
        let (binding, action) = if stored.dispatched {
            let binding = self.store.volume_capture_binding(id).await?;
            let action = if stored.snapshot.state == SnapshotState::Collecting {
                self.store
                    .begin_snapshot_collection(id, &stored.source_handle)
                    .await?;
                Action::Collect
            } else if stored.snapshot.state == SnapshotState::Failed && !stored.source_fenced {
                Action::Collect
            } else {
                Action::Reconcile
            };
            (binding, action)
        } else {
            let request = self.store.volume_capture_request(id).await?;
            let binding = driver.bind_volume_capture(&request).await?;
            if binding.request != request {
                return Err(inconsistent());
            }
            let dispatch = self.store.begin_volume_capture(&binding).await?;
            let action = if dispatch.first_dispatch {
                Action::Start
            } else {
                Action::Reconcile
            };
            (binding, action)
        };
        let observed = driver.advance_volume_capture(&binding, action).await?;
        observed.validate_for(&binding)?;
        if action == Action::Collect && !matches!(observed.state(), VolumeCaptureState::Collected) {
            return Err(ApiError::new(
                ErrorCode::BackendUnavailable,
                "original volume capture collection remains unconfirmed",
            ));
        }
        match observed.state() {
            VolumeCaptureState::Pending => Ok(()),
            VolumeCaptureState::Ready(evidence) => self.store.volume_capture_ready(evidence).await,
            VolumeCaptureState::Refused(receipt) if action == Action::Reconcile => {
                self.store.volume_capture_refused(receipt).await
            }
            VolumeCaptureState::Failed { .. } | VolumeCaptureState::Collected => {
                self.store.volume_capture_terminal(&observed).await
            }
            VolumeCaptureState::Refused(_) => Err(inconsistent()),
        }
    }
}
