//! Read or change one installation's admission limits.
use super::*;

/// Read-only totals across installations do not have a shared editable revision.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum QuotaReport {
    Installation(InstallationQuotaStatus),
    Aggregate {
        aggregate: bool,
        limits: AggregateLimits,
        used: QuotaResources,
        available: QuotaResources,
    },
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AggregateLimits {
    pub max_sandboxes: u64,
    pub cpu_cores: u64,
    pub memory_gib: u64,
    pub max_pids: u64,
}

impl Client {
    /// Return typed aggregate or editable installation quota, according to the endpoint.
    pub async fn quota_report(&self) -> Result<QuotaReport> {
        match self.get("v1/quota").await? {
            QuotaReport::Aggregate {
                aggregate: false, ..
            } => Err(Error::Protocol("invalid aggregate quota")),
            report => Ok(report),
        }
    }
    /// Read the installation budget using an installation-wide read credential.
    pub async fn installation_quota(&self) -> Result<InstallationQuotaStatus> {
        match self.quota_report().await? {
            QuotaReport::Installation(q) => Ok(q),
            QuotaReport::Aggregate { .. } => Err(Error::Protocol(
                "unified quota is read-only, use quota_report",
            )),
        }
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
