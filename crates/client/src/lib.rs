//! Create and manage GoldenHoop sandboxes from an async Rust application.
//!
//! # Run your first command
//!
//! Use the API endpoint and bearer token from a running installation. The
//! example assumes its `local-runc-dev` profile is available and uses that
//! profile for a trusted local command. For another installation, use
//! [`Client::profiles`] to find an available profile and choose an image it supports.
//! Enable Tokio's `macros` and `rt` features to use the entry point below.
//!
//! ```no_run
//! use goldenhoop_client::{Client, CommandSpec, CreateSandbox, ExecutionState};
//! use std::{env, error::Error};
//!
//! #[tokio::main(flavor = "current_thread")]
//! async fn main() -> Result<(), Box<dyn Error>> {
//!     let endpoint = env::var("GOLDENHOOP_ENDPOINT")?;
//!     let token = env::var("GOLDENHOOP_API_TOKEN")?;
//!     let client = Client::new(&endpoint, &token)?;
//!     let mut spec = CreateSandbox::new("local-runc-dev", "debian:bookworm-slim");
//!     spec.ttl_seconds = 300;
//!     let mut lease = client.lease(&spec).await?;
//!     let id = lease.id();
//!
//!     let work: Result<(), Box<dyn Error>> = async {
//!         let message: &[u8] = b"Hello from GoldenHoop\n";
//!         client.write_file(id, "hello.txt", message).await?;
//!         let command = CommandSpec::new(["/bin/cat", "/workspace/hello.txt"]);
//!         let output = client.run(id, &command).await?;
//!         if output.execution.state != ExecutionState::Succeeded {
//!             let stderr = String::from_utf8_lossy(&output.stderr);
//!             return Err(format!("Command {:?}: {stderr}", output.execution.state).into());
//!         }
//!         if output.stdout != message || client.read_file(id, "hello.txt", 1024).await? != message {
//!             return Err("Command output or workspace file differs from the message".into());
//!         }
//!         print!("{}", std::str::from_utf8(&output.stdout)?);
//!         Ok(())
//!     }
//!     .await;
//!
//!     // Confirm collection even when the file operation or command failed.
//!     lease.close().await.map_err(|e| format!("Cleanup unconfirmed for {id}: {e}"))?;
//!     work
//! }
//! ```
//!
//! # Choose an API
//!
//! - [Run a command](Client::run) for collected stdout and stderr, or
//!   [start it](Client::start) and [stream events](Client::events) from a cursor.
//! - [Open an interactive session](Client::create_session) for stdin or a terminal.
//!   [Create a code context](Client::create_code_context) to reuse interpreter state.
//! - [Capture an artifact](Client::capture_artifact) to retain output after
//!   sandbox termination. [Download it](Client::artifact_bytes) to check its integrity.
//!
//! # Retries and cleanup
//!
//! Methods that accept a `key` take an idempotency key of 1 to 128 visible ASCII
//! bytes. Generate a fresh key per logical operation. To recover after losing a
//! response, repeat the **same request with the same key**. Convenience methods
//! such as [`Client::run`] return their generated key in [`Error::UncertainRequest`]
//! when submission is uncertain. After acceptance, an observation error carries
//! the resource ID. Query that resource to find out what happened.
//!
//! An observation timeout stops the local wait. Call [`Client::cancel`] to
//! request cancellation of an execution. A command's completed cleanup concerns
//! that execution. Call [`SandboxLease::close`] to confirm cleanup of the sandbox.
mod artifacts;
mod batches;
mod contexts;
mod credentials;
mod desktop;
mod discovery;
mod events;
pub use discovery::EnvironmentOptions;
mod files;
mod isolated;
mod pools;
mod quota;
pub use quota::{AggregateLimits, QuotaReport};
mod security;
pub use credentials::CredentialCa;
pub use desktop::{Browser, Desktop, DesktopOptions, DesktopSize, DesktopViewerLink};
pub use goldenhoop_credentials::{
    BindingSpec, CredentialBinding, CredentialState, Injection, Scheme, Secret, SecretSource,
    SubstituteAt, Substitution, WriteCredential,
};
mod agent_access;
mod development;
mod jobs;
mod qemu_images;
mod workbench;
mod workflow_client;
pub use agent_access::AgentConnection;
pub use development::DevSession;
mod sessions;
mod snapshots;
mod templates;
pub use contexts::{CodeContextEventStream, CodeRunOutput};
pub use events::{EventStream, RunOutput};
pub use sessions::SessionSocket;

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::StreamExt;
pub use goldenhoop_protocol::*;
use reqwest::{
    Method, Url,
    header::{AUTHORIZATION, HeaderMap, HeaderValue},
};
use serde::de::DeserializeOwned;
use uuid::Uuid;

pub type Result<T> = std::result::Result<T, Error>;

/// Build a local gVisor request for an operator-prepared catalog image.
/// Use Desktop::create for the installation's native desktop template.
pub fn environment(name: &str) -> Result<CreateSandbox> {
    if !matches!(
        name,
        "python"
            | "nodejs"
            | "rust"
            | "browser"
            | "office"
            | "ai-coding"
            | "data-analysis"
            | "vscode"
    ) {
        return Err(Error::Protocol("unknown Docker catalog template"));
    }
    Ok(CreateSandbox::new(
        "local-gvisor",
        format!("goldenhoop-env/{name}:1"),
    ))
}
/// Failures reported by the service or while sending, validating, or observing a request.
#[derive(Debug)]
pub enum Error {
    /// A structured API error. Inspect its [`ErrorCode`] when choosing how to recover.
    Api(ApiError),
    /// The client could not exchange a complete response. A modifying request may have reached
    /// the server.
    Transport,
    /// Invalid client input or a response that disagrees with the API contract.
    Protocol(&'static str),
    /// The local observation deadline expired for this resource or operation ID. Query it again
    /// to continue waiting.
    Timeout(Uuid),
    /// Submission may have succeeded. Retry the identical request using the enclosed idempotency key.
    UncertainRequest(String),
    /// An accepted command could not be observed to completion. Look it up with
    /// [`Client::execution`].
    Observation(Uuid, Box<Error>),
    /// An accepted code run could not be observed to completion. Look it up with
    /// [`Client::code_run`].
    CodeObservation(Uuid, Box<Error>),
    /// An accepted artifact request could not be confirmed. Inspect this ID with
    /// [`Client::artifact`].
    Artifact(Uuid, Box<Error>),
    /// A borrowed sandbox could not be observed. Continue polling by operation ID.
    SandboxObservation {
        sandbox: Uuid,
        operation: Uuid,
        key: String,
        cause: Box<Error>,
    },
    /// A session control could not be confirmed. Use the session ID and sequence to [check the
    /// receipt](Client::session_control_status) before replaying identical content.
    SessionControl(Uuid, u64, Box<Error>),
    /// Sandbox setup failed and its cleanup could not be confirmed. Carries the sandbox ID,
    /// setup error, and cleanup error, in that order.
    Cleanup(Uuid, Box<Error>, Box<Error>),
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Api(error) => write!(f, "{error}"),
            Self::Transport => write!(f, "API transport is unavailable"),
            Self::Protocol(message) => write!(f, "invalid API response: {message}"),
            Self::Timeout(id) => write!(
                f,
                "wait deadline exceeded for {id}; operation was not cancelled"
            ),
            Self::UncertainRequest(key) => write!(
                f,
                "request outcome is unknown; retry the same request with idempotency key {key}"
            ),
            Self::Observation(id, error) => write!(f, "execution {id} observation failed: {error}"),
            Self::CodeObservation(id, error) => {
                write!(f, "code run {id} observation failed: {error}")
            }
            Self::Artifact(id, error) => write!(f, "artifact {id} operation failed: {error}"),
            Self::SandboxObservation {
                sandbox,
                operation,
                cause,
                ..
            } => write!(
                f,
                "sandbox {sandbox} operation {operation} observation failed: {cause}"
            ),
            Self::SessionControl(id, sequence, error) => write!(
                f,
                "session {id} control {sequence} could not be confirmed: {error}; replay only the same sequence and content"
            ),
            Self::Cleanup(id, original, error) => write!(
                f,
                "sandbox {id} cleanup is unconfirmed after {original}: {error}"
            ),
        }
    }
}
impl std::error::Error for Error {}

fn fresh_admission(response: &reqwest::Response) -> Result<bool> {
    match response
        .headers()
        .get("x-goldenhoop-admission")
        .map(|v| v.as_bytes())
    {
        Some(b"new") => Ok(true),
        Some(b"replay") | None => Ok(false),
        _ => Err(Error::Protocol("invalid sandbox admission header")),
    }
}

struct Inner {
    development: reqwest::Client,
    http: reqwest::Client,
    base: Url,
    authorization: HeaderValue,
}
/// An authenticated async connection to one GoldenHoop installation.
///
/// Clones share an HTTP connection pool. Start with [`Client::lease`] for a running sandbox
/// with explicit cleanup, or [`Client::create`] to manage the creation operation yourself.
#[derive(Clone)]
pub struct Client(Arc<Inner>);

/// The API's current observation of its worker registration.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct InstallationHealth {
    pub version: String,
    pub installation_id: Uuid,
    /// Whether the API currently sees a ready worker. Use [`Client::profiles`] for availability
    /// of a particular runtime.
    pub worker_ready: bool,
}

impl Client {
    /// Build a client for an installation's base URL and bearer token.
    ///
    /// Remote endpoints require HTTPS. Loopback addresses and `localhost` also
    /// accept HTTP. The client preserves a base path, disables HTTP redirects
    /// and proxies, and defers the first network request until an API call.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Protocol`] for an invalid URL, embedded credentials,
    /// query or fragment, or a token outside 32 to 512 visible ASCII bytes.
    /// Returns [`Error::Transport`] if the HTTP client cannot be initialized.
    pub fn new(base: &str, token: &str) -> Result<Self> {
        Self::with_ca(base, token, None)
    }

    /// Pin an explicitly supplied PEM trust root for a private installation.
    /// Hostname verification and disabled redirects still apply.
    pub fn with_ca(base: &str, token: &str, ca_pem: Option<&[u8]>) -> Result<Self> {
        let mut base = Url::parse(base).map_err(|_| Error::Protocol("invalid base URL"))?;
        let loopback = base.host_str().is_some_and(|host| {
            host == "localhost"
                || host
                    .trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        });
        if !(base.scheme() == "https" || base.scheme() == "http" && loopback)
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
        {
            return Err(Error::Protocol(
                "base URL requires HTTPS, or HTTP on loopback, without embedded credentials/query",
            ));
        }
        if !base.path().ends_with('/') {
            base.set_path(&format!("{}/", base.path()));
        }
        if !(32..=512).contains(&token.len())
            || !token.bytes().all(|byte| (33..=126).contains(&byte))
        {
            return Err(Error::Protocol("invalid API token format"));
        }
        let mut bearer = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| Error::Protocol("invalid authentication header"))?;
        bearer.set_sensitive(true);
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, bearer.clone());
        let build = |seconds| {
            let mut builder = reqwest::Client::builder();
            if let Some(pem) = ca_pem {
                let cert = reqwest::Certificate::from_pem(pem)
                    .map_err(|_| Error::Protocol("Invalid CA certificate"))?;
                builder = builder.tls_certs_only([cert]);
            }
            builder
                .default_headers(headers.clone())
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(5))
                .read_timeout(Duration::from_secs(seconds))
                .build()
                .map_err(|_| Error::Transport)
        };
        Ok(Self(Arc::new(Inner {
            http: build(30)?,
            development: build(430)?,
            base,
            authorization: bearer,
        })))
    }

    fn url(&self, path: &str) -> Result<Url> {
        self.0
            .base
            .join(path)
            .map_err(|_| Error::Protocol("invalid resource URL"))
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<serde_json::Value>,
        key: Option<&str>,
    ) -> Result<reqwest::Response> {
        if key.is_some_and(|key| {
            key.is_empty() || key.len() > 128 || !key.bytes().all(|byte| (33..=126).contains(&byte))
        }) {
            return Err(Error::Protocol("invalid idempotency key"));
        }
        let url = self.url(path)?;
        for attempt in 0..3 {
            let dev = path.starts_with("v1/dev-workspaces")
                || path.starts_with("v1/workflow")
                || path.starts_with("v1/agent/")
                || path == "v1/sandboxes/launch"
                || path.ends_with("/lifecycle")
                || path.ends_with("/clone");
            let http = if dev {
                &self.0.development
            } else {
                &self.0.http
            };
            let mut request = http
                .request(method.clone(), url.clone())
                .timeout(Duration::from_secs(if dev { 430 } else { 30 }));
            if let Some(body) = &body {
                request = request.json(body);
            }
            if let Some(key) = key {
                request = request.header("idempotency-key", key);
            }
            match request.send().await {
                Ok(response) => return Self::checked(response).await,
                Err(_) if key.is_some() && attempt < 2 => {
                    tokio::time::sleep(Duration::from_millis(100 * (1 << attempt))).await
                }
                Err(_) => return Err(Error::Transport),
            }
        }
        Err(Error::Transport)
    }

    async fn checked(response: reqwest::Response) -> Result<reqwest::Response> {
        if response.status().is_success() {
            return Ok(response);
        }
        let status = response.status().as_u16();
        let body = Self::body(response, 64 * 1024).await?;
        let error = match serde_json::from_slice(&body) {
            Ok(api) => api,
            Err(_) if status == 401 => ApiError::new(
                ErrorCode::Unauthorized,
                "Missing, expired or revoked API credential",
            ),
            Err(_) if status == 403 => {
                ApiError::new(ErrorCode::Forbidden, "Permission or resource scope denied")
            }
            Err(_) if status == 404 => {
                ApiError::new(ErrorCode::NotFound, "Unknown resource or unsupported route")
            }
            Err(_) if status >= 500 => ApiError::new(
                ErrorCode::BackendUnavailable,
                "Execution service unavailable",
            ),
            Err(_) => return Err(Error::Protocol("invalid error envelope")),
        };
        Err(Error::Api(error))
    }
    async fn body(response: reqwest::Response, max: usize) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(packet) = stream.next().await {
            let packet = packet.map_err(|_| Error::Transport)?;
            if bytes.len() + packet.len() > max {
                return Err(Error::Protocol("response size exceeds limit"));
            }
            bytes.extend_from_slice(&packet);
        }
        Ok(bytes)
    }
    async fn json<T: DeserializeOwned>(response: reqwest::Response) -> Result<T> {
        serde_json::from_slice(&Self::body(response, 24 * 1024 * 1024).await?)
            .map_err(|_| Error::Protocol("invalid JSON response"))
    }
    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        Self::json(self.send(Method::GET, path, None, None).await?).await
    }

    /// Check which installation answered and whether the API sees a ready worker. Consult
    /// [`Client::profiles`] to check a specific runtime.
    pub async fn health(&self) -> Result<InstallationHealth> {
        self.get("healthz").await
    }

    /// List configured runtime profiles with their current availability and capabilities.
    ///
    /// Use the selected profile's name in [`CreateSandbox`].
    pub async fn profiles(&self) -> Result<Vec<RuntimeProfile>> {
        self.get("v1/profiles").await
    }

    /// Exchange one authorized frame with a sandbox-local service. Do not
    /// replay an ambiguous write. Close the connection and reconnect instead.
    pub async fn preview(
        &self,
        sandbox: Uuid,
        request: &PreviewRequest,
    ) -> Result<PreviewResponse> {
        let body = serde_json::to_value(request)
            .map_err(|_| Error::Protocol("invalid preview request"))?;
        Self::json(
            self.send(
                Method::POST,
                &format!("v1/sandboxes/{sandbox}/preview"),
                Some(body),
                None,
            )
            .await?,
        )
        .await
    }

    /// Read the sandbox and generation currently bound to a workspace desktop.
    /// Query again after a restore. This call does not start a desktop or open a socket.
    pub async fn workspace_desktop(&self, workspace_id: Uuid) -> Result<WorkspaceDesktop> {
        if workspace_id.is_nil() {
            return Err(Error::Protocol("workspace ID is nil"));
        }
        let desktop: WorkspaceDesktop = self
            .get(&format!("v1/workspaces/{workspace_id}/desktop"))
            .await?;
        if desktop.workspace_id != workspace_id || desktop.sandbox_id.is_nil() {
            return Err(Error::Protocol("workspace desktop identity mismatch"));
        }
        Ok(desktop)
    }

    /// Submit a sandbox request and return its record and creation operation.
    ///
    /// Keep `key` for retries. Wait for [`Client::wait_operation`] and check [`Client::sandbox`]
    /// before use, or use [`Client::lease`] to perform both checks.
    pub async fn create(&self, request: &CreateSandbox, key: &str) -> Result<SandboxCreated> {
        self.create_receipt(request, key)
            .await
            .map(|(created, _)| created)
    }

    async fn create_receipt(
        &self,
        request: &CreateSandbox,
        key: &str,
    ) -> Result<(SandboxCreated, bool)> {
        let response = self
            .send(
                Method::POST,
                "v1/sandboxes",
                Some(
                    serde_json::to_value(request)
                        .map_err(|_| Error::Protocol("invalid create request"))?,
                ),
                Some(key),
            )
            .await?;
        let fresh = fresh_admission(&response)?;
        let value: SandboxCreated = Self::json(response).await?;
        if value.sandbox.id.is_nil()
            || value.operation.resource_id != value.sandbox.id
            || value.sandbox.profile != request.profile
            || value.sandbox.image != request.image
        {
            return Err(Error::Protocol("create response identity mismatch"));
        }
        if value.sandbox.gpu_count != request.gpu_count {
            return Err(Error::Protocol("create response GPU count mismatch"));
        }
        Ok((value, fresh))
    }
    /// Read lifecycle and cleanup state, including after termination.
    pub async fn sandbox(&self, id: Uuid) -> Result<Sandbox> {
        let value: Sandbox = self.get(&format!("v1/sandboxes/{id}")).await?;
        if value.id != id {
            return Err(Error::Protocol("sandbox identity mismatch"));
        }
        Ok(value)
    }
    /// Read the sandbox record together with any runtime observations available for troubleshooting.
    pub async fn diagnostics(&self, id: Uuid) -> Result<SandboxDiagnostics> {
        let value: SandboxDiagnostics = self.get(&format!("v1/sandboxes/{id}/diagnostics")).await?;
        if value.sandbox.id != id
            || value
                .runtime
                .as_ref()
                .is_some_and(|runtime| runtime.sandbox_id != id)
        {
            return Err(Error::Protocol("diagnostics identity mismatch"));
        }
        Ok(value)
    }
    /// Read the desired rules and the revision needed by [`Client::set_network_policy`].
    /// Ancestor and administrator restrictions still apply.
    pub async fn network_policy(&self, id: Uuid) -> Result<NetworkPolicyState> {
        let value: NetworkPolicyState = self
            .get(&format!("v1/sandboxes/{id}/network-policy"))
            .await?;
        if value.sandbox_id != id || value.revision > i64::MAX as u64 {
            return Err(Error::Protocol("network policy identity mismatch"));
        }
        Ok(value)
    }
    /// Replace the sandbox's desired network policy at the request's expected revision.
    ///
    /// The response binds the next revision to an operation. Use [`Client::wait_operation`]
    /// to observe the outcome of applying it.
    pub async fn set_network_policy(
        &self,
        id: Uuid,
        request: &SetNetworkPolicy,
        key: &str,
    ) -> Result<NetworkPolicyChanged> {
        let value: NetworkPolicyChanged = Self::json(
            self.send(
                Method::PUT,
                &format!("v1/sandboxes/{id}/network-policy"),
                Some(
                    serde_json::to_value(request)
                        .map_err(|_| Error::Protocol("invalid network policy request"))?,
                ),
                Some(key),
            )
            .await?,
        )
        .await?;
        if value.policy.sandbox_id != id
            || value.operation.resource_id != id
            || value.policy.revision > i64::MAX as u64
            || request.expected_revision.checked_add(1) != Some(value.policy.revision)
            || value.policy.policy != request.policy
        {
            return Err(Error::Protocol(
                "network policy change identity or version mismatch",
            ));
        }
        Ok(value)
    }
    /// Read a page of sandboxes. Start with `after = None` and use the returned `next_cursor`
    /// for the next page.
    pub async fn list(&self, after: Option<Uuid>, limit: u32) -> Result<SandboxPage> {
        let mut path = format!("v1/sandboxes?limit={limit}");
        if let Some(id) = after {
            path.push_str(&format!("&after={id}"));
        }
        self.get(&path).await
    }
    /// Check progress once using the operation ID returned by a mutation. Use
    /// [`Client::wait_operation`] to poll until success or failure.
    pub async fn operation(&self, id: Uuid) -> Result<Operation> {
        let value: Operation = self.get(&format!("v1/operations/{id}")).await?;
        if value.id != id {
            return Err(Error::Protocol("operation identity mismatch"));
        }
        Ok(value)
    }
    /// Poll an operation until it succeeds, fails, or the local deadline expires.
    ///
    /// # Errors
    ///
    /// A failed operation returns its API error. [`Error::Timeout`] contains the
    /// operation ID so the caller can resume the wait.
    pub async fn wait_operation(&self, id: Uuid, timeout: Duration) -> Result<Operation> {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let value = tokio::time::timeout(remaining, self.operation(id))
                .await
                .map_err(|_| Error::Timeout(id))??;
            if value.state.is_terminal() {
                return if value.state == OperationState::Succeeded {
                    Ok(value)
                } else {
                    Err(Error::Api(value.error.unwrap_or_else(|| {
                        ApiError::new(ErrorCode::InvalidState, "operation did not succeed")
                    })))
                };
            }
            if Instant::now() >= deadline {
                return Err(Error::Timeout(id));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    async fn change(&self, id: Uuid, action: &str, key: &str) -> Result<Operation> {
        let (method, path) = if action == "terminate" {
            (Method::DELETE, format!("v1/sandboxes/{id}"))
        } else {
            (Method::POST, format!("v1/sandboxes/{id}/{action}"))
        };
        let value: Operation = Self::json(self.send(method, &path, None, Some(key)).await?).await?;
        if value.resource_id != id {
            return Err(Error::Protocol("operation resource mismatch"));
        }
        Ok(value)
    }
    /// Request sandbox termination. Wait for the returned operation and check
    /// [`Sandbox::cleanup`] to confirm collection.
    pub async fn terminate(&self, id: Uuid, key: &str) -> Result<Operation> {
        self.change(id, "terminate", key).await
    }
    /// Request a pause on a supported runtime. Use [`Client::wait_operation`] to confirm the
    /// transition.
    pub async fn pause(&self, id: Uuid, key: &str) -> Result<Operation> {
        self.change(id, "pause", key).await
    }
    /// Request that a paused sandbox resume. Use [`Client::wait_operation`] to confirm the
    /// transition.
    pub async fn resume(&self, id: Uuid, key: &str) -> Result<Operation> {
        self.change(id, "resume", key).await
    }
    /// Submit an argv command and return its execution record. Use [`Client::events`] to follow
    /// output or [`Client::wait_execution`] to poll its state. An uncertain submission
    /// returns [`Error::UncertainRequest`] with the original key.
    pub async fn start(
        &self,
        sandbox: Uuid,
        command: &CommandSpec,
        key: &str,
    ) -> Result<Execution> {
        let body = serde_json::to_value(command).map_err(|_| Error::Protocol("invalid command"))?;
        let result = self
            .send(
                Method::POST,
                &format!("v1/sandboxes/{sandbox}/commands"),
                Some(body),
                Some(key),
            )
            .await;
        let value: Execution = match result {
            Ok(response) => Self::json(response).await,
            Err(error) => Err(error),
        }
        .map_err(|error| match error {
            Error::Transport
            | Error::Api(ApiError {
                code: ErrorCode::BackendUnavailable,
                ..
            }) => Error::UncertainRequest(key.into()),
            other => other,
        })?;
        if value.sandbox_id != sandbox || value.id.is_nil() {
            return Err(Error::Protocol("execution identity mismatch"));
        }
        Ok(value)
    }
    /// Check the execution identified by [`Error::Observation`] or [`Error::Timeout`] before
    /// deciding whether to cancel it.
    pub async fn execution(&self, id: Uuid) -> Result<Execution> {
        let value: Execution = self.get(&format!("v1/executions/{id}")).await?;
        if value.id != id {
            return Err(Error::Protocol("execution identity mismatch"));
        }
        Ok(value)
    }
    /// Request cancellation of an execution. Use [`Client::wait_execution`] to obtain its
    /// terminal state and confirm execution cleanup.
    pub async fn cancel(&self, id: Uuid) -> Result<Execution> {
        let value: Execution = Self::json(
            self.send(
                Method::POST,
                &format!("v1/executions/{id}/cancel"),
                None,
                None,
            )
            .await?,
        )
        .await?;
        if value.id != id {
            return Err(Error::Protocol("cancel response identity mismatch"));
        }
        Ok(value)
    }
    /// Poll until the execution is terminal and its cleanup is complete.
    ///
    /// A command failure is returned as an [`Execution`]. Check [`Execution::state`]
    /// for [`ExecutionState::Succeeded`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::Timeout`] if the local deadline expires and [`Error::Protocol`]
    /// if the service returns a terminal record with inconsistent completion evidence.
    pub async fn wait_execution(&self, id: Uuid, timeout: Duration) -> Result<Execution> {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let value = tokio::time::timeout(remaining, self.execution(id))
                .await
                .map_err(|_| Error::Timeout(id))??;
            if value.state.is_terminal() {
                validate_terminal_execution(&value)?;
                return Ok(value);
            }
            if Instant::now() >= deadline {
                return Err(Error::Timeout(id));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    /// Write up to 16 MiB of binary data to a sandbox workspace file, using a
    /// workspace-relative path.
    pub async fn write_file(&self, id: Uuid, path: &str, bytes: &[u8]) -> Result<()> {
        if bytes.len() > 16 * 1024 * 1024 {
            return Err(Error::Protocol("file exceeds 16 MiB transfer limit"));
        }
        self.send(
            Method::PUT,
            &format!("v1/sandboxes/{id}/files"),
            Some(serde_json::json!({"path":path,"data_base64":STANDARD.encode(bytes)})),
            None,
        )
        .await?;
        Ok(())
    }
    /// Read a workspace-relative file as bytes, subject to `max` bytes and the 16 MiB transfer limit.
    pub async fn read_file(&self, id: Uuid, path: &str, max: u64) -> Result<Vec<u8>> {
        let mut url = self.url(&format!("v1/sandboxes/{id}/files"))?;
        url.query_pairs_mut()
            .append_pair("path", path)
            .append_pair("max_bytes", &max.to_string());
        let response = Self::checked(
            self.0
                .http
                .get(url)
                .timeout(Duration::from_secs(30))
                .send()
                .await
                .map_err(|_| Error::Transport)?,
        )
        .await?;
        let file: FileData = Self::json(response).await?;
        let bytes = STANDARD
            .decode(file.data_base64)
            .map_err(|_| Error::Protocol("invalid binary file encoding"))?;
        if bytes.len() as u64 > max || bytes.len() > 16 * 1024 * 1024 {
            return Err(Error::Protocol("file exceeds requested transfer limit"));
        }
        Ok(bytes)
    }
    /// List a workspace directory's immediate entries. Use `"."` for the root.
    /// Directories with more than 1000 entries exceed the listing limit.
    pub async fn list_files(&self, id: Uuid, path: &str) -> Result<Vec<FileInfo>> {
        let mut url = self.url(&format!("v1/sandboxes/{id}/directories"))?;
        url.query_pairs_mut().append_pair("path", path);
        Self::json(
            Self::checked(
                self.0
                    .http
                    .get(url)
                    .timeout(Duration::from_secs(30))
                    .send()
                    .await
                    .map_err(|_| Error::Transport)?,
            )
            .await?,
        )
        .await
    }
    /// Remove the file identified by a workspace-relative path.
    pub async fn remove_file(&self, id: Uuid, path: &str) -> Result<()> {
        let mut url = self.url(&format!("v1/sandboxes/{id}/files"))?;
        url.query_pairs_mut().append_pair("path", path);
        Self::checked(
            self.0
                .http
                .delete(url)
                .timeout(Duration::from_secs(30))
                .send()
                .await
                .map_err(|_| Error::Transport)?,
        )
        .await?;
        Ok(())
    }
    /// Create a sandbox with a generated key and wait until it is running.
    ///
    /// Call [`SandboxLease::close`] when finished. If setup fails after acceptance,
    /// the SDK attempts to terminate the new sandbox before returning.
    ///
    /// # Errors
    ///
    /// On [`Error::UncertainRequest`], recover with [`Client::lease_with_key`] using
    /// the original request and returned key. [`Error::Cleanup`] includes the ID
    /// of a sandbox whose collection could not be confirmed.
    pub async fn lease(&self, request: &CreateSandbox) -> Result<SandboxLease> {
        let key = Uuid::new_v4().to_string();
        self.lease_request(request, &key, true).await
    }

    /// Create a running sandbox with a caller-supplied idempotency key.
    ///
    /// Persist the key before submission if an interrupted caller needs to
    /// recover. Replay the same request only when creation is uncertain:
    /// replayed receipts borrow the original sandbox. Closing or dropping a
    /// borrowed lease never terminates it. Check SandboxLease::is_owned.
    ///
    /// # Errors
    ///
    /// Has the same setup and cleanup errors as [`Self::lease`].
    pub async fn lease_with_key(&self, request: &CreateSandbox, key: &str) -> Result<SandboxLease> {
        self.lease_request(request, key, false).await
    }

    async fn lease_request(
        &self,
        request: &CreateSandbox,
        key: &str,
        private_key: bool,
    ) -> Result<SandboxLease> {
        let (created, fresh) = match self.create_receipt(request, key).await {
            Ok(created) => created,
            Err(Error::Transport) => return Err(Error::UncertainRequest(key.to_owned())),
            Err(Error::Api(error)) if error.code == ErrorCode::BackendUnavailable => {
                return Err(Error::UncertainRequest(key.to_owned()));
            }
            Err(error) => return Err(error),
        };
        // A generated key belongs to this single call, including a transport retry.
        self.lease_created(created, private_key || fresh, key).await
    }
    async fn lease_created(
        &self,
        created: SandboxCreated,
        owned: bool,
        key: &str,
    ) -> Result<SandboxLease> {
        let mut lease = SandboxLease {
            client: self.clone(),
            id: created.sandbox.id,
            owned,
            delete_key: Uuid::new_v4().to_string(),
            closed: false,
        };
        let ready = async {
            self.wait_operation(created.operation.id, Duration::from_secs(60))
                .await?;
            if self.sandbox(lease.id).await?.state != SandboxState::Running {
                return Err(Error::Protocol("sandbox is not running after create"));
            }
            Ok(())
        }
        .await;
        if let Err(original) = ready {
            if !owned {
                return Err(Error::SandboxObservation {
                    sandbox: lease.id,
                    operation: created.operation.id,
                    key: key.to_owned(),
                    cause: Box::new(original),
                });
            }
            if let Err(cleanup) = lease.close().await {
                return Err(Error::Cleanup(
                    lease.id,
                    Box::new(original),
                    Box::new(cleanup),
                ));
            }
            return Err(original);
        }
        Ok(lease)
    }
}

// Polling and event-stream clients must agree about what counts as completion.
fn validate_terminal_execution(execution: &Execution) -> Result<()> {
    if !execution.state.is_terminal() || execution.cleanup != CleanupState::Complete {
        return Err(Error::Protocol(
            "execution is not terminal with confirmed cleanup",
        ));
    }
    if execution.state == ExecutionState::Succeeded && execution.exit_code != Some(0) {
        return Err(Error::Protocol(
            "successful execution lacks a zero exit code",
        ));
    }
    Ok(())
}

/// A running sandbox owned by the caller, with a stable key for termination.
///
/// Call [`Self::close`] to observe cleanup. Dropping an open lease only attempts
/// background termination when a Tokio runtime is available.
pub struct SandboxLease {
    client: Client,
    owned: bool,
    id: Uuid,
    delete_key: String,
    closed: bool,
}
impl SandboxLease {
    /// Only the initial admission owns automatic cleanup. Replays detach.
    pub fn is_owned(&self) -> bool {
        self.owned
    }
    pub fn id(&self) -> Uuid {
        self.id
    }

    /// Detach a borrowed handle, or terminate an owned sandbox and confirm cleanup.
    ///
    /// A successful call can be repeated without another request. On error the
    /// lease stays open; retry `close` to reuse its original termination key.
    ///
    /// # Errors
    ///
    /// Propagates termination and observation errors, including [`Error::Timeout`]
    /// while waiting for the operation. Returns [`Error::Protocol`] if the final
    /// sandbox record does not confirm cleanup.
    pub async fn close(&mut self) -> Result<()> {
        if self.closed || !self.owned {
            self.closed = true;
            return Ok(());
        }
        let operation = self.client.terminate(self.id, &self.delete_key).await?;
        self.client
            .wait_operation(operation.id, Duration::from_secs(60))
            .await?;
        let sandbox = self.client.sandbox(self.id).await?;
        if sandbox.cleanup != CleanupState::Complete
            || !matches!(
                sandbox.state,
                SandboxState::Terminated | SandboxState::Failed
            )
        {
            return Err(Error::Protocol("sandbox cleanup is not confirmed"));
        }
        self.closed = true;
        Ok(())
    }
}
impl Drop for SandboxLease {
    fn drop(&mut self) {
        if self.owned
            && !self.closed
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            let client = self.client.clone();
            let id = self.id;
            let key = self.delete_key.clone();
            // Best effort only. Use close().await when confirmed cleanup is required.
            runtime.spawn(async move {
                if let Ok(operation) = client.terminate(id, &key).await {
                    let _ = client
                        .wait_operation(operation.id, Duration::from_secs(60))
                        .await;
                }
            });
        }
    }
}
