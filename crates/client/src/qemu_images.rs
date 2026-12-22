//! Administrator disk operations use the same verified client and TLS policy.
//! Image lifecycle calls are distinct from ordinary sandbox file uploads.
use super::*;
use goldenhoop_protocol::qemu::{Image, Import, PART, Phase};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn checked_image(v: Image, id: Uuid) -> Result<Image> {
    if id.is_nil()
        || v.id != id
        || v.image_version
            .as_deref()
            .is_some_and(|label| !qemu::valid_image_version(label))
        || v.received > v.spec.bytes
        || (v.received != v.spec.bytes && !v.received.is_multiple_of(PART as u64))
    {
        return Err(Error::Protocol("disk identity or offset mismatch"));
    }
    Ok(v)
}
impl Client {
    /// List pending imports and completed image versions. Administrator only.
    pub async fn qemu_images(&self) -> Result<Value> {
        self.get("v1/qemu/images").await
    }
    /// Inspect a specific import without creating resources.
    pub async fn qemu_image(&self, id: Uuid) -> Result<Image> {
        checked_image(self.get(&format!("v1/qemu/images/{id}")).await?, id)
    }
    /// Begin or reconcile the same import. No disk data is sent.
    pub async fn qemu_begin(&self, id: Uuid, spec: &Import) -> Result<Image> {
        self.qemu_begin_versioned(id, spec, None).await
    }
    /// Begin or resume an upload. Use the identical label and UUID for retries.
    pub async fn qemu_begin_versioned(
        &self,
        id: Uuid,
        spec: &Import,
        image_version: Option<&str>,
    ) -> Result<Image> {
        spec.validate(qemu::MAX_DISK)
            .map_err(|_| Error::Protocol("invalid disk specification"))?;
        let mut payload = json!(spec);
        if let Some(label) = image_version {
            if !qemu::valid_image_version(label) {
                return Err(Error::Protocol("invalid image version"));
            }
            payload["image_version"] = json!(label);
        }
        let r = self
            .send(
                Method::PUT,
                &format!("v1/qemu/images/{id}"),
                Some(payload),
                Some(&id.to_string()),
            )
            .await?;
        let item = checked_image(Self::json(r).await?, id)?;
        if item.spec != *spec || item.image_version.as_deref() != image_version {
            return Err(Error::Protocol("import description changed"));
        }
        Ok(item)
    }
    /// Record a missing release label once, without publishing or changing access.
    /// A retry must include the same digest and label.
    pub async fn qemu_label_version(&self, id: Uuid, sha: &str, label: &str) -> Result<Image> {
        if id.is_nil() || !qemu::digest(sha) || !qemu::valid_image_version(label) {
            return Err(Error::Protocol("invalid image identity, digest or version"));
        }
        let response = self
            .send(
                Method::PUT,
                &format!("v1/qemu/images/{id}/version"),
                Some(json!({"sha256":sha,"image_version":label})),
                None,
            )
            .await?;
        let item = checked_image(Self::json(response).await?, id)?;
        if item.sha256.as_deref() != Some(sha) || item.image_version.as_deref() != Some(label) {
            return Err(Error::Protocol("image version not confirmed"));
        }
        Ok(item)
    }
    /// Upload one bounded chunk, or verify a retry of an acknowledged offset.
    /// The caller must retain the original boundaries and request ID.
    pub async fn qemu_part(&self, id: Uuid, index: u64, bytes: &[u8]) -> Result<Image> {
        if id.is_nil()
            || bytes.is_empty()
            || bytes.len() > PART
            || index >= qemu::MAX_DISK / (PART as u64)
        {
            return Err(Error::Protocol("invalid disk chunk"));
        }
        let digest = format!("{:x}", Sha256::digest(bytes));
        let url = self.url(&format!("v1/qemu/images/{id}/parts/{index}"))?;
        let r = self
            .0
            .development
            .put(url)
            .timeout(Duration::from_secs(240))
            .header("content-type", "application/octet-stream")
            .header("x-content-sha256", digest)
            .body(bytes.to_vec())
            .send()
            .await
            .map_err(|_| Error::Transport)?;
        let item = checked_image(Self::json(Self::checked(r).await?).await?, id)?;
        if item.received < index * PART as u64 + bytes.len() as u64 {
            return Err(Error::Protocol("disk receipt incomplete"));
        }
        Ok(item)
    }
    /// Start the background verification. The response is not a publication.
    pub async fn qemu_verify(&self, id: Uuid) -> Result<Image> {
        checked_image(
            Self::json(
                self.send(
                    Method::POST,
                    &format!("v1/qemu/images/{id}/verify"),
                    Some(json!({})),
                    None,
                )
                .await?,
            )
            .await?,
            id,
        )
    }
    /// Confirm publication (or retirement) with the reviewed complete digest.
    pub async fn qemu_publish(&self, id: Uuid, sha: &str, retire: bool) -> Result<Image> {
        if !qemu::digest(sha) {
            return Err(Error::Protocol("confirm the complete digest"));
        }
        let op = if retire { "retire" } else { "publish" };
        let res = self
            .send(
                Method::POST,
                &format!("v1/qemu/images/{id}/{op}"),
                Some(json!({"sha256":sha})),
                None,
            )
            .await?;
        let item = checked_image(Self::json(res).await?, id)?;
        if item.sha256.as_deref() != Some(sha)
            || item.phase
                != if retire {
                    Phase::Retired
                } else {
                    Phase::Published
                }
        {
            return Err(Error::Protocol("image publication not confirmed"));
        }
        Ok(item)
    }
    /// Cancel an incomplete import, returning only after confirmed cleanup.
    pub async fn qemu_cancel(&self, id: Uuid) -> Result<()> {
        let r = self
            .send(Method::DELETE, &format!("v1/qemu/images/{id}"), None, None)
            .await?;
        if checked_image(Self::json(r).await?, id)?.phase != Phase::Cancelled {
            return Err(Error::Protocol("disk release unconfirmed"));
        }
        Ok(())
    }
    /// Launch exactly one published image, passing only the catalog version
    /// and the user's explicit choices. No other platform is substituted.
    pub async fn launch_qemu(
        &self,
        version: Uuid,
        mut request: LaunchSandbox,
        key: &str,
    ) -> Result<SandboxBinding> {
        let env = qemu::environment(version);
        if version.is_nil()
            || key.is_empty()
            || (!request.environment.is_empty() && request.environment != env)
            || request.persistence == SandboxPersistence::Memory && !request.desktop
        {
            return Err(Error::Protocol("invalid QEMU target"));
        }
        request.environment = env;
        self.launch_sandbox(&request, key).await
    }
}
