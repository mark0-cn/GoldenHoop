//! Process-local credentials for exchanging a desktop launch ticket for a single socket.

use std::{
    collections::{HashMap, hash_map},
    net::IpAddr,
    sync::Mutex,
    time::{Duration, Instant},
};

use axum::http::{HeaderMap, HeaderValue, header};
use goldenhoop_protocol::{ApiError, ErrorCode, WorkspaceDesktop};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::security::Principal;

pub const DESKTOP_COOKIE: &str = "goldenhoop_desktop";
const LIFETIME: Duration = Duration::from_secs(60);
const MAX_GRANTS: usize = 1024;

struct BrowserOrigin {
    serialized: String,
}

impl BrowserOrigin {
    fn parse(origin: &str) -> Result<Self, ApiError> {
        let invalid = || ApiError::new(ErrorCode::InvalidRequest, "invalid desktop browser origin");
        let (scheme, authority) = origin.split_once("://").ok_or_else(invalid)?;
        if !(scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
            || authority.is_empty()
            || !origin.bytes().all(|byte| byte.is_ascii_graphic())
            || authority.contains(['/', '\\', '?', '#', '@', '%', ','])
        {
            return Err(invalid());
        }
        let url = reqwest::Url::parse(origin).map_err(|_| invalid())?;
        let host = url.host_str().ok_or_else(invalid)?;
        let local = host == "localhost"
            || host
                .trim_matches(['[', ']'])
                .parse::<IpAddr>()
                .is_ok_and(|ip| ip.is_loopback());
        let secure = url.scheme() == "https";
        if !(secure || url.scheme() == "http" && local) {
            return Err(invalid());
        }
        Ok(Self {
            serialized: url.origin().ascii_serialization(),
        })
    }
}

/// Original authenticated identity and the exact desktop it was allowed to open.
/// The HTTP handler rechecks both against the store before granting the next stage.
pub struct DesktopGrant {
    pub binding: WorkspaceDesktop,
    pub principal: Principal,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Ticket,
    Cookie,
}

struct Entry {
    kind: Kind,
    expires: Instant,
    grant: DesktopGrant,
}

/// Issues short-lived, single-use credentials. A restart invalidates all of them.
pub struct DesktopBrowserAuth {
    origin: BrowserOrigin,
    entries: Mutex<HashMap<[u8; 32], Entry>>,
}

fn denied() -> ApiError {
    ApiError::new(
        ErrorCode::Unauthorized,
        "missing or invalid desktop credential",
    )
}

fn unavailable() -> ApiError {
    ApiError::new(
        ErrorCode::BackendUnavailable,
        "desktop credential store unavailable",
    )
}

fn desktop_cookies(headers: &HeaderMap) -> impl Iterator<Item = &[u8]> {
    headers
        .get_all(header::COOKIE)
        .into_iter()
        .flat_map(|value| value.as_bytes().split(|&byte| byte == b';'))
        .filter_map(|pair| {
            let pair = pair.trim_ascii();
            let split = pair
                .iter()
                .position(|&byte| byte == b'=')
                .unwrap_or(pair.len());
            (pair[..split].trim_ascii() == DESKTOP_COOKIE.as_bytes())
                .then(|| pair.get(split + 1..).unwrap_or_default())
        })
}

impl DesktopBrowserAuth {
    /// Configure the one browser origin allowed to exchange or use these credentials.
    /// Plain HTTP is restricted to localhost and loopback IP addresses.
    pub fn new(origin: &str) -> Result<Self, ApiError> {
        Ok(Self {
            origin: BrowserOrigin::parse(origin)?,
            entries: Mutex::default(),
        })
    }

    /// Canonical serialized origin used by browsers (without a trailing slash).
    pub fn origin(&self) -> &str {
        &self.origin.serialized
    }

    /// Require exactly one matching Origin header before consuming any browser credential.
    pub fn check_origin(&self, headers: &HeaderMap) -> Result<(), ApiError> {
        let mut origins = headers.get_all(header::ORIGIN).into_iter();
        if origins
            .next()
            .is_some_and(|value| value.as_bytes() == self.origin().as_bytes())
            && origins.next().is_none()
        {
            Ok(())
        } else {
            Err(ApiError::new(
                ErrorCode::Forbidden,
                "desktop browser origin is not allowed",
            ))
        }
    }

    fn insert(&self, grant: DesktopGrant, kind: Kind) -> Result<String, ApiError> {
        let mut entries = self.entries.lock().map_err(|_| unavailable())?;
        let now = Instant::now();
        entries.retain(|_, entry| entry.expires > now);
        if entries.len() >= MAX_GRANTS {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "too many pending desktop credentials",
            ));
        }
        // Two independent v4 UUIDs supply 244 random bits. Only the digest is retained.
        let secret = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let digest = Sha256::digest(secret.as_bytes()).into();
        let hash_map::Entry::Vacant(slot) = entries.entry(digest) else {
            return Err(unavailable());
        };
        slot.insert(Entry {
            kind,
            expires: now + LIFETIME,
            grant,
        });
        Ok(secret)
    }

    fn consume(
        &self,
        secret: &[u8],
        kind: Kind,
        workspace: Uuid,
        generation: u64,
    ) -> Result<DesktopGrant, ApiError> {
        if secret.len() != 64
            || !secret
                .iter()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte))
        {
            return Err(denied());
        }
        let digest: [u8; 32] = Sha256::digest(secret).into();
        let mut entries = self.entries.lock().map_err(|_| unavailable())?;
        let hash_map::Entry::Occupied(slot) = entries.entry(digest) else {
            return Err(denied());
        };
        let entry = slot.get();
        if entry.expires <= Instant::now() {
            slot.remove();
            return Err(denied());
        }
        if entry.kind != kind
            || entry.grant.binding.workspace_id != workspace
            || entry.grant.binding.generation.get() != generation
        {
            return Err(denied());
        }
        Ok(slot.remove().grant)
    }

    /// Issue a single-use launch ticket valid for 60 seconds for this binding.
    pub fn issue_ticket(
        &self,
        binding: WorkspaceDesktop,
        principal: Principal,
    ) -> Result<String, ApiError> {
        self.insert(DesktopGrant { binding, principal }, Kind::Ticket)
    }

    /// Atomically redeem a ticket presented for its original workspace and generation.
    pub fn consume_ticket(
        &self,
        ticket: &str,
        workspace_id: Uuid,
        generation: u64,
    ) -> Result<DesktopGrant, ApiError> {
        self.consume(ticket.as_bytes(), Kind::Ticket, workspace_id, generation)
    }

    /// Create a 60-second, single-use socket cookie after the handler rechecks the ticket grant.
    /// The returned Set-Cookie value is limited to the exact socket path and this host.
    pub fn mint_cookie(&self, grant: DesktopGrant) -> Result<HeaderValue, ApiError> {
        let path = grant.binding.socket_path();
        let cookie = self.insert(grant, Kind::Cookie)?;
        let mut value = HeaderValue::from_str(&format!(
            "{DESKTOP_COOKIE}={cookie}; Path={path}; Max-Age={}; HttpOnly; SameSite=Strict; Secure",
            LIFETIME.as_secs()
        ))
        .map_err(|_| unavailable())?;
        value.set_sensitive(true);
        Ok(value)
    }

    /// Detect this cookie even when malformed so a request cannot mix credential types.
    pub fn has_desktop_cookie(headers: &HeaderMap) -> bool {
        desktop_cookies(headers).next().is_some()
    }

    /// Atomically redeem one matching cookie. Ambiguous credentials are rejected without consuming either.
    pub fn consume_cookie(
        &self,
        headers: &HeaderMap,
        workspace_id: Uuid,
        generation: u64,
    ) -> Result<DesktopGrant, ApiError> {
        let mut values = desktop_cookies(headers);
        let cookie = values.next().ok_or_else(denied)?;
        if values.next().is_some() {
            return Err(denied());
        }
        self.consume(cookie, Kind::Cookie, workspace_id, generation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goldenhoop_protocol::{ApiKey, DesktopTransport, KeyPermission, KeyResources};
    use std::sync::{Arc, Barrier};

    fn binding() -> WorkspaceDesktop {
        WorkspaceDesktop {
            workspace_id: Uuid::new_v4(),
            sandbox_id: Uuid::new_v4(),
            generation: 3.try_into().unwrap(),
            transport: DesktopTransport::Novnc,
        }
    }

    fn principal() -> Principal {
        Principal {
            key: None,
            request_id: Uuid::new_v4(),
        }
    }

    fn cookie_headers(set_cookie: &HeaderValue) -> HeaderMap {
        let pair = set_cookie.to_str().unwrap().split(';').next().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, HeaderValue::from_str(pair).unwrap());
        headers
    }

    #[test]
    fn requires_one_exact_secure_or_loopback_origin() {
        for origin in [
            "https://machine.test:8443",
            "http://127.0.0.1:8585",
            "http://[::1]",
            "http://localhost",
        ] {
            assert!(DesktopBrowserAuth::new(origin).is_ok(), "{origin}");
        }
        for origin in [
            "",
            "null",
            "*",
            "wss://machine.test",
            "http://machine.test",
            "http://localhost.machine.test",
            "https://user@machine.test",
            "https://machine.test/path",
            "https:machine.test/path://ignored",
            "https://machine.test/?q=1",
            "https://machine.test#id",
            "https://machine.test\\evil",
            "https://machine.test\n",
            "https://machine.test,evil",
        ] {
            assert!(DesktopBrowserAuth::new(origin).is_err(), "{origin}");
        }
        let auth = DesktopBrowserAuth::new("https://Machine.test:443").unwrap();
        let mut headers = HeaderMap::new();
        assert!(auth.check_origin(&headers).is_err());
        for value in [
            "null",
            "https://machine.test/",
            "https://machine.test.evil",
            "https://machine.test, https://machine.test",
        ] {
            headers.insert(header::ORIGIN, HeaderValue::from_static(value));
            assert!(auth.check_origin(&headers).is_err());
        }
        let exact = HeaderValue::from_static("https://machine.test");
        headers.insert(header::ORIGIN, exact.clone());
        assert!(auth.check_origin(&headers).is_ok());
        headers.append(header::ORIGIN, exact);
        assert!(auth.check_origin(&headers).is_err());
    }

    #[test]
    fn separates_purpose_workspace_and_generation_and_preserves_identity() {
        let auth = DesktopBrowserAuth::new("https://machine.test").unwrap();
        let target = binding();
        let key_id = Uuid::new_v4();
        let scope = KeyResources::Sandboxes([target.workspace_id, target.sandbox_id].into());
        let now = chrono::Utc::now();
        let actor = Principal {
            key: Some(ApiKey {
                id: key_id,
                permissions: [KeyPermission::Execute].into(),
                resources: scope.clone(),
                created_at: now,
                expires_at: now + chrono::Duration::minutes(10),
                revoked_at: None,
            }),
            ..principal()
        };
        let ticket = auth.issue_ticket(target, actor.clone()).unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            format!("{DESKTOP_COOKIE}={ticket}").parse().unwrap(),
        );
        assert!(
            auth.consume_cookie(&headers, target.workspace_id, 3)
                .is_err()
        );
        assert!(auth.consume_ticket(&ticket, Uuid::new_v4(), 3).is_err());
        assert!(
            auth.consume_ticket(&ticket, target.workspace_id, 2)
                .is_err()
        );
        let grant = auth
            .consume_ticket(&ticket, target.workspace_id, 3)
            .unwrap();
        assert!(
            auth.consume_ticket(&ticket, target.workspace_id, 3)
                .is_err()
        );
        assert_eq!(grant.binding, target);
        assert_eq!(grant.principal.request_id, actor.request_id);

        let set_cookie = auth.mint_cookie(grant).unwrap();
        assert!(set_cookie.is_sensitive());
        let attributes = set_cookie
            .to_str()
            .unwrap()
            .split(';')
            .skip(1)
            .map(str::trim)
            .collect::<Vec<_>>();
        assert_eq!(
            attributes,
            [
                format!("Path={}", target.socket_path()),
                "Max-Age=60".into(),
                "HttpOnly".into(),
                "SameSite=Strict".into(),
                "Secure".into()
            ]
        );
        let headers = cookie_headers(&set_cookie);
        let secret = std::str::from_utf8(desktop_cookies(&headers).next().unwrap()).unwrap();
        assert_ne!(ticket, secret);
        assert!(auth.consume_ticket(secret, target.workspace_id, 3).is_err());
        assert!(
            auth.consume_cookie(&headers, target.workspace_id, 4)
                .is_err()
        );
        for duplicate in [
            format!("{DESKTOP_COOKIE}={secret}"),
            DESKTOP_COOKIE.to_owned(),
        ] {
            let mut ambiguous = headers.clone();
            ambiguous.append(header::COOKIE, duplicate.parse().unwrap());
            assert!(DesktopBrowserAuth::has_desktop_cookie(&ambiguous));
            assert!(
                auth.consume_cookie(&ambiguous, target.workspace_id, 3)
                    .is_err()
            );
        }
        let recovered = auth
            .consume_cookie(&headers, target.workspace_id, 3)
            .unwrap();
        assert_eq!(recovered.binding, target);
        assert_eq!(recovered.principal.request_id, actor.request_id);
        let key = recovered.principal.key.unwrap();
        assert_eq!(key.id, key_id);
        assert_eq!(key.resources, scope);
        assert_eq!(key.permissions, [KeyPermission::Execute].into());
        assert!(
            auth.consume_cookie(&headers, target.workspace_id, 3)
                .is_err()
        );
    }

    #[test]
    fn expired_entries_fail_closed_and_release_capacity() {
        let auth = DesktopBrowserAuth::new("http://localhost").unwrap();
        let target = binding();
        let ticket = auth.issue_ticket(target, principal()).unwrap();
        let grant = auth
            .consume_ticket(&ticket, target.workspace_id, 3)
            .unwrap();
        let set_cookie = auth.mint_cookie(grant).unwrap();
        assert!(set_cookie.to_str().unwrap().contains("; Secure"));
        for _ in 1..MAX_GRANTS {
            auth.issue_ticket(target, principal()).unwrap();
        }
        assert_eq!(
            auth.issue_ticket(target, principal()).unwrap_err().code,
            ErrorCode::QuotaExceeded
        );
        for entry in auth.entries.lock().unwrap().values_mut() {
            entry.expires = Instant::now();
        }
        assert!(
            auth.consume_cookie(&cookie_headers(&set_cookie), target.workspace_id, 3)
                .is_err()
        );
        auth.issue_ticket(target, principal()).unwrap();
        assert_eq!(auth.entries.lock().unwrap().len(), 1);
    }

    #[test]
    fn concurrent_redemptions_have_one_winner() {
        let auth = DesktopBrowserAuth::new("http://127.0.0.1").unwrap();
        let target = binding();
        let ticket = auth.issue_ticket(target, principal()).unwrap();
        std::thread::scope(|scope| {
            let start = Arc::new(Barrier::new(8));
            let handles: Vec<_> = (0..8)
                .map(|_| {
                    let start = Arc::clone(&start);
                    let auth = &auth;
                    let ticket = &ticket;
                    scope.spawn(move || {
                        start.wait();
                        auth.consume_ticket(ticket, target.workspace_id, 3).is_ok()
                    })
                })
                .collect();
            assert_eq!(
                handles
                    .into_iter()
                    .map(|task| task.join().unwrap())
                    .filter(|&ok| ok)
                    .count(),
                1
            );
        });
    }
}
