use super::*;

async fn insert_attachment(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    installation: Uuid,
    id: Uuid,
    target: Uuid,
    mount: &VolumeMount,
) -> Result<StoredVolumeAttachment, ApiError> {
    let volume = load_volume(tx, mount.volume_id, installation).await?;
    if volume.phase != ManagedVolumePhase::Ready || volume.delete_requested {
        return Err(conflict("volume is not accepting new attachments"));
    }
    let request = ManagedVolumeAttachment {
        attachment: id,
        reference_sha256: ManagedVolumeAttachment::reference_fingerprint(
            volume.reference.as_ref().ok_or_else(internal)?,
        )?,
        volume: volume.request,
        target,
        mount_name: mount.mount_name.clone(),
        read_only: mount.read_only,
    };
    request.validate()?;
    require_target(tx, &request).await?;
    super::super::volume_restorations::require_attachment_owner(tx, &request).await?;
    let target_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM managed_volume_attachments WHERE target_id=? AND closed=0",
    )
    .bind(target.to_string())
    .fetch_one(&mut **tx)
    .await
    .map_err(db)?;
    if super::super::volume_restorations::allocated_mount_slots(tx, Some(id)).await? >= 65536
        || target_count >= 16
    {
        return Err(ApiError::new(
            ErrorCode::QuotaExceeded,
            "volume attachment quota exceeded",
        ));
    }
    let busy:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM managed_volume_attachments WHERE closed=0 AND ((volume_id=? AND (read_only=0 OR ?=0 OR target_id=?)) OR (target_id=? AND mount_name=?)))")
        .bind(request.volume.volume.to_string()).bind(request.read_only).bind(target.to_string())
        .bind(&request.mount_name).fetch_one(&mut **tx).await.map_err(db)?;
    if busy {
        return Err(conflict(
            "volume writer, target backing or mount already has an original lease",
        ));
    }
    sqlx::query("INSERT INTO managed_volume_attachments(id,volume_id,target_id,mount_name,read_only,request_sha256,request,created_at) VALUES(?,?,?,?,?,?,?,?)")
        .bind(id.to_string()).bind(request.volume.volume.to_string()).bind(target.to_string()).bind(&request.mount_name).bind(request.read_only)
        .bind(request.fingerprint()?).bind(encode(&request)?).bind(Utc::now().to_rfc3339()).execute(&mut **tx).await.map_err(db)?;
    load_attachment(tx, id, installation).await
}

async fn target_attachments(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    installation: Uuid,
    target: Uuid,
) -> Result<Vec<StoredVolumeAttachment>, ApiError> {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM managed_volume_attachments WHERE target_id=? ORDER BY mount_name,id LIMIT 17",
    ).bind(target.to_string()).fetch_all(&mut **tx).await.map_err(db)?;
    if ids.len() > 16 {
        return Err(conflict("sandbox volume attachment history exceeds bounds"));
    }
    let mut values = Vec::with_capacity(ids.len());
    for id in ids {
        values.push(
            load_attachment(
                tx,
                Uuid::parse_str(&id).map_err(|_| internal())?,
                installation,
            )
            .await?,
        );
    }
    Ok(values)
}

fn require_original_mounts(
    request: &CreateSandbox,
    values: &[StoredVolumeAttachment],
) -> Result<(), ApiError> {
    validate_volume_mounts(&request.volumes)?;
    if values.len() != request.volumes.len()
        || request.volumes.iter().any(|mount| {
            values
                .iter()
                .filter(|value| {
                    let attachment = &value.request;
                    mount.volume_id == attachment.volume.volume
                        && mount.mount_name == attachment.mount_name
                        && mount.read_only == attachment.read_only
                })
                .count()
                != 1
        })
    {
        return Err(conflict(
            "stored sandbox volume set differs from its original creation",
        ));
    }
    Ok(())
}

async fn attach_observed(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    value: &StoredVolumeAttachment,
    observed: &ManagedVolumeAttachmentObservation,
) -> Result<(), ApiError> {
    observed.validate_for(&value.request, false)?;
    let receipt = provider_receipt(&value.request.fingerprint()?, observed.receipt());
    if !value.dispatched
        || value.closed
        || value.receipt.as_ref().is_some_and(|old| old != &receipt)
    {
        return Err(conflict(
            "attachment ACK cannot replace or revive the original lease",
        ));
    }
    sqlx::query("UPDATE managed_volume_attachments SET attached=1,receipt=? WHERE id=?")
        .bind(encode(&receipt)?)
        .bind(value.request.attachment.to_string())
        .execute(&mut **tx)
        .await
        .map_err(db)?;
    Ok(())
}

impl Store {
    /// The immutable attachment history reconstructs the exact same capture
    /// request even after the source and its leases have been collected.
    pub(crate) async fn snapshot_volume_mounts(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        source: &StoredSandbox,
        require_open: bool,
    ) -> Result<Vec<ManagedVolumeAttachment>, ApiError> {
        if source.request.volumes.is_empty() {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "volume snapshot source has no admitted volumes",
            ));
        }
        let values = target_attachments(tx, self.installation_id, source.sandbox.id).await?;
        require_original_mounts(&source.request, &values)?;
        if values.iter().any(|value| {
            !value.dispatched || !value.attached || require_open && (value.closing || value.closed)
        }) {
            return Err(conflict(
                "volume snapshot source mounts are not fully observed",
            ));
        }
        Ok(values.into_iter().map(|value| value.request).collect())
    }

    pub(crate) async fn require_sandbox_volume_state(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        previous: &StoredSandbox,
        observed: &Sandbox,
    ) -> Result<(), ApiError> {
        if previous.request.volumes.is_empty() {
            return Ok(());
        }
        let absent = observed.cleanup == CleanupState::Complete;
        let present = matches!(observed.state, SandboxState::Running | SandboxState::Paused);
        if absent || present {
            let values = target_attachments(tx, self.installation_id, previous.sandbox.id).await?;
            if absent
                && values.is_empty()
                && super::super::volume_restorations::discarded_before_mounts(
                    tx,
                    previous.sandbox.id,
                )
                .await?
            {
                return Ok(());
            }
            require_original_mounts(&previous.request, &values)?;
            if absent && values.iter().any(|v| !v.closed)
                || present
                    && values
                        .iter()
                        .any(|v| !v.dispatched || !v.attached || v.closed)
            {
                return Err(conflict(
                    "sandbox state requires observed original volume leases",
                ));
            }
        }
        Ok(())
    }

    /// Runs inside the root sandbox creation transaction, before a worker can
    /// observe its pending row. One invalid mount rolls back the entire set.
    pub(crate) async fn plan_sandbox_volume_mounts(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        target: Uuid,
        mounts: &[VolumeMount],
    ) -> Result<(), ApiError> {
        for mount in mounts {
            insert_attachment(tx, self.installation_id, Uuid::new_v4(), target, mount).await?;
        }
        Ok(())
    }

    pub(crate) async fn materialize_restore_volume_mount(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        id: Uuid,
        target: Uuid,
        mount: &VolumeMount,
    ) -> Result<(), ApiError> {
        insert_attachment(tx, self.installation_id, id, target, mount).await?;
        Ok(())
    }

    pub async fn sandbox_volume_attachments(
        &self,
        target: Uuid,
    ) -> Result<Vec<StoredVolumeAttachment>, ApiError> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let values = target_attachments(&mut tx, self.installation_id, target).await?;
        tx.commit().await.map_err(db)?;
        Ok(values)
    }

    /// Commit the complete first dispatch as one intent. A retry returns the
    /// same original mount group. It cannot exchange individual lease IDs.
    pub async fn begin_sandbox_volume_boot(
        &self,
        target: Uuid,
    ) -> Result<Vec<ManagedVolumeAttachment>, ApiError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        let row = sqlx::query("SELECT * FROM sandboxes WHERE id=?")
            .bind(target.to_string())
            .fetch_optional(&mut *tx)
            .await
            .map_err(db)?
            .ok_or_else(|| not_found("sandbox"))?;
        let stored = sandbox_row(&row)?;
        let values = target_attachments(&mut tx, self.installation_id, target).await?;
        require_original_mounts(&stored.request, &values)?;
        if stored.sandbox.desired_state != DesiredState::Running
            || !matches!(
                stored.sandbox.state,
                SandboxState::Pending | SandboxState::Starting | SandboxState::Unknown
            )
            || stored.ever_running
            || stored.sandbox.expires_at <= Utc::now()
            || values.iter().any(|value| value.closing || value.closed)
        {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "sandbox volume boot lease has closed or expired",
            ));
        }
        if values.iter().any(|value| !value.dispatched) {
            if values.iter().any(|value| value.dispatched) {
                return Err(conflict("volume boot has a partial original dispatch"));
            }
            for value in &values {
                require_target(&mut tx, &value.request).await?;
                let volume =
                    load_volume(&mut tx, value.request.volume.volume, self.installation_id).await?;
                if volume.phase != ManagedVolumePhase::Ready
                    || volume.delete_requested
                    || volume.request != value.request.volume
                    || value.request.reference_sha256
                        != ManagedVolumeAttachment::reference_fingerprint(
                            volume.reference.as_ref().ok_or_else(internal)?,
                        )?
                {
                    return Err(ApiError::new(
                        ErrorCode::InvalidRequest,
                        "original volume no longer admits a sandbox boot",
                    ));
                }
            }
            sqlx::query(
                "UPDATE managed_volume_attachments SET dispatched=1 WHERE target_id=? AND closed=0",
            )
            .bind(target.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        }
        tx.commit().await.map_err(db)?;
        Ok(values.into_iter().map(|value| value.request).collect())
    }

    pub async fn acknowledge_sandbox_volume_boot(
        &self,
        target: Uuid,
        request: &CreateSandbox,
        observations: &[ManagedVolumeAttachmentObservation],
    ) -> Result<(), ApiError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        let values = target_attachments(&mut tx, self.installation_id, target).await?;
        require_original_mounts(request, &values)?;
        if observations.len() != values.len() {
            return Err(conflict(
                "provider did not observe the complete original volume set",
            ));
        }
        for (value, observed) in values.iter().zip(observations) {
            attach_observed(&mut tx, value, observed).await?;
        }
        tx.commit().await.map_err(db)?;
        Ok(())
    }

    /// Used after runtime absence has been confirmed; dispatched leases still
    /// need independent provider receipts before sandbox cleanup can settle.
    pub async fn close_sandbox_volume_mounts(
        &self,
        target: Uuid,
    ) -> Result<Vec<ManagedVolumeAttachment>, ApiError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        let mut dispatched = Vec::new();
        for value in target_attachments(&mut tx, self.installation_id, target).await? {
            close_attachment(&mut tx, &value).await?;
            if value.dispatched && !value.closed {
                dispatched.push(value.request);
            }
        }
        tx.commit().await.map_err(db)?;
        Ok(dispatched)
    }

    pub async fn create_managed_volume_attachment(
        &self,
        volume: Uuid,
        target: Uuid,
        mount_name: &str,
        read_only: bool,
        key: &str,
    ) -> Result<StoredVolumeAttachment, ApiError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        let id = Uuid::new_v4();
        let fingerprint = fingerprint(&(volume, target, mount_name, read_only))?;
        if let Some(previous) = reserve(
            &mut tx,
            &format!("managed_volumes:attach:{target}"),
            key,
            &fingerprint,
            id,
        )
        .await?
        {
            let value = load_attachment(&mut tx, previous, self.installation_id).await?;
            tx.commit().await.map_err(db)?;
            return Ok(value);
        }
        let value = insert_attachment(
            &mut tx,
            self.installation_id,
            id,
            target,
            &VolumeMount {
                volume_id: volume,
                mount_name: mount_name.to_owned(),
                read_only,
            },
        )
        .await?;
        tx.commit().await.map_err(db)?;
        Ok(value)
    }

    pub async fn managed_volume_attachment(
        &self,
        id: Uuid,
    ) -> Result<StoredVolumeAttachment, ApiError> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let value = load_attachment(&mut tx, id, self.installation_id).await?;
        tx.commit().await.map_err(db)?;
        Ok(value)
    }

    pub async fn outstanding_volume_attachments(
        &self,
    ) -> Result<Vec<StoredVolumeAttachment>, ApiError> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM managed_volume_attachments WHERE closed=0 ORDER BY created_at,id",
        )
        .fetch_all(&mut *tx)
        .await
        .map_err(db)?;
        let mut values = Vec::with_capacity(ids.len());
        for id in ids {
            values.push(
                load_attachment(
                    &mut tx,
                    Uuid::parse_str(&id).map_err(|_| internal())?,
                    self.installation_id,
                )
                .await?,
            );
        }
        tx.commit().await.map_err(db)?;
        Ok(values)
    }

    pub async fn begin_managed_volume_attachment(
        &self,
        id: Uuid,
    ) -> Result<Option<ManagedVolumeAttachment>, ApiError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        let value = load_attachment(&mut tx, id, self.installation_id).await?;
        let request = if !value.dispatched && !value.closing {
            let volume =
                load_volume(&mut tx, value.request.volume.volume, self.installation_id).await?;
            if volume.phase != ManagedVolumePhase::Ready || volume.delete_requested {
                return Err(conflict("volume no longer admits attachment dispatch"));
            }
            require_target(&mut tx, &value.request).await?;
            sqlx::query("UPDATE managed_volume_attachments SET dispatched=1 WHERE id=?")
                .bind(id.to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            Some(value.request)
        } else {
            None
        };
        tx.commit().await.map_err(db)?;
        Ok(request)
    }

    pub async fn managed_volume_attached(
        &self,
        id: Uuid,
        observed: &ManagedVolumeAttachmentObservation,
    ) -> Result<(), ApiError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        let value = load_attachment(&mut tx, id, self.installation_id).await?;
        attach_observed(&mut tx, &value, observed).await?;
        tx.commit().await.map_err(db)?;
        Ok(())
    }

    pub async fn close_managed_volume_attachment(&self, id: Uuid) -> Result<(), ApiError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        let value = load_attachment(&mut tx, id, self.installation_id).await?;
        close_attachment(&mut tx, &value).await?;
        tx.commit().await.map_err(db)?;
        Ok(())
    }

    pub async fn managed_volume_attachment_collected(
        &self,
        id: Uuid,
        observed: &ManagedVolumeAttachmentObservation,
    ) -> Result<(), ApiError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        let value = load_attachment(&mut tx, id, self.installation_id).await?;
        observed.validate_for(&value.request, true)?;
        let receipt = provider_receipt(&value.request.fingerprint()?, observed.receipt());
        if !value.dispatched
            || !value.closing
            || value.collection.as_ref().is_some_and(|old| old != &receipt)
        {
            return Err(conflict(
                "attachment collection lacks its original closing dispatch",
            ));
        }
        sqlx::query("UPDATE managed_volume_attachments SET closed=1,collection=? WHERE id=?")
            .bind(encode(&receipt)?)
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        tx.commit().await.map_err(db)?;
        Ok(())
    }
}
