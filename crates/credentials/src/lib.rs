//! Credential bindings, encrypted storage and HTTP forwarding for GoldenHoop.
//!
//! A binding describes **where** a broker may inject a secret. It can be
//! inspected without reading the secret. Use [`BindingSpec::canonicalize`]
//! when accepting a binding, and [`CredentialBinding`] for public readback.
//! [`WriteCredential`] contains private input and must stay on the trusted
//! control path.
//!
//! # Match an upstream request
//!
//! ```
//! use goldenhoop_credentials::{BindingSpec, Injection, Scheme};
//!
//! let binding = BindingSpec {
//!     scheme: Scheme::Https,
//!     host: "API.Example.com.".into(),
//!     port: 443,
//!     methods: ["POST".into()].into(),
//!     path_prefix: "/v1/tasks".into(),
//!     injection: Injection::Bearer,
//!     substitutions: vec![],
//! }.canonicalize()?;
//!
//! assert!(binding.matches(Scheme::Https, "api.example.com", 443, "POST", "/v1/tasks/1")?);
//! assert!(!binding.matches(Scheme::Https, "api.example.com", 443, "POST", "/v1/tasks-admin")?);
//! # Ok::<(), goldenhoop_protocol::ApiError>(())
//! ```
//!
//! # Store and use a secret
//!
//! Persist private values with [`VaultKey::seal`]. Keep the installation,
//! sandbox and binding IDs and revision alongside the ciphertext. Supply
//! exactly those values and the same key to [`VaultKey::unseal`].
//!
//! To forward traffic, a runtime adapter supplies the verified socket identity
//! to [`frontend::serve_connection`] and implements [`PacketAuthority`].
//! [`SnapshotAuthority`] combines its packet decision with exactly one
//! applied binding. The [`Broker`] checks this grant before dispatch and
//! during streaming. A matching binding alone grants no network access.
mod binding;
mod vault;
pub use binding::*;
pub use vault::*;
mod secret;
pub use secret::*;
mod broker;
pub use broker::*;
mod tls;
pub use tls::*;
mod authority;
pub mod frontend;
pub use authority::*;
mod exchange;
mod rewrite;
pub use exchange::*;

use goldenhoop_protocol::{ApiError, ErrorCode};

fn error(code: ErrorCode, message: &'static str) -> ApiError {
    ApiError::new(code, message)
}

/// A trust anchor configured by the operator for TLS connections to an upstream.
pub type UpstreamCertificate = reqwest::Certificate;
/// Prepare additional upstream TLS trust from at most four operator-provided PEM inputs.
///
/// Pass the result to [`ExchangeRegistry::with_trust`] or add individual
/// certificates with [`Broker::with_extra_trust`]. With rustls, PEM decoding
/// and trust-anchor validation can be deferred until the HTTP client is built.
///
/// # Errors
///
/// Rejects a PEM over 16 KiB, private-key input, too many values, or a
/// certificate rejected by the configured TLS backend during conversion.
pub fn upstream_certificates(values: Vec<String>) -> Result<Vec<UpstreamCertificate>, ApiError> {
    if values.len() > 4
        || values
            .iter()
            .any(|v| v.len() > 16384 || v.contains("PRIVATE KEY"))
    {
        return Err(error(
            ErrorCode::QuotaExceeded,
            "trusted upstream CA budget exceeded",
        ));
    }
    values
        .into_iter()
        .map(|v| {
            reqwest::Certificate::from_pem(v.as_bytes())
                .map_err(|_| error(ErrorCode::InvalidRequest, "invalid trusted upstream CA"))
        })
        .collect()
}
