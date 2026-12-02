//! Disk capture recovery never terminates a live source as implicit cleanup.
use super::*;
#[cfg(test)]
mod tests;

fn request(stored: &StoredSnapshot, source: &StoredSandbox) -> RootfsCaptureRequest {
    RootfsCaptureRequest {
        id: stored.snapshot.id,
        source: source.sandbox.clone(),
        handle: stored.source_handle.clone(),
        created_at: stored.snapshot.created_at,
    }
}
fn matches(observed: &RootfsCaptureObservation, stored: &StoredSnapshot) -> Result<(), ApiError> {
    if observed.id != stored.snapshot.id || observed.source != stored.source_handle {
        return Err(inconsistent());
    }
    Ok(())
}
impl Worker {
    pub(super) async fn reconcile_rootfs_snapshot(
        &self,
        stored: StoredSnapshot,
        source: StoredSandbox,
        driver: &dyn WorkerDriver,
    ) -> Result<(), ApiError> {
        let id = stored.snapshot.id;
        let capture = request(&stored, &source);
        let rootfs = driver.operations().rootfs_capture()?;
        if matches!(
            stored.snapshot.state,
            SnapshotState::Failed | SnapshotState::Collecting
        ) {
            return self.collect_rootfs_snapshot(stored, &capture, rootfs).await;
        }
        if !stored.dispatched {
            rootfs.validate_rootfs_capture(&capture)?;
        }
        let dispatch = self
            .store
            .begin_snapshot_capture(id, &stored.source_handle)
            .await?;
        let observed = if dispatch.first_dispatch {
            rootfs.capture_rootfs(&capture).await?
        } else {
            rootfs.inspect_rootfs_capture(&capture).await?
        };
        matches(&observed, &stored)?;
        if observed.source_released {
            self.store
                .rootfs_source_released(id, &stored.source_handle)
                .await?;
        }
        match observed.state {
            RootfsCaptureState::Pending => Ok(()),
            RootfsCaptureState::Unknown(error) => {
                self.store.snapshot_capture_unknown(id, &error).await
            }
            RootfsCaptureState::Ready {
                manifest,
                reference,
            } => {
                if !observed.source_released {
                    return Err(inconsistent());
                }
                self.store
                    .snapshot_capture_ready(id, &stored.source_handle, &manifest, &reference)
                    .await
            }
            RootfsCaptureState::Refused { reason, receipt } => {
                if !observed.source_released {
                    return Err(inconsistent());
                }
                self.store
                    .snapshot_capture_refused(id, &stored.source_handle, &reason, &receipt)
                    .await
            }
            RootfsCaptureState::Failed(error) => {
                self.store
                    .snapshot_capture_failed(id, &stored.source_handle, &error)
                    .await?;
                self.collect_rootfs_snapshot(self.store.snapshot(id).await?, &capture, rootfs)
                    .await
            }
            RootfsCaptureState::Collected => {
                if !observed.source_released {
                    return Err(inconsistent());
                }
                self.store
                    .snapshot_capture_failed(
                        id,
                        &stored.source_handle,
                        &ApiError::new(
                            ErrorCode::InvalidState,
                            "rootfs content was collected before Ready publication",
                        ),
                    )
                    .await?;
                self.store
                    .snapshot_capture_collected(id, &stored.source_handle)
                    .await
            }
        }
    }
    async fn collect_rootfs_snapshot(
        &self,
        stored: StoredSnapshot,
        capture: &RootfsCaptureRequest,
        rootfs: &dyn RootfsCaptureOps,
    ) -> Result<(), ApiError> {
        let id = stored.snapshot.id;
        let observed = rootfs.collect_rootfs_capture(capture).await?;
        matches(&observed, &stored)?;
        if observed.source_released {
            self.store
                .rootfs_source_released(id, &stored.source_handle)
                .await?;
        }
        let current = self.store.snapshot(id).await?;
        if current.source_fenced {
            let error = ApiError::new(
                ErrorCode::BackendUnavailable,
                "original rootfs source release remains unconfirmed",
            );
            return if current.snapshot.state == SnapshotState::Collecting {
                self.store.snapshot_collection_unknown(id, &error).await
            } else {
                self.store.snapshot_cleanup_unknown(id).await
            };
        }
        if current.snapshot.state == SnapshotState::Collecting {
            self.store
                .begin_snapshot_collection(id, &stored.source_handle)
                .await?;
            return match observed.state {
                RootfsCaptureState::Collected => {
                    self.store
                        .complete_snapshot_collection(id, &stored.source_handle, None)
                        .await
                }
                RootfsCaptureState::Refused { reason, receipt } => {
                    self.store
                        .complete_snapshot_collection(
                            id,
                            &stored.source_handle,
                            Some((&reason, &receipt)),
                        )
                        .await
                }
                _ => {
                    self.store
                        .snapshot_collection_unknown(
                            id,
                            &ApiError::new(
                                ErrorCode::BackendUnavailable,
                                "original rootfs content collection remains unconfirmed",
                            ),
                        )
                        .await
                }
            };
        }
        match observed.state {
            RootfsCaptureState::Collected => {
                self.store
                    .snapshot_capture_collected(id, &stored.source_handle)
                    .await
            }
            RootfsCaptureState::Refused { reason, receipt } => {
                self.store
                    .snapshot_capture_refused(id, &stored.source_handle, &reason, &receipt)
                    .await
            }
            _ => self.store.snapshot_cleanup_unknown(id).await,
        }
    }
}
