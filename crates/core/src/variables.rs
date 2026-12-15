//! Plain variables which are safe to display for project and job review.
//! The filters are guardrails against accidents, not secret storage. Vault
//! references and network control parameters take separate, typed paths.
use goldenhoop_protocol::{ApiError, ErrorCode};
use std::collections::BTreeMap;

/// Check the non-secret, literal variable map before saving or scheduling.
/// Errors never contain supplied names or values. Callers still need the
/// command validator to enforce the total size after merging defaults.
pub fn validate(values: &BTreeMap<String, String>, limit: usize) -> Result<(), ApiError> {
    if values.len() > limit {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "too many environment variables",
        ));
    }
    for (name, value) in values {
        let upper = name.to_ascii_uppercase();
        if name.is_empty()
            || name.len() > 64
            || value.len() > 2048
            || value.contains('\0')
            || name.starts_with(|c: char| c.is_ascii_digit())
            || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            || upper.starts_with("GOLDENHOOP_")
            || [
                "PROXY",
                "TOKEN",
                "SECRET",
                "PASSWORD",
                "PRIVATE_KEY",
                "API_KEY",
                "ACCESS_KEY",
                "CREDENTIAL",
                "AUTHORIZATION",
            ]
            .iter()
            .any(|part| upper.contains(part))
            || value.contains("-----BEGIN ") && value.contains("PRIVATE KEY")
            || value.contains("ghk_")
            || value.split_once("://").is_some_and(|(_, tail)| {
                tail.split(['/', '?', '#'])
                    .next()
                    .is_some_and(|authority| authority.contains('@'))
            })
        {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "only literal non-secret environment variables are accepted, use credential bindings for secrets",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_reserved_and_sensitive_input_without_echoing_it() {
        for (key, value) in [
            ("LOG_LEVEL", "https://label:private@example.invalid"),
            ("gh_token", "private"),
            ("GOLDENHOOP_ENDPOINT", "private"),
            ("http_proxy", "private"),
            ("EXAMPLE", "ghk_private"),
            ("X-Y", "private"),
            ("1X", "private"),
            ("CI_ACCESS_KEY", "private"),
        ] {
            let err = validate(&BTreeMap::from([(key.into(), value.into())]), 32).unwrap_err();
            assert!(!err.message.contains(value));
        }
        let valid = BTreeMap::from([
            ("CFLAGS".into(), "-O1 -DDEMO=A=B".into()),
            ("ENABLED".into(), "0".into()),
        ]);
        assert!(validate(&valid, 2).is_ok());
        assert!(validate(&valid, 1).is_err());
    }
}
