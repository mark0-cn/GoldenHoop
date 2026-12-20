use std::collections::BTreeSet;

use super::*;

impl Client {
    /// Submit a batch of sandboxes from a common template. Follow each member's creation
    /// operation to determine readiness.
    pub async fn create_batch(
        &self,
        request: &CreateSandboxBatch,
        key: &str,
    ) -> Result<SandboxBatch> {
        let response = self
            .send(
                Method::POST,
                if request.replicas > MAX_SANDBOX_BATCH_REPLICAS {
                    "v1/workbench/sandbox-batches"
                } else {
                    "v1/sandbox-batches"
                },
                Some(
                    serde_json::to_value(request)
                        .map_err(|_| Error::Protocol("invalid batch request"))?,
                ),
                Some(key),
            )
            .await?;
        let batch = check_batch(Self::json(response).await?, None, false)?;
        let template = &request.template;
        if batch.members.len() != request.replicas as usize
            || u64::try_from((batch.expires_at - batch.created_at).num_seconds()).ok()
                != Some(template.ttl_seconds)
            || batch.members.iter().any(|m| {
                m.sandbox.profile != template.profile
                    || m.sandbox.image != template.image
                    || m.sandbox.resources != template.resources
            })
        {
            return Err(Error::Protocol(
                "batch create response differs from its template",
            ));
        }
        Ok(batch)
    }

    /// Read a batch, including each member and its creation or termination operation.
    pub async fn batch(&self, id: Uuid) -> Result<SandboxBatch> {
        check_batch(
            self.get(&format!("v1/sandbox-batches/{id}")).await?,
            Some(id),
            false,
        )
    }

    /// Page through batches in ID order. Set `after` to the last page's `next_cursor`.
    pub async fn batches(&self, after: Option<Uuid>, limit: u32) -> Result<SandboxBatchPage> {
        let mut path = format!("v1/sandbox-batches?limit={limit}");
        if let Some(id) = after {
            path.push_str(&format!("&after={id}"));
        }
        let page: SandboxBatchPage = self.get(&path).await?;
        let mut last = after;
        if page.items.len() > limit as usize {
            return Err(Error::Protocol("batch page exceeds request"));
        }
        let mut items = Vec::with_capacity(page.items.len());
        for batch in page.items {
            let batch = check_batch(batch, None, false)?;
            if last.is_some_and(|id| batch.id <= id) {
                return Err(Error::Protocol("batch page changed cursor order"));
            }
            last = Some(batch.id);
            items.push(batch);
        }
        if page
            .next_cursor
            .is_some_and(|id| items.last().map(|batch| batch.id) != Some(id))
        {
            return Err(Error::Protocol("invalid next batch cursor"));
        }
        Ok(SandboxBatchPage {
            items,
            next_cursor: page.next_cursor,
        })
    }

    /// Request termination of all batch members. Inspect their operations and sandbox cleanup
    /// states to confirm collection.
    pub async fn terminate_batch(&self, id: Uuid, key: &str) -> Result<SandboxBatch> {
        let response = self
            .send(
                Method::DELETE,
                &format!("v1/sandbox-batches/{id}"),
                None,
                Some(key),
            )
            .await?;
        check_batch(Self::json(response).await?, Some(id), true)
    }
}

pub(super) fn check_batch(
    batch: SandboxBatch,
    id: Option<Uuid>,
    stopping: bool,
) -> Result<SandboxBatch> {
    if batch.id.is_nil()
        || id.is_some_and(|id| id != batch.id)
        || !(1..=MAX_WORKBENCH_BATCH as usize).contains(&batch.members.len())
        || batch.expires_at <= batch.created_at
        || (stopping && batch.termination_requested_at.is_none())
    {
        return Err(Error::Protocol(
            "invalid batch identity, member count or lifetime",
        ));
    }
    let mut sandboxes = BTreeSet::new();
    let mut operations = BTreeSet::new();
    for member in &batch.members {
        let sandbox = &member.sandbox;
        let create = &member.create_operation;
        if sandbox.id.is_nil()
            || !sandboxes.insert(sandbox.id)
            || sandbox.created_at != batch.created_at
            || sandbox.expires_at != batch.expires_at
            || create.id.is_nil()
            || create.resource_id != sandbox.id
            || !operations.insert(create.id)
            || batch.termination_requested_at.is_some() != member.termination_operation.is_some()
        {
            return Err(Error::Protocol("invalid batch member binding"));
        }
        if let Some(op) = &member.termination_operation
            && (op.id.is_nil()
                || op.resource_id != sandbox.id
                || !operations.insert(op.id)
                || sandbox.desired_state != DesiredState::Terminated
                || (op.state == OperationState::Succeeded
                    && sandbox.cleanup != CleanupState::Complete))
        {
            return Err(Error::Protocol("invalid batch termination observation"));
        }
    }
    Ok(batch)
}
