use super::*;

const PATH: &str = "v1/sandbox-pools";

impl Client {
    /// Create a pool that maintains idle sandboxes from a common template. Check
    /// [`SandboxPool::ready`] for available members.
    pub async fn create_pool(&self, request: &CreateSandboxPool, key: &str) -> Result<SandboxPool> {
        let encode =
            |spec| serde_json::to_value(spec).map_err(|_| Error::Protocol("invalid pool template"));
        let submitted = encode(request)?;
        let response = self
            .send(
                Method::POST,
                if request.idle_replicas > MAX_SANDBOX_POOL_IDLE {
                    "v1/workbench/sandbox-pools"
                } else {
                    PATH
                },
                Some(submitted.clone()),
                Some(key),
            )
            .await?;
        let pool = check_pool(Self::json(response).await?, None, false)?;
        if encode(&pool.spec)? != submitted {
            return Err(Error::Protocol(
                "pool response differs from submitted template",
            ));
        }
        Ok(pool)
    }

    /// Read a pool's current count of ready, starting, and collecting members.
    pub async fn pool(&self, id: Uuid) -> Result<SandboxPool> {
        check_pool(self.get(&format!("{PATH}/{id}")).await?, Some(id), false)
    }

    /// Page through sandbox pools in ID order. Continue with the returned `next_cursor`.
    pub async fn pools(&self, after: Option<Uuid>, limit: u32) -> Result<SandboxPoolPage> {
        let mut path = format!("{PATH}?limit={limit}");
        if let Some(after) = after {
            path.push_str(&format!("&after={after}"));
        }
        let page: SandboxPoolPage = self.get(&path).await?;
        if page.items.len() > limit as usize {
            return Err(Error::Protocol("pool page exceeds request"));
        }
        let mut last = after;
        let mut items = Vec::with_capacity(page.items.len());
        for pool in page.items {
            let pool = check_pool(pool, None, false)?;
            if last.is_some_and(|id| pool.id <= id) {
                return Err(Error::Protocol("pool page changed cursor order"));
            }
            last = Some(pool.id);
            items.push(pool);
        }
        if page
            .next_cursor
            .is_some_and(|id| items.last().map(|pool| pool.id) != Some(id))
        {
            return Err(Error::Protocol("invalid next pool cursor"));
        }
        Ok(SandboxPoolPage {
            items,
            next_cursor: page.next_cursor,
        })
    }

    /// Claim an idle sandbox. Replaying `key` returns the original allocation; query
    /// [`Client::sandbox`] for its current state.
    pub async fn claim_pool(&self, id: Uuid, key: &str) -> Result<SandboxPoolClaim> {
        let response = self
            .send(
                Method::POST,
                &format!("{PATH}/{id}/claims"),
                None,
                Some(key),
            )
            .await?;
        let claim: SandboxPoolClaim = Self::json(response).await?;
        let sandbox = &claim.allocation.sandbox;
        let operation = &claim.allocation.operation;
        if claim.pool_id != id
            || sandbox.id.is_nil()
            || operation.id.is_nil()
            || operation.resource_id != sandbox.id
            || operation.state != OperationState::Succeeded
            || claim.claimed_at < sandbox.created_at
            || claim.claimed_at >= sandbox.expires_at
        {
            return Err(Error::Protocol("invalid original pool claim"));
        }
        Ok(claim)
    }

    /// Stop new claims and request collection of the pool's unclaimed sandboxes. Claimed
    /// sandboxes belong to their callers.
    pub async fn retire_pool(&self, id: Uuid, key: &str) -> Result<SandboxPool> {
        let reply = self
            .send(Method::DELETE, &format!("{PATH}/{id}"), None, Some(key))
            .await?;
        check_pool(Self::json(reply).await?, Some(id), true)
    }
}

pub(super) fn check_pool(
    pool: SandboxPool,
    expected: Option<Uuid>,
    retiring: bool,
) -> Result<SandboxPool> {
    if pool.id.is_nil()
        || expected.is_some_and(|id| pool.id != id)
        || !(1..=MAX_WORKBENCH_IDLE).contains(&pool.spec.idle_replicas)
        || u64::from(pool.ready) + u64::from(pool.starting) + u64::from(pool.collecting)
            > u64::from(pool.spec.idle_replicas)
        || (retiring && pool.retired_at.is_none())
        || pool
            .retired_at
            .is_some_and(|at| at < pool.created_at || pool.ready != 0)
    {
        return Err(Error::Protocol(
            "invalid pool identity, lifecycle or counts",
        ));
    }
    Ok(pool)
}
