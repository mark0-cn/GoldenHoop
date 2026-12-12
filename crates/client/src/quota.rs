//! Read or change one installation's admission limits.
use super::*;

impl Client {
    /// Read the installation budget using an installation-wide read credential.
    pub async fn installation_quota(&self) -> Result<InstallationQuotaStatus> {
        self.get("v1/quota").await
    }

    /// Apply an administrator edit to the revision previously read. After a
    /// transport failure resend the same update or read back the current policy.
    pub async fn update_installation_quota(
        &self,
        update: &UpdateInstallationQuota,
    ) -> Result<InstallationQuotaStatus> {
        let body = serde_json::to_value(update)
            .map_err(|_| Error::Protocol("invalid installation quota"))?;
        Self::json(self.send(Method::PUT, "v1/quota", Some(body), None).await?).await
    }
}
