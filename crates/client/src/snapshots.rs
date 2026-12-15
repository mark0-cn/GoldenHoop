use super::*;

fn record(
    value: &Snapshot,
    id: Option<Uuid>,
    source: Option<Uuid>,
    kind: Option<SnapshotKind>,
) -> Result<()> {
    if value.id.is_nil()
        || value.source_sandbox_id.is_nil()
        || id.is_some_and(|id| id != value.id)
        || source.is_some_and(|id| id != value.source_sandbox_id)
        || kind.is_some_and(|kind| kind != value.kind)
        || value.state == SnapshotState::Ready && value.manifest.is_none()
        || value.state == SnapshotState::Collected && value.cleanup != CleanupState::Complete
        || value.cleanup == CleanupState::Complete
            && !matches!(
                value.state,
                SnapshotState::Collected | SnapshotState::Failed
            )
    {
        return Err(Error::Protocol(
            "snapshot identity or completion evidence mismatch",
        ));
    }
    if let Some(manifest) = &value.manifest
        && (manifest.format_version != 1
            || manifest.id != value.id
            || manifest.source_sandbox_id != value.source_sandbox_id
            || manifest.kind != value.kind
            || manifest.driver.is_empty()
            || manifest.architecture.is_empty()
            || manifest.runtime_version.is_empty()
            || manifest.image_digest.is_empty()
            || manifest.objects.is_empty()
            || manifest.objects.values().any(|v| {
                !v.strip_prefix("sha256:").is_some_and(|sha| {
                    sha.len() == 64
                        && sha
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                })
            })
            || value.kind == SnapshotKind::MemoryAndDisk
                && (manifest.objects.len() != 3
                    || ["state", "memory", "disk"]
                        .iter()
                        .any(|k| !manifest.objects.contains_key(*k))))
    {
        return Err(Error::Protocol(
            "snapshot manifest differs from public resource",
        ));
    }
    Ok(())
}
impl Client {
    /// Boot an independent branch from a ready rootfs snapshot. Use one stable
    /// key per branch. A wait failure leaves the target recoverable by that key.
    pub async fn fork(&self, snapshot: Uuid, target: CreateSandbox, key: &str) -> Result<Sandbox> {
        let source = self.snapshot(snapshot).await?;
        if source.kind != SnapshotKind::Rootfs || source.state != SnapshotState::Ready {
            return Err(Error::Protocol("fork requires a ready rootfs snapshot"));
        }
        let job = self
            .restore_snapshot(snapshot, &RestoreSnapshot { target }, key)
            .await?;
        let op = self
            .wait_operation(job.operation.id, Duration::from_secs(180))
            .await?;
        let branch = self.sandbox(job.sandbox.id).await?;
        if op.resource_id != branch.id
            || branch.state != SandboxState::Running
            || branch.desired_state != DesiredState::Running
            || branch.id == source.source_sandbox_id
        {
            return Err(Error::Protocol(
                "fork did not produce an independent running sandbox",
            ));
        }
        Ok(branch)
    }

    /// Submit a memory copy. Retry only with the same request and key.
    pub async fn fork_memory(
        &self,
        id: Uuid,
        options: &ForkMemorySnapshot,
        key: &str,
    ) -> Result<SnapshotRestored> {
        if !options.acknowledge_private_state {
            return Err(Error::Protocol(
                "memory copies inherit private application state",
            ));
        }
        let value: SnapshotRestored = Self::json(
            self.send(
                Method::POST,
                &format!("v1/snapshots/{id}/fork"),
                Some(serde_json::json!(options)),
                Some(key),
            )
            .await?,
        )
        .await?;
        restoration(&value, Some(id), None)?;
        Ok(value)
    }
    /// Request a new sandbox restored from `id` using the specified target configuration.
    /// Follow its operation for the restoration outcome.
    pub async fn restore_snapshot(
        &self,
        id: Uuid,
        request: &RestoreSnapshot,
        key: &str,
    ) -> Result<SnapshotRestored> {
        let value: SnapshotRestored = Self::json(
            self.send(
                Method::POST,
                &format!("v1/snapshots/{id}/restore"),
                Some(
                    serde_json::to_value(request)
                        .map_err(|_| Error::Protocol("invalid restoration request"))?,
                ),
                Some(key),
            )
            .await?,
        )
        .await?;
        restoration(&value, Some(id), None)?;
        if value.sandbox.profile != request.target.profile
            || value.sandbox.image != request.target.image
            || value.sandbox.resources != request.target.resources
        {
            return Err(Error::Protocol(
                "restoration target differs from the requested image, profile or resources",
            ));
        }
        Ok(value)
    }
    /// Read the snapshot source, operation, and any restored execution records for a target sandbox.
    pub async fn snapshot_restoration(&self, target: Uuid) -> Result<SnapshotRestored> {
        let value: SnapshotRestored = self
            .get(&format!("v1/sandboxes/{target}/restoration"))
            .await?;
        restoration(&value, None, Some(target))?;
        Ok(value)
    }
    /// Request a snapshot of the source sandbox and return its record and capture operation.
    ///
    /// Retry an uncertain submission using the same request and key. Wait for the
    /// operation and inspect [`Client::snapshot`] before attempting restoration.
    pub async fn create_snapshot(
        &self,
        source: Uuid,
        request: &CreateSnapshot,
        key: &str,
    ) -> Result<SnapshotCreated> {
        let body = serde_json::to_value(request)
            .map_err(|_| Error::Protocol("invalid snapshot request"))?;
        let value: SnapshotCreated = Self::json(
            self.send(
                Method::POST,
                &format!("v1/sandboxes/{source}/snapshots"),
                Some(body),
                Some(key),
            )
            .await?,
        )
        .await?;
        record(&value.snapshot, None, Some(source), Some(request.kind))?;
        if value.operation.id.is_nil() || value.operation.resource_id != value.snapshot.id {
            return Err(Error::Protocol("snapshot operation identity mismatch"));
        }
        Ok(value)
    }
    /// Read one snapshot's lifecycle state and its manifest when available.
    pub async fn snapshot(&self, id: Uuid) -> Result<Snapshot> {
        let value: Snapshot = self.get(&format!("v1/snapshots/{id}")).await?;
        record(&value, Some(id), None, None)?;
        Ok(value)
    }
    /// Read snapshots in ID order, optionally filtered by source sandbox. `limit` must be 1 to 1000.
    pub async fn list_snapshots(
        &self,
        sandbox: Option<Uuid>,
        after: Option<Uuid>,
        limit: u32,
    ) -> Result<SnapshotPage> {
        if !(1..=1000).contains(&limit) {
            return Err(Error::Protocol(
                "snapshot page limit must be between 1 and 1000",
            ));
        }
        let mut path = format!("v1/snapshots?limit={limit}");
        if let Some(id) = sandbox {
            path.push_str(&format!("&sandbox_id={id}"));
        }
        if let Some(id) = after {
            path.push_str(&format!("&after={id}"));
        }
        let value: SnapshotPage = self.get(&path).await?;
        if value.items.len() > limit as usize {
            return Err(Error::Protocol("snapshot page exceeds requested limit"));
        }
        let mut cursor = after;
        for item in &value.items {
            record(item, None, sandbox, None)?;
            if cursor.is_some_and(|id| id >= item.id) {
                return Err(Error::Protocol("snapshot page cursor did not advance"));
            }
            cursor = Some(item.id);
        }
        if value.next_cursor.is_some()
            && (value.next_cursor != cursor || value.items.len() != limit as usize)
        {
            return Err(Error::Protocol(
                "snapshot continuation cursor differs from page",
            ));
        }
        Ok(value)
    }
    /// Request collection of this snapshot's stored resources and return its operation. The
    /// source sandbox has its own lifecycle.
    pub async fn delete_snapshot(&self, id: Uuid, key: &str) -> Result<Operation> {
        let value: Operation = Self::json(
            self.send(
                Method::DELETE,
                &format!("v1/snapshots/{id}"),
                None,
                Some(key),
            )
            .await?,
        )
        .await?;
        if value.id.is_nil() || value.resource_id != id {
            return Err(Error::Protocol(
                "snapshot deletion operation identity mismatch",
            ));
        }
        Ok(value)
    }
}

fn restoration(
    value: &SnapshotRestored,
    snapshot: Option<Uuid>,
    target: Option<Uuid>,
) -> Result<()> {
    if value.snapshot_id.is_nil()
        || value.sandbox.id.is_nil()
        || value.snapshot_id == value.sandbox.id
        || snapshot.is_some_and(|id| id != value.snapshot_id)
        || target.is_some_and(|id| id != value.sandbox.id)
        || value.operation.id.is_nil()
        || value.operation.resource_id != value.sandbox.id
        || value.executions.len() > 256
    {
        return Err(Error::Protocol(
            "restoration identity or target operation differs",
        ));
    }
    let mut previous = None;
    let mut ids = std::collections::BTreeSet::new();
    for binding in &value.executions {
        if binding.source_execution_id.is_nil()
            || binding.execution.id.is_nil()
            || binding.execution.id == binding.source_execution_id
            || binding.execution.id == value.sandbox.id
            || binding.execution.sandbox_id != value.sandbox.id
            || previous.is_some_and(|id| id >= binding.source_execution_id)
            || !ids.insert(binding.execution.id)
        {
            return Err(Error::Protocol("restoration execution binding differs"));
        }
        previous = Some(binding.source_execution_id);
    }
    Ok(())
}
