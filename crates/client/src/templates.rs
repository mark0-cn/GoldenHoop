use super::*;

fn identity(id: Uuid) -> Result<()> {
    if id.is_nil() {
        return Err(Error::Protocol("template identity is nil"));
    }
    Ok(())
}
fn catalog(value: &Template, expected: Option<Uuid>) -> Result<()> {
    identity(value.id)?;
    identity(value.create_operation)?;
    if expected.is_some_and(|id| id != value.id)
        || value.name.is_empty()
        || value.name.trim() != value.name
        || value.name.len() > 256
        || value.name.chars().any(char::is_control)
        || value.current_version.is_some_and(|id| id.is_nil())
        || value.retire_operation.is_some_and(|id| id.is_nil())
        || (value.state == TemplateState::Active) != value.retire_operation.is_none()
        || value.state != TemplateState::Active && value.current_version.is_some()
    {
        return Err(Error::Protocol(
            "template identity or retirement evidence differs",
        ));
    }
    Ok(())
}
fn version(value: &TemplateVersion, parent: Uuid, expected: Option<Uuid>) -> Result<()> {
    identity(value.id)?;
    identity(value.snapshot_id)?;
    identity(value.publication_operation)?;
    if value.template_id != parent
        || expected.is_some_and(|id| id != value.id)
        || value.version_sha256.len() != 64
        || !value
            .version_sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || value.definition.defaults.profile.is_empty()
        || value.definition.defaults.image.is_empty()
        || value
            .expected_current
            .is_some_and(|id| id.is_nil() || id == value.id)
        || value.retire_operation.is_some_and(|id| id.is_nil())
        || matches!(
            value.state,
            TemplateVersionState::Retiring | TemplateVersionState::Closed
        ) != value.retire_operation.is_some()
        || value.state == TemplateVersionState::Ready && value.error.is_some()
    {
        return Err(Error::Protocol(
            "template version identity or closure evidence differs",
        ));
    }
    Ok(())
}
fn operation(value: &Operation, resource: Uuid, expected: Option<Uuid>) -> Result<()> {
    identity(value.id)?;
    if value.resource_id != resource
        || expected.is_some_and(|id| id != value.id)
        || value.state.is_terminal() != value.finished_at.is_some()
    {
        return Err(Error::Protocol(
            "template operation differs from original resource",
        ));
    }
    Ok(())
}
fn page_path(base: String, after: Option<Uuid>, limit: u32) -> Result<String> {
    if !(1..=1000).contains(&limit) {
        return Err(Error::Protocol("template page limit must be 1..1000"));
    }
    let mut path = format!("{base}?limit={limit}");
    if let Some(id) = after {
        identity(id)?;
        path.push_str(&format!("&after={id}"));
    }
    Ok(path)
}
fn page(
    ids: impl Iterator<Item = Uuid>,
    after: Option<Uuid>,
    next: Option<Uuid>,
    limit: u32,
) -> Result<()> {
    let mut cursor = after;
    let mut count = 0;
    for id in ids {
        if cursor.is_some_and(|previous| id <= previous) || count >= limit {
            return Err(Error::Protocol(
                "template page did not advance within limit",
            ));
        }
        cursor = Some(id);
        count += 1;
    }
    if next.is_some() && (next != cursor || count != limit) {
        return Err(Error::Protocol("template continuation differs from page"));
    }
    Ok(())
}
impl Client {
    /// Request a sandbox from the exact published version in `request`. Follow the returned
    /// operation and any startup execution.
    pub async fn allocate_template_version(
        &self,
        template: Uuid,
        request: &AllocateTemplateVersion,
        key: &str,
    ) -> Result<TemplateAllocation> {
        identity(template)?;
        identity(request.version_id)?;
        let value: TemplateAllocation = Self::json(
            self.send(
                Method::POST,
                &format!("v1/templates/{template}/allocations"),
                Some(
                    serde_json::to_value(request)
                        .map_err(|_| Error::Protocol("invalid allocation request"))?,
                ),
                Some(key),
            )
            .await?,
        )
        .await?;
        allocation(&value, Some(template), Some(request.version_id), None)?;
        Ok(value)
    }

    /// Look up the template version, recorded digest, operation, and startup execution for a
    /// target sandbox.
    pub async fn template_allocation(&self, target: Uuid) -> Result<TemplateAllocation> {
        identity(target)?;
        let value: TemplateAllocation = self
            .get(&format!("v1/sandboxes/{target}/template-allocation"))
            .await?;
        allocation(&value, None, None, Some(target))?;
        Ok(value)
    }

    /// Create a named catalog entry. Use [`Client::publish_template_version`] to attach a
    /// snapshot-backed version.
    pub async fn create_template(
        &self,
        request: &CreateTemplate,
        key: &str,
    ) -> Result<TemplateCreated> {
        let value: TemplateCreated = Self::json(
            self.send(
                Method::POST,
                "v1/templates",
                Some(
                    serde_json::to_value(request)
                        .map_err(|_| Error::Protocol("invalid template request"))?,
                ),
                Some(key),
            )
            .await?,
        )
        .await?;
        catalog(&value.template, None)?;
        operation(
            &value.operation,
            value.template.id,
            Some(value.template.create_operation),
        )?;
        if value.template.name != request.name.trim() {
            return Err(Error::Protocol("template name differs from request"));
        }
        Ok(value)
    }
    /// Read the catalog entry for one template, including the current version ID when available.
    pub async fn template(&self, id: Uuid) -> Result<Template> {
        identity(id)?;
        let value: Template = self.get(&format!("v1/templates/{id}")).await?;
        catalog(&value, Some(id))?;
        Ok(value)
    }
    /// Read a page of templates in ID order. Use `limit` from 1 to 1000 and continue with the
    /// returned cursor.
    pub async fn list_templates(&self, after: Option<Uuid>, limit: u32) -> Result<TemplatePage> {
        let value: TemplatePage = self
            .get(&page_path("v1/templates".into(), after, limit)?)
            .await?;
        for item in &value.items {
            catalog(item, None)?;
        }
        page(
            value.items.iter().map(|v| v.id),
            after,
            value.next_cursor,
            limit,
        )?;
        Ok(value)
    }
    /// Submit a frozen template definition and snapshot as a new version.
    ///
    /// Set the expected current version in the request to guard concurrent updates.
    /// Check the returned operation and version's state before allocating sandboxes.
    pub async fn publish_template_version(
        &self,
        id: Uuid,
        request: &PublishTemplateVersion,
        key: &str,
    ) -> Result<TemplateVersionCreated> {
        identity(id)?;
        identity(request.snapshot_id)?;
        let value: TemplateVersionCreated = Self::json(
            self.send(
                Method::POST,
                &format!("v1/templates/{id}/versions"),
                Some(
                    serde_json::to_value(request)
                        .map_err(|_| Error::Protocol("invalid template publication"))?,
                ),
                Some(key),
            )
            .await?,
        )
        .await?;
        version(&value.version, id, None)?;
        operation(
            &value.operation,
            value.version.id,
            Some(value.version.publication_operation),
        )?;
        if value.version.snapshot_id != request.snapshot_id
            || value.version.expected_current != request.expected_current
            || serde_json::to_value(&value.version.definition)
                .map_err(|_| Error::Protocol("invalid template definition"))?
                != serde_json::to_value(&request.definition)
                    .map_err(|_| Error::Protocol("invalid template definition"))?
        {
            return Err(Error::Protocol(
                "template publication differs from frozen request",
            ));
        }
        Ok(value)
    }
    /// Read one version of the specified template, including its pinned snapshot, defaults, and
    /// publication state.
    pub async fn template_version(&self, id: Uuid, version_id: Uuid) -> Result<TemplateVersion> {
        identity(id)?;
        identity(version_id)?;
        let value: TemplateVersion = self
            .get(&format!("v1/templates/{id}/versions/{version_id}"))
            .await?;
        version(&value, id, Some(version_id))?;
        Ok(value)
    }
    /// Read a template's versions in ID order. Use `limit` from 1 to 1000 and pass the returned
    /// cursor to continue.
    pub async fn list_template_versions(
        &self,
        id: Uuid,
        after: Option<Uuid>,
        limit: u32,
    ) -> Result<TemplateVersionPage> {
        identity(id)?;
        let value: TemplateVersionPage = self
            .get(&page_path(
                format!("v1/templates/{id}/versions"),
                after,
                limit,
            )?)
            .await?;
        for item in &value.items {
            version(item, id, None)?;
        }
        page(
            value.items.iter().map(|v| v.id),
            after,
            value.next_cursor,
            limit,
        )?;
        Ok(value)
    }
    /// Request retirement of a template catalog entry and return the operation to follow.
    pub async fn retire_template(&self, id: Uuid, key: &str) -> Result<Operation> {
        identity(id)?;
        let value: Operation = Self::json(
            self.send(
                Method::DELETE,
                &format!("v1/templates/{id}"),
                None,
                Some(key),
            )
            .await?,
        )
        .await?;
        operation(&value, id, None)?;
        Ok(value)
    }
    /// Clear the current-version pointer if it names this version and request retirement.
    /// Follow the operation to confirm collection.
    pub async fn retire_template_version(
        &self,
        id: Uuid,
        version_id: Uuid,
        key: &str,
    ) -> Result<Operation> {
        identity(id)?;
        identity(version_id)?;
        let value: Operation = Self::json(
            self.send(
                Method::DELETE,
                &format!("v1/templates/{id}/versions/{version_id}"),
                None,
                Some(key),
            )
            .await?,
        )
        .await?;
        operation(&value, version_id, None)?;
        Ok(value)
    }
}

fn allocation(
    value: &TemplateAllocation,
    template: Option<Uuid>,
    version: Option<Uuid>,
    target: Option<Uuid>,
) -> Result<()> {
    identity(value.template_id)?;
    identity(value.version_id)?;
    identity(value.sandbox.id)?;
    operation(&value.operation, value.sandbox.id, None)?;
    if template.is_some_and(|id| id != value.template_id)
        || version.is_some_and(|id| id != value.version_id)
        || target.is_some_and(|id| id != value.sandbox.id)
        || value.version_sha256.len() != 64
        || !value
            .version_sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || value.sandbox.profile.is_empty()
        || value.sandbox.image.is_empty()
    {
        return Err(Error::Protocol(
            "template allocation differs from its original version or target",
        ));
    }
    if let Some(startup) = &value.startup {
        identity(startup.id)?;
        if startup.id == value.sandbox.id
            || startup.sandbox_id != value.sandbox.id
            || startup.state.is_terminal() != startup.finished_at.is_some()
            || startup.state.is_terminal() && startup.cleanup != CleanupState::Complete
            || startup.state == ExecutionState::Succeeded
                && (startup.exit_code != Some(0) || startup.started_at.is_none())
            || startup.state == ExecutionState::Running
                && (startup.started_at.is_none()
                    || startup.exit_code.is_some()
                    || startup.cleanup != CleanupState::Pending)
        {
            return Err(Error::Protocol(
                "template startup identity or execution evidence differs",
            ));
        }
    }
    Ok(())
}
