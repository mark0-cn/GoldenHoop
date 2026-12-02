use super::*;

impl Client {
    /// Issue an API credential with the requested scope and return its token once.
    ///
    /// Store the token on success. This non-idempotent request is sent once; if the
    /// response is lost, check the audit log before issuing another credential.
    pub async fn issue_api_key(&self, spec: &CreateApiKey) -> Result<ApiKeyIssued> {
        Self::json(
            self.send(
                Method::POST,
                "v1/api-keys",
                Some(
                    serde_json::to_value(spec)
                        .map_err(|_| Error::Protocol("invalid key request"))?,
                ),
                None,
            )
            .await?,
        )
        .await
    }
    /// Read an API key's metadata by ID. The original token is available only on issuance.
    pub async fn api_key(&self, id: Uuid) -> Result<ApiKey> {
        Self::json(
            self.send(Method::GET, &format!("v1/api-keys/{id}"), None, None)
                .await?,
        )
        .await
    }
    /// Revoke an API credential by ID and return its updated metadata.
    pub async fn revoke_api_key(&self, id: Uuid) -> Result<ApiKey> {
        Self::json(
            self.send(Method::DELETE, &format!("v1/api-keys/{id}"), None, None)
                .await?,
        )
        .await
    }
    /// Fetch audit records after `after` (zero for the first page). Use
    /// [`Client::audit_through`] to keep later pages within one watermark.
    pub async fn audit(&self, after: u64, limit: u32) -> Result<AuditPage> {
        Self::json(
            self.send(
                Method::GET,
                &format!("v1/audit?after={after}&limit={limit}"),
                None,
                None,
            )
            .await?,
        )
        .await
    }
    /// Read audit records in the interval `(after, through]`. Reuse
    /// [`AuditPage::through_sequence`] from the first page so later writes leave the export
    /// boundary unchanged.
    pub async fn audit_through(&self, after: u64, limit: u32, through: u64) -> Result<AuditPage> {
        Self::json(
            self.send(
                Method::GET,
                &format!("v1/audit?after={after}&limit={limit}&through={through}"),
                None,
                None,
            )
            .await?,
        )
        .await
    }
}
