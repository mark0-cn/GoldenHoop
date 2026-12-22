//! Optional QEMU execution on the shared Kubernetes worker. Unconfigured
//! installations have no registry, credentials, workload access or demo disks.
mod capacity;
mod cluster;
mod copies;
pub use copies::{CopyAction, CopyOrder, CopyView};
pub mod desktop;
mod driver;
mod import;
mod layers;
pub use layers::{Reservation as WindowsReservation, Retain as WindowsRetention};
mod registry;
#[cfg(test)]
mod tests;
mod web;
mod windows;
mod wire;
pub use driver::Driver;
use goldenhoop_protocol::{ApiError, ErrorCode, qemu::*};
pub use registry::{BootDefaults, LaunchChoice, Registry};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use uuid::Uuid;
pub use web::{DNS as WEB_DNS_PORT, HTTP as WEB_HTTP_PORT, HTTPS as WEB_HTTPS_PORT};
pub use windows::WindowsProfile;

type Result<T> = std::result::Result<T, ApiError>;
fn invalid(msg: &str) -> ApiError {
    ApiError::new(ErrorCode::InvalidRequest, msg)
}
fn conflict(msg: &str) -> ApiError {
    ApiError::new(ErrorCode::Conflict, msg)
}
fn unavailable(msg: &str) -> ApiError {
    ApiError::new(ErrorCode::BackendUnavailable, msg)
}
fn io(_: std::io::Error) -> ApiError {
    unavailable("QEMU private storage unavailable")
}
fn missing() -> ApiError {
    ApiError::new(ErrorCode::NotFound, "QEMU image not found")
}
fn label(s: &str) -> bool {
    (1..=63).contains(&s.len())
        && !s.starts_with('-')
        && !s.ends_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    installation: Uuid,
    namespace: String,
    namespace_uid: Uuid,
    root: PathBuf,
    object_storage: Option<PathBuf>,
    api_server: String,
    ca: PathBuf,
    token_file: PathBuf,
    storage_class: String,
    upload_proxy: Option<String>,
    upload_ca: Option<PathBuf>,
    /// In-cluster CDI rotates its CA. Pin the specific public ConfigMap
    /// rather than trusting a caller-supplied host or a stale CA snapshot.
    upload_signer_uid: Option<Uuid>,
    upload_address: Option<std::net::IpAddr>,
    max_disk_gib: Option<u64>,
    max_upload_gib: Option<u64>,
    max_staging_gib: Option<u64>,
    // Opt in only when the staging area and CDI volumes share this filesystem.
    local_free_reserve_gib: Option<u64>,
    #[serde(default)]
    windows_optimizations: windows::Policy,
    #[serde(default)]
    clone_storage: bool,
    #[serde(skip)]
    copy_image: Option<String>,
    #[serde(skip)]
    web: Option<web::Provider>,
    #[serde(skip)]
    desktop: Option<desktop::Node>,
}
impl Config {
    fn upload_limit(&self) -> Option<u64> {
        // Keep the inherited upload cap on existing explicitly bounded providers.
        self.max_upload_gib.or_else(|| {
            self.max_disk_gib
                .zip(self.max_staging_gib)
                .map(|(d, s)| d.min(s))
        })
    }
    fn external_budget_mib(&self) -> u64 {
        self.max_staging_gib
            .max(self.max_disk_gib)
            .unwrap_or_default()
            * 1024
    }
    fn validate(&self, installation: Uuid) -> Result<()> {
        let endpoint = |s: &str| {
            reqwest::Url::parse(s).is_ok_and(|u| {
                u.scheme() == "https"
                    && u.host_str().is_some()
                    && u.username().is_empty()
                    && u.password().is_none()
                    && u.query().is_none()
                    && u.fragment().is_none()
                    && u.path() == "/"
                    && !s.ends_with('/')
            })
        };
        let valid_proxy = match (&self.upload_proxy, &self.upload_ca, self.upload_signer_uid) {
            (None, None, None) => self.upload_address.is_none(),
            (Some(url), Some(path), None) => endpoint(url) && path.is_absolute(),
            (Some(url), None, Some(id)) => url == "https://cdi-uploadproxy.cdi.svc" && !id.is_nil(),
            _ => false,
        };
        if self.installation != installation
            || installation.is_nil()
            || self.namespace_uid.is_nil()
            || !self.root.is_absolute()
            || !self.ca.is_absolute()
            || !self.token_file.is_absolute()
            || !label(&self.namespace)
            || matches!(
                self.namespace.as_str(),
                "default" | "kube-system" | "kube-public" | "kube-node-lease"
            )
            || !label(&self.storage_class)
            || !endpoint(&self.api_server)
            // Only a shared filesystem has a measurable budget. For external
            // storage retain explicit bounds instead of guessing free space.
            || (self.local_free_reserve_gib.is_none()
                && (self.max_disk_gib.is_none() || self.max_staging_gib.is_none()))
            || [self.max_disk_gib,self.max_staging_gib,self.max_upload_gib]
                .into_iter().flatten().any(|n| !(1..=MAX_DISK / GIB).contains(&n))
            || self.upload_limit().zip(self.max_staging_gib).is_some_and(|(u,s)|u>s)
            || self
                .local_free_reserve_gib
                .is_some_and(|g| !(1..=MAX_DISK / GIB).contains(&g))
            || self
                .copy_image
                .as_deref()
                .is_some_and(|s| !copies::pinned(s))
            || !valid_proxy
        {
            return Err(invalid(
                "Invalid QEMU provider configuration or installation identity",
            ));
        }
        Ok(())
    }
}
fn private_file(path: &Path, secret: bool) -> Result<Vec<u8>> {
    let meta = path.symlink_metadata().map_err(io)?;
    if !path.is_absolute() || !meta.is_file() || meta.len() > 1024 * 1024 {
        return Err(invalid("Expected regular private configuration file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & if secret { 0o077 } else { 0o022 } != 0 {
            return Err(invalid("Unsafe permissions on QEMU configuration"));
        }
    }
    #[cfg(not(unix))]
    let _ = secret;
    std::fs::read(path).map_err(io)
}
#[derive(Clone)]
struct Cluster {
    config: Arc<Config>,
    client: reqwest::Client,
    upload: Option<reqwest::Client>,
}
impl Cluster {
    fn new(c: Config) -> Result<Self> {
        let client = Self::tls(&c, &private_file(&c.ca, false)?, false)?;
        let upload = c
            .upload_ca
            .as_deref()
            .map(|path| Self::tls(&c, &private_file(path, false)?, true))
            .transpose()?;
        Ok(Self {
            config: Arc::new(c),
            client,
            upload,
        })
    }
    fn tls(c: &Config, pem: &[u8], upload: bool) -> Result<reqwest::Client> {
        let certs = reqwest::Certificate::from_pem_bundle(pem)
            .map_err(|_| invalid("Invalid QEMU provider CA"))?;
        if certs.is_empty() {
            return Err(invalid("Missing provider certificates"));
        }
        let mut builder = reqwest::Client::builder();
        if upload && let (Some(ip), Some(url)) = (c.upload_address, c.upload_proxy.as_ref()) {
            let endpoint = reqwest::Url::parse(url).map_err(|_| invalid("Invalid upload proxy"))?;
            let host = endpoint
                .domain()
                .ok_or_else(|| invalid("A CDI TLS hostname is required for an address override"))?;
            builder = builder.resolve(
                host,
                std::net::SocketAddr::new(ip, endpoint.port_or_known_default().unwrap_or(443)),
            );
        }
        builder
            .no_proxy()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(8))
            .tls_certs_only(certs)
            .http1_only()
            .build()
            .map_err(|_| unavailable("Cannot initialize QEMU HTTPS client"))
    }
    fn signer_bundle(cm: &Value, id: Uuid) -> Result<&[u8]> {
        let meta = &cm["metadata"];
        if cluster::uid(cm)? != id
            || meta["namespace"] != "cdi"
            || meta["name"] != "cdi-uploadproxy-signer-bundle"
            || !meta["deletionTimestamp"].is_null()
        {
            return Err(conflict("CDI upload signer identity changed"));
        }
        cm["data"]["ca-bundle.crt"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 1024 * 1024)
            .map(str::as_bytes)
            .ok_or_else(|| unavailable("CDI public signing certificates unavailable"))
    }
    async fn upload_client(&self) -> Result<reqwest::Client> {
        if let Some(id) = self.config.upload_signer_uid {
            let cm = self
                .send(
                    reqwest::Method::GET,
                    "/api/v1/namespaces/cdi/configmaps/cdi-uploadproxy-signer-bundle",
                    None,
                )
                .await?
                .ok_or_else(|| unavailable("CDI signer ConfigMap is missing"))?;
            return Self::tls(&self.config, Self::signer_bundle(&cm, id)?, true);
        }
        self.upload
            .clone()
            .ok_or_else(|| unavailable("CDI upload proxy not configured"))
    }
}
