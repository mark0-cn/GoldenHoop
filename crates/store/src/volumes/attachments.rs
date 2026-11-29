use super::*;

impl Store {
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
        let volume = load_volume(&mut tx, volume, self.installation_id).await?;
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
            mount_name: mount_name.to_owned(),
            read_only,
        };
        request.validate()?;
        require_target(&mut tx, &request).await?;
        let row=sqlx::query("SELECT COUNT(*) AS total,COALESCE(SUM(CASE WHEN target_id=? AND closed=0 THEN 1 ELSE 0 END),0) AS target_count FROM managed_volume_attachments")
            .bind(target.to_string()).fetch_one(&mut *tx).await.map_err(db)?;
        if row.try_get::<i64, _>("total").map_err(db)? >= 65536
            || row.try_get::<i64, _>("target_count").map_err(db)? >= 16
        {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "volume attachment quota exceeded",
            ));
        }
        let conflict:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM managed_volume_attachments WHERE closed=0 AND ((volume_id=? AND (read_only=0 OR ?=0 OR target_id=?)) OR (target_id=? AND mount_name=?)))")
            .bind(request.volume.volume.to_string()).bind(read_only).bind(target.to_string())
            .bind(target.to_string()).bind(mount_name).fetch_one(&mut *tx).await.map_err(db)?;
        if conflict {
            return Err(super::conflict(
                "volume writer, target backing or mount already has an original lease",
            ));
        }
        sqlx::query("INSERT INTO managed_volume_attachments(id,volume_id,target_id,mount_name,read_only,request_sha256,request,created_at) VALUES(?,?,?,?,?,?,?,?)")
            .bind(id.to_string()).bind(request.volume.volume.to_string()).bind(target.to_string()).bind(mount_name).bind(read_only)
            .bind(request.fingerprint()?).bind(encode(&request)?).bind(Utc::now().to_rfc3339()).execute(&mut *tx).await.map_err(db)?;
        let value = load_attachment(&mut tx, id, self.installation_id).await?;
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
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db)?;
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
