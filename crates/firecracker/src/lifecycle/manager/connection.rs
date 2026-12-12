//! Validate and dispatch one authenticated manager connection.
use super::*;

async fn dispatch(
    engine: &crate::lifecycle::driver::NativeEngine,
    call: DriverCall,
) -> std::result::Result<serde_json::Value, ApiError> {
    let data = match call {
        DriverCall::Probe => serde_json::to_value(engine.probe().await),
        DriverCall::Create { sandbox, request } => {
            serde_json::to_value(engine.create(&sandbox, &request).await?)
        }
        DriverCall::CreateWithVolumes {
            sandbox,
            request,
            attachments,
        } => serde_json::to_value(
            engine
                .create_with_volumes(&sandbox, &request, attachments)
                .await?,
        ),
        DriverCall::ObserveInitialBootClosure {
            sandbox,
            request,
            attachments,
        } => serde_json::to_value(
            engine
                .observe_initial_boot_closure(&sandbox, &request, attachments)
                .await?,
        ),
        DriverCall::FixedBootHandle { sandbox, request } => {
            serde_json::to_value(engine.fixed_boot_handle(&sandbox, &request).await?)
        }
        DriverCall::CollectFixedBoot { sandbox, request } => {
            serde_json::to_value(engine.collect_fixed_boot(&sandbox, &request).await?)
        }
        DriverCall::Inspect { handle } => serde_json::to_value(engine.inspect(&handle).await?),
        DriverCall::Remove { handle } => {
            engine.remove(&handle).await?;
            Ok(serde_json::Value::Null)
        }
        DriverCall::Discover => serde_json::to_value(engine.discover().await?),
        DriverCall::Pause { handle } => {
            engine.pause(&handle).await?;
            Ok(serde_json::Value::Null)
        }
        DriverCall::Resume { handle } => {
            engine.resume(&handle).await?;
            Ok(serde_json::Value::Null)
        }
        DriverCall::Rpc { handle, request } => {
            serde_json::to_value(engine.rpc_reply(&handle, &request).await?)
        }
        DriverCall::Reap => serde_json::to_value(engine.reap_expired().await?),
        DriverCall::VolumeSnapshotCapture { handle, capture } => serde_json::to_value(
            engine
                .volume_snapshot_capture(&handle, capture, true)
                .await?,
        ),
        DriverCall::VolumeSnapshotReconcile { handle, capture } => serde_json::to_value(
            engine
                .volume_snapshot_capture(&handle, capture, false)
                .await?,
        ),
        DriverCall::VolumeSnapshotInspect { handle, capture } => {
            serde_json::to_value(engine.volume_snapshot_read(&handle, capture, false).await?)
        }
        DriverCall::VolumeSnapshotPublication {
            request,
            expected_store,
        } => serde_json::to_value(
            engine
                .volume_snapshot_publication(&request, expected_store)
                .await?,
        ),
        DriverCall::VolumeSnapshotBind { request } => {
            serde_json::to_value(engine.bind_volume_capture(&request)?)
        }
        DriverCall::VolumeSnapshotCloseUnstarted { binding } => {
            serde_json::to_value(engine.close_unstarted_volume_capture(binding).await?)
        }
        DriverCall::VolumeSnapshotDrive { binding, action } => {
            serde_json::to_value(engine.volume_snapshot_drive(&binding, action).await?)
        }
        DriverCall::VolumeSnapshotCollect { handle, capture } => {
            serde_json::to_value(engine.volume_snapshot_read(&handle, capture, true).await?)
        }
        DriverCall::ManagedVolumeLimits => serde_json::to_value(engine.managed_volume_limits()?),
        DriverCall::ManagedVolume { request, action } => {
            serde_json::to_value(engine.managed_volume(&request, action).await?)
        }
        DriverCall::ObserveVolumeMounts {
            handle,
            attachments,
        } => serde_json::to_value(engine.observe_volume_mounts(&handle, &attachments).await?),
        DriverCall::CollectVolumeMount { attachment } => {
            serde_json::to_value(engine.collect_volume_mount(&attachment)?)
        }
        DriverCall::VolumeSnapshotRestore { handle, request } => serde_json::to_value(
            engine
                .volume_snapshot_restore(Some(&handle), request)
                .await?,
        ),
        DriverCall::VolumeSnapshotRestoreReconcile { request } => {
            serde_json::to_value(engine.volume_snapshot_restore(None, request).await?)
        }
        DriverCall::VolumeRestoreBind { capture, reference } => {
            serde_json::to_value(engine.bind_volume_restore(&capture, &reference).await?)
        }
        DriverCall::VolumeRestoreDrive { binding, action } => {
            serde_json::to_value(engine.volume_restore_drive(*binding, action).await?)
        }
        DriverCall::RootfsCapture { handle, capture } => {
            Ok(engine.rootfs_capture(&handle, capture).await?)
        }
        DriverCall::RootfsInspect { handle, capture } => {
            Ok(engine.rootfs_read(&handle, capture, false).await?)
        }
        DriverCall::RootfsReconcile { handle, capture } => {
            Ok(engine.rootfs_reconcile(&handle, capture).await?)
        }
        DriverCall::RootfsValidate { handle, capture } => {
            Ok(engine.rootfs_validate(&handle, capture).await?)
        }
        DriverCall::RootfsCollect { handle, capture } => {
            Ok(engine.rootfs_read(&handle, capture, true).await?)
        }
        DriverCall::RootfsBoot { boot } => serde_json::to_value(engine.rootfs_boot(&boot).await?),
        DriverCall::RootfsBootObservation { boot } => {
            Ok(engine.rootfs_boot_observation(&boot).await?)
        }
        DriverCall::RootfsBootCollect { boot } => {
            engine.rootfs_boot_collect(&boot).await?;
            Ok(serde_json::Value::Null)
        }
        DriverCall::RootfsPin { pin } => {
            serde_json::to_value(engine.rootfs_content_pin(&pin).await?)
        }
        DriverCall::RootfsPinInspect { pin } => {
            serde_json::to_value(engine.rootfs_content_pin_inspect(&pin)?)
        }
        DriverCall::RootfsPinClose { pin } => {
            serde_json::to_value(engine.rootfs_content_pin_close(&pin)?)
        }
        DriverCall::CheckpointCapture { handle, capture } => {
            Ok(engine.checkpoint_capture(&handle, capture).await?)
        }
        DriverCall::CheckpointCaptureObserved { handle, capture } => {
            Ok(engine.checkpoint_capture_observed(&handle, capture).await?)
        }
        DriverCall::CheckpointReconcileBound { handle, capture } => {
            Ok(engine.checkpoint_reconcile_bound(&handle, capture).await?)
        }
        DriverCall::CheckpointInspect { capture } => {
            Ok(engine.checkpoint_read(capture, false).await?)
        }
        DriverCall::CheckpointInspectBound { handle, capture } => Ok(engine
            .checkpoint_read_bound(&handle, capture, false)
            .await?),
        DriverCall::CheckpointCollect { capture } => {
            Ok(engine.checkpoint_read(capture, true).await?)
        }
        DriverCall::CheckpointCollectBound { handle, capture } => {
            Ok(engine.checkpoint_read_bound(&handle, capture, true).await?)
        }
        DriverCall::CheckpointRestore { restore } => {
            serde_json::to_value(engine.checkpoint_restore(&restore).await?)
        }
        DriverCall::CheckpointRestoreCollect { restore } => {
            engine.checkpoint_restore_collect(&restore).await?;
            Ok(serde_json::Value::Null)
        }
    };
    data.map_err(|_| ApiError::new(ErrorCode::Internal, "cannot encode native manager result"))
}

pub(super) async fn serve(
    stream: UnixStream,
    owner: ManagerRecord,
    engine: crate::lifecycle::driver::NativeEngine,
    shutdown: Arc<Notify>,
    rpc_permits: Arc<Semaphore>,
) -> Result<()> {
    if stream.peer_cred()?.uid() != 0 {
        return Err(invalid("native manager peer is not root").into());
    }
    let mut stream = BufReader::new(stream);
    let frame = tokio::time::timeout(
        Duration::from_secs(10),
        read_frame(&mut stream, FRAME_LIMIT),
    )
    .await??;
    let request: Request = serde_json::from_slice(&frame)?;
    drop(frame);
    if request.installation_id != owner.installation_id
        || request.epoch != owner.epoch
        || request.config_sha256 != owner.config_sha256
    {
        return Err(invalid("native manager request ownership mismatch").into());
    }
    let stop = matches!(request.operation, Operation::Shutdown);
    let _rpc_permit = if matches!(&request.operation,Operation::Call{call} if matches!(call.as_ref(),DriverCall::Rpc{..}))
    {
        Some(
            rpc_permits
                .acquire_owned()
                .await
                .map_err(|_| invalid("native RPC admission stopped"))?,
        )
    } else {
        None
    };
    let result = match request.operation {
        Operation::Shutdown => Ok(serde_json::json!({"stop_requested":true,"cleanup":"pending"})),
        Operation::Call { call } => dispatch(&engine, *call).await,
        Operation::CreatePrepared { create } => {
            let check =
                engine.validate_prepared_info(&create.sandbox, &create.request, &create.image);
            if let Err(error) = check {
                Err(error
                    .downcast_ref::<ApiError>()
                    .cloned()
                    .unwrap_or_else(unavailable))
            } else {
                if !stream.buffer().is_empty() {
                    return Err(
                        invalid("unexpected buffered bytes before private image input").into(),
                    );
                }
                let mut ready = serde_json::to_vec(&Reply {
                    installation_id: owner.installation_id,
                    epoch: owner.epoch,
                    config_sha256: owner.config_sha256.clone(),
                    result: Ok(serde_json::json!({"image_input":"ready"})),
                })?;
                ready.push(b'\n');
                tokio::time::timeout(Duration::from_secs(10), stream.get_mut().write_all(&ready))
                    .await??;
                let file = tokio::time::timeout(
                    Duration::from_secs(10),
                    crate::lifecycle::descriptor::receive(stream.get_ref()),
                )
                .await??;
                engine
                    .create_prepared(
                        &create.sandbox,
                        &create.request,
                        create.image,
                        file,
                        create.attachments,
                    )
                    .await
                    .and_then(|handle| {
                        serde_json::to_value(handle).map_err(|_| {
                            ApiError::new(ErrorCode::Internal, "cannot encode native result")
                        })
                    })
            }
        }
    };
    let mut bytes = serde_json::to_vec(&Reply {
        installation_id: owner.installation_id,
        epoch: owner.epoch,
        config_sha256: owner.config_sha256,
        result,
    })?;
    if bytes.len() >= FRAME_LIMIT {
        return Err(invalid("native manager reply exceeds frame limit").into());
    }
    bytes.push(b'\n');
    let sent =
        tokio::time::timeout(Duration::from_secs(10), stream.get_mut().write_all(&bytes)).await;
    if stop {
        shutdown.notify_one();
    }
    sent??;
    stream.get_mut().shutdown().await?;
    Ok(())
}
