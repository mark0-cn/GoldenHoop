use crate::error;
use goldenhoop_policy::Domain;
use goldenhoop_protocol::{ApiError, ErrorCode};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, net::IpAddr};

/// Upstream transport required by a credential binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Scheme {
    /// Cleartext HTTP. An injected secret travels unencrypted on this connection.
    Http,
    /// TLS-protected HTTP with the upstream server certificate verified.
    Https,
}
impl Scheme {
    /// Return the lowercase URI scheme used to construct the upstream URL.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
        }
    }
}

/// How the broker presents the resolved credential to the selected upstream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Injection {
    /// Replace `Authorization` with a Bearer token.
    Bearer,
    /// Replace `Authorization` with HTTP Basic credentials using the secret as password.
    Basic {
        /// Username paired with the secret. A colon or control character is invalid.
        username: String,
    },
    /// Replace a named end-to-end header with the raw secret value.
    Header {
        /// HTTP field name, normalized to lowercase by [`BindingSpec::canonicalize`].
        name: String,
    },
    /// Apply the declared substitutions without adding a credential header.
    Placeholders,
}

/// The part of a request in which a placeholder may be replaced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SubstituteAt {
    /// Replace text in the path using a percent-encoded secret.
    Path,
    /// Replace text in matching decoded query values, then form-encode the query.
    Query {
        /// Exact, case-sensitive query parameter name. Repeated values are eligible.
        name: String,
    },
    /// Replace text in each existing value of a named request header.
    Header {
        /// Case-insensitive HTTP field name. Transport and framing headers are reserved.
        name: String,
    },
    /// Replace bytes in bodies of at most 1 MiB. Larger input bodies pass through unchanged.
    Body,
}

/// A literal marker and the single request location in which to replace it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Substitution {
    /// Nonempty printable ASCII marker of at most 256 bytes, matched literally.
    pub placeholder: String,
    pub at: SubstituteAt,
}

/// Public matching and injection rules for one credential.
///
/// Call [`Self::canonicalize`] on user input before persisting or using it for matching.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BindingSpec {
    pub scheme: Scheme,
    /// An exact DNS name or IP address without a scheme, port or wildcard.
    pub host: String,
    /// Exact, nonzero upstream port, including when it is the scheme default.
    pub port: u16,
    /// Allowed uppercase HTTP methods. `CONNECT` and `TRACE` are refused.
    pub methods: BTreeSet<String>,
    /// Absolute path prefix matched on segment boundaries, excluding any query.
    pub path_prefix: String,
    pub injection: Injection,
    /// Up to 32 ordered substitutions. Required for [`Injection::Placeholders`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub substitutions: Vec<Substitution>,
}

/// Normalize a bare host for exact equality across packet, TLS and HTTP identities.
///
/// IP literals use canonical address notation. DNS names follow [`Domain::parse`].
///
/// # Errors
///
/// Returns an error if the value is neither an IP literal nor an accepted DNS name.
pub fn canonical_host(value: &str) -> Result<String, ApiError> {
    if let Ok(ip) = value.parse::<IpAddr>() {
        return Ok(ip.to_canonical().to_string());
    }
    Ok(Domain::parse(value)?.as_str().to_owned())
}

/// Validate the path portion of a request target across bounded percent-decoding passes.
///
/// A query is ignored. No normalized path is returned.
///
/// # Errors
///
/// Returns [`ErrorCode::Forbidden`] for malformed or ambiguous paths, including dot
/// segments, control bytes, backslashes, invalid escapes and excessive nesting.
pub fn canonical_path(value: &str) -> Result<(), ApiError> {
    path_forms(value).map(|_| ())
}

fn path_forms(value: &str) -> Result<Vec<String>, ApiError> {
    let mut path = value.split('?').next().unwrap_or("").to_owned();
    let mut forms = Vec::new();
    for _ in 0..=8 {
        if !path.starts_with('/')
            || path.len() > 8192
            || path.contains(['\\', '#', '?'])
            || path.bytes().any(|v| v <= 32 || v >= 127)
            || path.split('/').any(|s| s == "." || s == "..")
        {
            return Err(error(
                ErrorCode::Forbidden,
                "ambiguous credential request path",
            ));
        }
        forms.push(path.clone());
        if !path.contains('%') {
            return Ok(forms);
        }
        let bytes = path.as_bytes();
        let mut decoded = Vec::new();
        let mut index = 0;
        while index < bytes.len() {
            if bytes[index] == b'%' {
                let hex = bytes.get(index + 1..index + 3).ok_or_else(|| {
                    error(ErrorCode::Forbidden, "ambiguous credential request path")
                })?;
                let text = std::str::from_utf8(hex).map_err(|_| {
                    error(ErrorCode::Forbidden, "ambiguous credential request path")
                })?;
                decoded.push(u8::from_str_radix(text, 16).map_err(|_| {
                    error(ErrorCode::Forbidden, "ambiguous credential request path")
                })?);
                index += 3;
            } else {
                decoded.push(bytes[index]);
                index += 1;
            }
        }
        path = String::from_utf8(decoded)
            .map_err(|_| error(ErrorCode::Forbidden, "ambiguous credential request path"))?;
    }
    Err(error(
        ErrorCode::Forbidden,
        "credential path encoding exceeds limit",
    ))
}

impl BindingSpec {
    /// Validate a declaration, returning a copy with a canonical host and injection header name.
    ///
    /// # Errors
    ///
    /// Rejects invalid paths, ports, methods, header names or substitutions, including
    /// attempts to inject reserved transport headers and lists exceeding the allowed limits.
    pub fn canonicalize(&self) -> Result<Self, ApiError> {
        canonical_path(&self.path_prefix)?;
        if self.port == 0
            || self.path_prefix.contains('?')
            || self.methods.is_empty()
            || self.methods.len() > 32
            || self.methods.iter().any(|m| {
                m.is_empty()
                    || m.len() > 32
                    || !m.bytes().all(|b| b.is_ascii_uppercase() || b == b'-')
                    || m == "CONNECT"
                    || m == "TRACE"
            })
        {
            return Err(error(
                ErrorCode::InvalidRequest,
                "invalid credential binding",
            ));
        }
        match &self.injection {
            Injection::Basic { username } => {
                if username.len() > 1024
                    || username.contains(':')
                    || username.bytes().any(|v| v < 32 || v == 127)
                {
                    return Err(error(
                        ErrorCode::InvalidRequest,
                        "invalid basic credential user",
                    ));
                }
            }
            Injection::Header { name } => {
                let parsed = reqwest::header::HeaderName::from_bytes(name.as_bytes())
                    .map_err(|_| error(ErrorCode::InvalidRequest, "invalid credential header"))?;
                if [
                    "host",
                    "content-length",
                    "transfer-encoding",
                    "connection",
                    "upgrade",
                    "proxy-authorization",
                    "proxy-authenticate",
                    "te",
                    "trailer",
                ]
                .contains(&parsed.as_str())
                    || parsed.as_str().starts_with(':')
                {
                    return Err(error(
                        ErrorCode::InvalidRequest,
                        "reserved credential header",
                    ));
                }
            }
            Injection::Bearer => {}
            Injection::Placeholders => {
                if self.substitutions.is_empty() {
                    return Err(error(
                        ErrorCode::InvalidRequest,
                        "placeholder injection requires substitutions",
                    ));
                }
            }
        }
        if self.substitutions.len() > 32 {
            return Err(error(
                ErrorCode::QuotaExceeded,
                "credential substitution limit exceeded",
            ));
        }
        for replacement in &self.substitutions {
            if replacement.placeholder.is_empty()
                || replacement.placeholder.len() > 256
                || replacement
                    .placeholder
                    .bytes()
                    .any(|v| !(33..=126).contains(&v))
            {
                return Err(error(
                    ErrorCode::InvalidRequest,
                    "invalid credential placeholder",
                ));
            }
            match &replacement.at {
                SubstituteAt::Header { name } => {
                    let header =
                        reqwest::header::HeaderName::from_bytes(name.as_bytes()).map_err(|_| {
                            error(ErrorCode::InvalidRequest, "invalid placeholder header")
                        })?;
                    if [
                        "host",
                        "connection",
                        "content-length",
                        "transfer-encoding",
                        "upgrade",
                        "proxy-authorization",
                        "proxy-authenticate",
                        "te",
                        "trailer",
                    ]
                    .contains(&header.as_str())
                    {
                        return Err(error(
                            ErrorCode::InvalidRequest,
                            "reserved placeholder header",
                        ));
                    }
                }
                SubstituteAt::Query { name } => {
                    if name.is_empty() || name.len() > 128 || name.chars().any(|v| v.is_control()) {
                        return Err(error(
                            ErrorCode::InvalidRequest,
                            "invalid placeholder query field",
                        ));
                    }
                }
                SubstituteAt::Path | SubstituteAt::Body => {}
            }
        }
        let mut result = self.clone();
        result.host = canonical_host(&self.host)?;
        if let Injection::Header { name } = &mut result.injection {
            *name = name.to_ascii_lowercase();
        }
        Ok(result)
    }

    /// Test whether a canonicalized binding covers this request's origin, method and path.
    ///
    /// `/api` covers `/api` and `/api/items`, but not `/api2`. The query does not
    /// participate in prefix matching. All accepted forms of percent-decoded paths
    /// must match. Use [`Self::canonicalize`] before calling this method.
    ///
    /// # Errors
    ///
    /// An ambiguous or malformed path is an error. Host normalization can also fail.
    /// A valid request outside the binding returns `Ok(false)`.
    pub fn matches(
        &self,
        scheme: Scheme,
        host: &str,
        port: u16,
        method: &str,
        path: &str,
    ) -> Result<bool, ApiError> {
        let forms = path_forms(path)?;
        let prefix = &self.path_prefix;
        let path_matches = forms.iter().all(|path| {
            path == prefix
                || path
                    .strip_prefix(prefix)
                    .is_some_and(|tail| prefix.ends_with('/') || tail.starts_with('/'))
        });
        Ok(self.scheme == scheme
            && self.host == canonical_host(host)?
            && self.port == port
            && self.methods.contains(method)
            && path_matches)
    }
}
