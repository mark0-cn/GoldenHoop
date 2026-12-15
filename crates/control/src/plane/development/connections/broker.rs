//! Outbound service requests over the sandbox's existing loopback proxy.
//! Parse a single bounded request and rebuild it. Never tunnel client headers,
//! redirects, protocol upgrades, or credentials into the guest.
use super::*;
use axum::body::Bytes;
use axum::http::{HeaderMap, Uri};
use futures_util::{StreamExt, stream};
use goldenhoop_control::interactive::Backend;
use goldenhoop_credentials::{
    BoundRequest, Broker, BrokerAudit, CredentialAudit, CredentialAuthority, CredentialBinding,
    CredentialGrant, CredentialOutcome, CredentialState, RequestIdentity,
};
use goldenhoop_egress::ProtectedDestinations;
use goldenhoop_protocol::{ApiError, ErrorCode};
use std::{io, net::IpAddr};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

struct Request {
    id: Uuid,
    path: String,
    method: Method,
    headers: HeaderMap,
    length: usize,
}
fn invalid_request() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}
const MAX_BODY: usize = 2 * 1024 * 1024;
fn parse(head: &str) -> io::Result<Request> {
    let mut lines = head
        .strip_suffix("\r\n\r\n")
        .ok_or_else(invalid_request)?
        .split("\r\n");
    let mut request = lines.next().ok_or_else(invalid_request)?.split(' ');
    let method = match request.next() {
        Some("GET") => Method::GET,
        Some("HEAD") => Method::HEAD,
        Some("POST") => Method::POST,
        _ => return Err(invalid_request()),
    };
    let uri: Uri = request
        .next()
        .ok_or_else(invalid_request)?
        .parse()
        .map_err(|_| invalid_request())?;
    let host = uri.authority().ok_or_else(invalid_request)?.as_str();
    let id = host
        .strip_suffix(SUFFIX)
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(invalid_request)?;
    if local_url(&id) != format!("http://{host}")
        || uri.scheme_str() != Some("http")
        || !matches!(request.next(), Some("HTTP/1.1" | "HTTP/1.0"))
        || request.next().is_some()
    {
        return Err(invalid_request());
    }
    let mut length = None;
    let mut authority = false;
    let mut headers = HeaderMap::new();
    for line in lines {
        let (key, value) = line.split_once(':').ok_or_else(invalid_request)?;
        if key.is_empty()
            || !key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            || value.contains(['\r', '\n'])
        {
            return Err(invalid_request());
        }
        let value = value.trim();
        match key.to_ascii_lowercase().as_str() {
            "host" if !authority && value == host => authority = true,
            "content-length" if length.is_none() && value.bytes().all(|c| c.is_ascii_digit()) => {
                length = Some(value.parse::<usize>().map_err(|_| invalid_request())?);
            }
            "host"
            | "content-length"
            | "transfer-encoding"
            | "upgrade"
            | "expect"
            | "authorization"
            | "proxy-authorization" => return Err(invalid_request()),
            "content-type" if !headers.contains_key(header::CONTENT_TYPE) => {
                if !matches!(
                    value.split(';').next(),
                    Some("application/json" | "application/x-www-form-urlencoded" | "text/plain")
                ) {
                    return Err(invalid_request());
                }
                headers.insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_str(value).map_err(|_| invalid_request())?,
                );
            }
            "content-type" => return Err(invalid_request()),
            _ => {}
        }
    }
    let length = length.unwrap_or(0);
    if !authority || length > MAX_BODY || (length > 0 && method != Method::POST) {
        return Err(invalid_request());
    }
    Ok(Request {
        id,
        path: uri.path_and_query().map_or("/", |p| p.as_str()).to_owned(),
        method,
        headers,
        length,
    })
}

struct Authority {
    source: Adapter,
    caller: Arc<dyn Backend>,
    policy: Arc<policy::Policy>,
    mode: Network,
    record: SandboxConnection,
    revision: u64,
    ip: IpAddr,
    epoch: Uuid,
}
fn revoked() -> ApiError {
    ApiError::new(ErrorCode::Forbidden, "service authorization changed")
}

#[async_trait::async_trait]
impl CredentialAuthority for Authority {
    async fn admit(&self, r: &RequestIdentity) -> Result<CredentialGrant, ApiError> {
        let spec = binding(&self.record).map_err(|_| revoked())?;
        if r.sandbox_id != self.source.sandbox
            || r.destination != self.ip
            || !spec.matches(
                r.scheme,
                &r.host,
                r.port,
                r.method.as_str(),
                &r.path_and_query,
            )?
        {
            return Err(revoked());
        }
        let g = CredentialGrant {
            binding: CredentialBinding {
                id: self.record.id,
                sandbox_id: self.source.sandbox,
                revision: 1,
                applied_revision: Some(1),
                state: CredentialState::Active,
                binding: spec,
            },
            policy_revision: self.revision,
            epoch: self.epoch,
            request_id: Uuid::new_v4(),
            packet: None,
        };
        self.current(&g).await?;
        Ok(g)
    }
    async fn current(&self, g: &CredentialGrant) -> Result<(), ApiError> {
        if g.binding.id != self.record.id
            || g.binding.sandbox_id != self.source.sandbox
            || g.epoch != self.epoch
            || g.policy_revision != self.revision
            || !self.policy.allowed(self.mode, &self.record.host)
            || !self.caller.valid().await
        {
            return Err(revoked());
        }
        let (record, revision) = self
            .source
            .store
            .sandbox_connection_target(self.source.owner, self.source.sandbox, self.record.id)
            .await?;
        if revision != self.revision || record != self.record {
            return Err(revoked());
        }
        Ok(())
    }
    async fn resolve(&self, g: &CredentialGrant) -> Result<Secret, ApiError> {
        self.current(g).await?;
        let (record, secret) = self
            .source
            .store
            .resolve_sandbox_connection(
                &self.source.key,
                self.source.owner,
                self.source.sandbox,
                self.record.id,
            )
            .await?;
        if record != self.record {
            return Err(revoked());
        }
        self.current(g).await?;
        Ok(Secret(secret))
    }
    async fn record(
        &self,
        g: &CredentialGrant,
        outcome: CredentialOutcome,
    ) -> Result<(), ApiError> {
        self.source
            .store
            .append(BrokerAudit {
                request_id: g.request_id,
                sandbox_id: g.binding.sandbox_id,
                binding_id: g.binding.id,
                binding_revision: g.binding.revision,
                policy_revision: g.policy_revision,
                broker_epoch: g.epoch,
                outcome,
            })
            .await
    }
}

impl Adapter {
    pub(in crate::plane::development) async fn forward(
        &self,
        io: &mut DuplexStream,
        head: &str,
        caller: Arc<dyn Backend>,
        policy: Arc<policy::Policy>,
        mode: Network,
        floor: &ProtectedDestinations,
    ) -> io::Result<()> {
        let req = parse(head)?;
        let (record, revision) = self
            .store
            .sandbox_connection_target(self.owner, self.sandbox, req.id)
            .await
            .map_err(|_| invalid_request())?;
        let spec = binding(&record).map_err(|_| invalid_request())?;
        if !policy.allowed(mode, &record.host)
            || !spec
                .matches(
                    Scheme::Https,
                    &record.host,
                    443,
                    req.method.as_str(),
                    &req.path,
                )
                .unwrap_or(false)
        {
            return Err(invalid_request());
        }
        let mut data = vec![0u8; req.length];
        io.read_exact(&mut data).await?;
        let addrs = tokio::net::lookup_host((record.host.as_str(), 443))
            .await?
            .filter(|s| s.is_ipv4())
            .collect::<Vec<_>>();
        if addrs.is_empty() || addrs.iter().any(|s| !network::public(floor, *s)) {
            return Err(invalid_request());
        }
        let ip = addrs[0].ip();
        let identity = RequestIdentity {
            sandbox_id: self.sandbox,
            scheme: Scheme::Https,
            host: record.host.clone(),
            port: 443,
            destination: ip,
            tls_server_name: Some(record.host.clone()),
            method: req.method,
            path_and_query: req.path,
        };
        let broker = Broker::new(Arc::new(Authority {
            source: self.clone(),
            caller,
            policy,
            mode,
            record,
            revision,
            ip,
            epoch: Uuid::new_v4(),
        }));
        let mut reply = broker
            .forward(BoundRequest {
                identity,
                headers: req.headers,
                body: Box::pin(stream::iter([Ok(Bytes::from(data))])),
            })
            .await
            .map_err(|_| invalid_request())?;
        // Buffer a bounded response until the verified body has finished.
        // An interrupted upstream must never turn into local HTTP success.
        if reply.status.is_redirection() || reply.status.is_informational() {
            return Err(invalid_request());
        }
        let mut data = Vec::new();
        while let Some(chunk) = reply.body.next().await {
            let chunk = chunk.map_err(|_| invalid_request())?;
            if data.len().saturating_add(chunk.len()) > 8 * 1024 * 1024 {
                return Err(invalid_request());
            }
            data.extend_from_slice(&chunk);
        }
        let mime = reply
            .headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream");
        let response = format!(
            "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n",
            reply.status,
            mime,
            data.len()
        );
        io.write_all(response.as_bytes()).await?;
        io.write_all(&data).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_handles_one_canonical_local_request() {
        let id = Uuid::new_v4();
        let url = local_url(&id);
        let host = &url[7..];
        let head = format!(
            "POST {url}/v1/tasks?t=1 HTTP/1.1\r\nHost: {host}\r\nContent-Length: 4\r\nContent-Type: application/json\r\n"
        );
        let input = parse(&(head.clone() + "\r\n")).unwrap();
        assert_eq!(input.id, id);
        assert_eq!(input.path, "/v1/tasks?t=1");
        assert_eq!(input.headers.len(), 1);
        for bad in [
            "Transfer-Encoding: chunked",
            "Content-Length: 5",
            "Host: example.org",
            " content-length: 8",
            "Authorization: Bearer ignored",
            "Upgrade: websocket",
        ] {
            assert!(parse(&format!("{head}{bad}\r\n\r\n")).is_err());
        }
    }
}
