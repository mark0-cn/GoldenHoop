//! TLS entry point for explicitly registered loopback installations. A
//! dedicated administrator login can access the configured set. Direct
//! installation credentials are never valid for cross-instance requests.
use crate::plane as unified;
use axum::{
    Json, Router,
    body::Body,
    http::{HeaderMap, HeaderValue, Method, Request, StatusCode, Uri, header},
    response::{IntoResponse, Redirect, Response},
};
use hyper::{body::Incoming, upgrade};
use hyper_util::rt::{TokioIo, TokioTimer};
use ipnet::Ipv4Net;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    convert::Infallible,
    net::{Ipv4Addr, SocketAddrV4},
    path::Path,
    sync::Arc,
    time::Duration,
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{OwnedSemaphorePermit, Semaphore},
    time::timeout,
};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{
        self,
        pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    },
};
use tower::ServiceExt;

pub(crate) type Error = Box<dyn std::error::Error>;
pub(crate) const FORBIDDEN: StatusCode = StatusCode::FORBIDDEN;
pub(crate) const OFFLINE: StatusCode = StatusCode::BAD_GATEWAY;
pub(crate) const START: Duration = Duration::from_secs(10);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    pub(crate) bind: SocketAddrV4,
    pub(crate) clients: Vec<Ipv4Net>,
    pub(crate) instances: Vec<Instance>,
    #[serde(default)]
    pub(crate) unified: Option<unified::Unified>,
    #[serde(skip)]
    pub(crate) live: Option<goldenhoop_control::interactive::Hub>,
    #[serde(skip)]
    pub(crate) dev: Option<unified::development::Hub>,
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Kind {
    Control,
    Cluster,
    Desktop,
    Sandbox,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Instance {
    pub(crate) kind: Kind,
    pub(crate) port: u16,
}

impl Config {
    fn validate(&self) -> Result<(), Error> {
        let mut ports = HashSet::new();
        if !self.bind.ip().is_private()
            || self.bind.port() == 0
            || self.clients.is_empty()
            || self.clients.len() > 64
            || self.clients.iter().any(|net| {
                !net.network().is_private()
                    || !net.broadcast().is_private()
                    || net.network().octets()[0] != net.broadcast().octets()[0]
            })
            || self.instances.is_empty()
            || self.instances.len() > 32
            || self
                .instances
                .iter()
                .any(|i| i.port < 1024 || !ports.insert(i.port))
        {
            return Err("expected a private HTTPS address, private client networks and unique local API ports".into());
        }
        if self.instances.iter().any(|i| i.kind == Kind::Control)
            && (self.instances.len() != 1 || self.unified.is_some())
        {
            return Err("a control plane must be the sole gateway target".into());
        }
        if let Some(group) = &self.unified {
            group.validate(self)?;
        }
        Ok(())
    }

    fn authority(&self) -> String {
        if self.bind.port() == 443 {
            self.bind.ip().to_string()
        } else {
            self.bind.to_string()
        }
    }

    fn permits(&self, ip: Ipv4Addr) -> bool {
        self.clients.iter().any(|n| n.contains(&ip))
    }

    // Reject ambiguous authorities and cross-origin requests before translating
    // a verified browser origin to the pinned local desktop origin.
    fn check(&self, req: &Request<Incoming>) -> Result<(), StatusCode> {
        if req.uri().scheme().is_some()
            || req.uri().authority().is_some()
            || req.method() == Method::CONNECT
        {
            return Err(FORBIDDEN);
        }
        self.check_headers(req.headers())
    }

    fn check_headers(&self, h: &HeaderMap) -> Result<(), StatusCode> {
        let authority = self.authority();
        let mut hosts = h.get_all(header::HOST).iter();
        if hosts
            .next()
            .is_none_or(|v| v.as_bytes() != authority.as_bytes())
            || hosts.next().is_some()
        {
            return Err(FORBIDDEN);
        }
        let mut origins = h.get_all(header::ORIGIN).iter();
        if let Some(origin) = origins.next()
            && (origin.as_bytes() != format!("https://{authority}").as_bytes()
                || origins.next().is_some())
        {
            return Err(FORBIDDEN);
        }
        if h.get_all(header::AUTHORIZATION).iter().count() > 1 {
            return Err(FORBIDDEN);
        }
        Ok(())
    }

    fn destination<'a>(&self, path: &'a str) -> Option<(&Instance, &'a str)> {
        let (port, rest) = path.strip_prefix("/i/")?.split_once('/')?;
        let instance = self.instances.iter().find(|i| i.port.to_string() == port)?;
        if rest.split('/').any(|s| matches!(s, "." | ".."))
            || rest.contains('\\')
            || rest.starts_with('/')
        {
            return None;
        }
        Some((instance, rest))
    }

    async fn route(
        &self,
        mut req: Request<Incoming>,
        ui: Router,
        limit: Arc<Semaphore>,
    ) -> Result<Response, StatusCode> {
        self.check(&req)?;
        // Cookies are shared across ports. Strip only preview credentials.
        if req.headers().contains_key(header::COOKIE) {
            let mut values = Vec::new();
            for v in req.headers().get_all(header::COOKIE) {
                for part in v.to_str().map_err(|_| FORBIDDEN)?.split(';').map(str::trim) {
                    if !part.starts_with("__Host-ghlive-") {
                        values.push(part)
                    }
                }
            }
            let rest = values.join("; ");
            req.headers_mut().remove(header::COOKIE);
            if !rest.is_empty() {
                req.headers_mut()
                    .insert(header::COOKIE, rest.parse().map_err(|_| FORBIDDEN)?);
            }
        }
        let path = req.uri().path().to_owned();
        if let [target] = self.instances.as_slice()
            && target.kind == Kind::Control
        {
            // No credentials, worker inventory, placement or database at this edge.
            if path.starts_with("/i/")
                || path.starts_with("/internal/")
                || req.headers().contains_key("x-goldenhoop-grant")
            {
                return Err(FORBIDDEN);
            }
            if matches!(path.as_str(), "/" | "/console") {
                return Ok(Redirect::temporary("/console/").into_response());
            }
            if path == "/console/instances.json" {
                return Ok((
                    [(header::CACHE_CONTROL, "no-store")],
                    Json(serde_json::json!({"unified":true,"accounts":true})),
                )
                    .into_response());
            }
            let parts = path.trim_start_matches('/').split('/').collect::<Vec<_>>();
            if let ["v1", "sandboxes", id, "interactive-previews", rest @ ..] = parts.as_slice() {
                return unified::shared::preview(
                    self.live.as_ref().ok_or(OFFLINE)?,
                    req.map(Body::new),
                    target.port,
                    id,
                    rest,
                )
                .await;
            }
            return forward(req.map(Body::new), target, limit, None, false).await;
        }
        if let Some(group) = &self.unified
            && !path.starts_with("/i/")
        {
            if matches!(path.as_str(), "/" | "/console") {
                return Ok(Redirect::temporary("/console/").into_response());
            }
            if path == "/desktop" {
                return Ok(Redirect::temporary("/desktop/").into_response());
            }
            if path == "/console/instances.json" {
                return Ok((
                    [(header::CACHE_CONTROL, "no-store")],
                    Json(serde_json::json!({"unified":true})),
                )
                    .into_response());
            }
            // Both entry points must start new desktops with the same, current
            // browser implementation while existing guest images stay pinned.
            if path == "/desktop/provision.js"
                && self.instances.iter().any(|i| i.kind == Kind::Desktop)
            {
                *req.uri_mut() = Uri::from_static("/console/provision.js");
            }
            if req.uri().path().starts_with("/console/") || viewer_asset(&path) {
                return Ok(ui
                    .oneshot(req.map(Body::new))
                    .await
                    .unwrap_or_else(|never| match never {}));
            }
            return group.route(self, req.map(Body::new), limit).await;
        }
        if matches!(
            path.as_str(),
            "/" | "/console" | "/console/" | "/desktop" | "/desktop/"
        ) {
            let desktop = path.starts_with("/desktop");
            let item = self
                .instances
                .iter()
                .find(|i| !desktop || i.kind == Kind::Desktop)
                .ok_or(StatusCode::NOT_FOUND)?;
            let suffix = if desktop { "desktop/" } else { "console/" };
            return Ok(Redirect::temporary(&format!("/i/{}/{suffix}", item.port)).into_response());
        }
        let (instance, rest) = self.destination(&path).ok_or(StatusCode::NOT_FOUND)?;
        if rest.is_empty() || rest == "console" || rest == "desktop" {
            let suffix = if rest == "desktop" {
                "desktop/"
            } else {
                "console/"
            };
            return Ok(
                Redirect::temporary(&format!("/i/{}/{suffix}", instance.port)).into_response(),
            );
        }
        if rest == "console/instances.json" && req.method() == Method::GET {
            return Ok(
                ([(header::CACHE_CONTROL, "no-store")], Json(&self.instances)).into_response(),
            );
        }
        let query = req
            .uri()
            .query()
            .map(|s| format!("?{s}"))
            .unwrap_or_default();
        *req.uri_mut() = format!("/{rest}{query}")
            .parse::<Uri>()
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        if instance.kind == Kind::Desktop && rest == "desktop/provision.js" {
            *req.uri_mut() = Uri::from_static("/console/provision.js");
        }
        if req.uri().path().starts_with("/console/") || viewer_asset(req.uri().path()) {
            let response = ui
                .oneshot(req.map(Body::new))
                .await
                .unwrap_or_else(|never| match never {});
            return Ok(response);
        }
        if !(rest.starts_with("v1/")
            || matches!(rest, "readyz" | "livez" | "healthz")
            || instance.kind == Kind::Desktop
                && (rest.starts_with("desktop/") || rest.starts_with("desktop-assets/")))
        {
            return Err(StatusCode::NOT_FOUND);
        }
        let admin = self
            .unified
            .as_ref()
            .filter(|u| u.authenticated(req.headers()));
        let member = admin
            .map(|u| u.member(instance.port).ok_or(OFFLINE))
            .transpose()?;
        forward(req.map(Body::new), instance, limit, member, true).await
    }
}

fn viewer_asset(path: &str) -> bool {
    matches!(
        path.rsplit('/').next(),
        Some("viewer" | "viewer.js" | "viewer.css" | "recorder.js")
    ) && path.starts_with("/v1/workspaces/")
        && path.contains("/desktop/")
}

fn sanitize(headers: &mut HeaderMap, websocket: bool) {
    let names: Vec<_> = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(','))
        .map(|s| s.trim().to_owned())
        .collect();
    for name in names {
        headers.remove(name);
    }
    for name in [
        "connection",
        "upgrade",
        "keep-alive",
        "proxy-authenticate",
        "proxy-authorization",
        "proxy-connection",
        "te",
        "trailer",
        "transfer-encoding",
        "forwarded",
        "x-forwarded-for",
        "x-forwarded-host",
        "x-forwarded-proto",
        "x-real-ip",
    ] {
        headers.remove(name);
    }
    if websocket {
        headers.insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
        headers.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    }
}

fn scope_cookie(headers: &mut HeaderMap, port: u16) -> Result<(), StatusCode> {
    let mut cookies = headers.get_all(header::SET_COOKIE).iter();
    let Some(value) = cookies.next() else {
        return Ok(());
    };
    let cookie = value.to_str().map_err(|_| OFFLINE)?;
    if cookies.next().is_some()
        || !cookie.starts_with("goldenhoop_desktop=")
        || !cookie.contains("; Path=/v1/workspaces/")
        || !cookie.contains("; Secure")
    {
        return Err(OFFLINE);
    }
    let scoped = cookie.replacen("; Path=/", &format!("; Path=/i/{port}/"), 1);
    headers.insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&scoped).map_err(|_| OFFLINE)?,
    );
    Ok(())
}

pub(crate) async fn open(
    port: u16,
) -> Result<hyper::client::conn::http1::SendRequest<Body>, StatusCode> {
    let addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
    let stream = timeout(START, TcpStream::connect(addr))
        .await
        .map_err(|_| OFFLINE)?
        .map_err(|_| OFFLINE)?;
    stream.set_nodelay(true).map_err(|_| OFFLINE)?;
    let (sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|_| OFFLINE)?;
    tokio::spawn(async move {
        let _ = conn.with_upgrades().await;
    });
    Ok(sender)
}

pub(crate) async fn forward(
    mut req: Request<Body>,
    instance: &Instance,
    limit: Arc<Semaphore>,
    member: Option<&unified::Member>,
    scoped: bool,
) -> Result<Response, StatusCode> {
    if let Some(m) = member
        && m.direct.is_some()
    {
        return m.direct_request(req).await;
    }
    let addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, instance.port);
    let has_origin = req.headers().contains_key(header::ORIGIN);
    let websocket = req.headers().contains_key(header::UPGRADE);
    if req
        .headers()
        .get_all(header::CONNECTION)
        .iter()
        .any(|value| {
            value.to_str().map_or(true, |s| {
                s.split(',').any(|token| {
                    !matches!(
                        token.trim().to_ascii_lowercase().as_str(),
                        "close" | "upgrade" | "keep-alive"
                    )
                })
            })
        })
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    if websocket
        && (!has_origin
            || req.method() != Method::GET
            || !req.headers()[header::UPGRADE]
                .as_bytes()
                .eq_ignore_ascii_case(b"websocket")
            || !req.uri().path().ends_with("/socket"))
    {
        return Err(FORBIDDEN);
    }
    let client_upgrade = websocket.then(|| upgrade::on(&mut req));
    sanitize(req.headers_mut(), websocket);
    req.headers_mut().insert(
        header::HOST,
        HeaderValue::from_str(&addr.to_string()).map_err(|_| OFFLINE)?,
    );
    if has_origin && matches!(instance.kind, Kind::Desktop | Kind::Control) {
        req.headers_mut().insert(
            header::ORIGIN,
            HeaderValue::from_str(&format!("http://{addr}")).map_err(|_| OFFLINE)?,
        );
    }
    let mut sender = open(instance.port).await?;
    if let Some(m) = member {
        if req.headers().contains_key(header::COOKIE) {
            return Err(FORBIDDEN);
        }
        m.authorize(&mut sender, req.headers_mut()).await?;
    }
    let mut res = timeout(Duration::from_secs(480), sender.send_request(req))
        .await
        .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
        .map_err(|_| OFFLINE)?;
    let switched = res.status() == StatusCode::SWITCHING_PROTOCOLS;
    if switched {
        let client = client_upgrade.ok_or(OFFLINE)?;
        let permit = limit
            .try_acquire_owned()
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let backend = upgrade::on(&mut res);
        tokio::spawn(bridge(client, backend, permit));
    }
    sanitize(res.headers_mut(), switched);
    if scoped {
        scope_cookie(res.headers_mut(), instance.port)?;
    }
    Ok(res.map(Body::new))
}

async fn bridge(
    client: upgrade::OnUpgrade,
    backend: upgrade::OnUpgrade,
    _permit: OwnedSemaphorePermit,
) {
    if let Ok(Ok((a, b))) = timeout(START, async { tokio::try_join!(client, backend) }).await {
        relay(TokioIo::new(a), TokioIo::new(b)).await;
    }
}

// A WebSocket ends on either EOF. Waiting for the opposite half to close
// can strand a desktop lease when a browser tab has already disappeared.
async fn relay<A, B>(a: A, b: B)
where
    A: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    B: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let (mut ar, mut aw) = tokio::io::split(a);
    let (mut br, mut bw) = tokio::io::split(b);
    tokio::select! {
        _=tokio::io::copy(&mut ar,&mut bw)=>(),
        _=tokio::io::copy(&mut br,&mut aw)=>(),
    }
}

fn gateway_error(status: StatusCode) -> Response {
    use goldenhoop_protocol::{ApiError, ErrorCode};
    let (code, detail) = match status {
        StatusCode::UNAUTHORIZED => (
            ErrorCode::Unauthorized,
            "Missing, expired or revoked API credential",
        ),
        StatusCode::FORBIDDEN => (
            ErrorCode::Forbidden,
            "Permission or resource scope does not allow this operation",
        ),
        StatusCode::NOT_FOUND => (ErrorCode::NotFound, "No matching resource or route"),
        StatusCode::CONFLICT => (
            ErrorCode::Conflict,
            "Conflicting request or resource ownership",
        ),
        StatusCode::TOO_MANY_REQUESTS => (ErrorCode::QuotaExceeded, "Request capacity exhausted"),
        StatusCode::GATEWAY_TIMEOUT => (ErrorCode::DeadlineExceeded, "Upstream request timed out"),
        s if s.is_server_error() => (
            ErrorCode::BackendUnavailable,
            "Execution service unavailable",
        ),
        _ => (
            ErrorCode::InvalidRequest,
            "Invalid request or unavailable environment",
        ),
    };
    goldenhoop_control::http::HttpError(ApiError::new(code, detail), Some(status)).into_response()
}

fn tls(cert: &Path, key: &Path) -> Result<TlsAcceptor, Error> {
    let chain = CertificateDer::pem_file_iter(cert)?.collect::<Result<Vec<_>, _>>()?;
    let key = PrivateKeyDer::from_pem_file(key)?;
    let mut cfg = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()?
    .with_no_client_auth()
    .with_single_cert(chain, key)?;
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(cfg)))
}

pub(super) async fn run(
    path: &Path,
    cert: &Path,
    key: &Path,
    check: bool,
    metadata: &crate::Metadata,
) -> Result<(), Error> {
    let config_bytes = zeroize::Zeroizing::new(std::fs::read(path)?);
    let mut config: Config = serde_json::from_slice(&config_bytes)
        .map_err(|_| "invalid protected gateway configuration")?;
    config.validate()?;
    let acceptor = tls(cert, key)?;
    let clients = config.clients.clone();
    config.live = Some(goldenhoop_control::interactive::Hub::new(
        *config.bind.ip(),
        Some(acceptor.clone()),
        move |ip| clients.iter().any(|net| net.contains(&ip)),
    ));
    if check {
        return Ok(());
    }
    if let Some(group) = config.unified.as_mut() {
        group.routing = Some(metadata.open_api().await?);
        if let crate::Metadata::Sqlite(path) = metadata
            && group.has_development()
        {
            config.dev = Some(
                unified::development::Hub::start(path, group.installation(), *config.bind.ip())
                    .await?,
            );
        }
    }
    let listener = TcpListener::bind(config.bind).await?;
    if let Some(group) = config.unified.clone() {
        tokio::spawn(group.reconcile_grants());
    }
    let ui =
        goldenhoop_control::api::console_routes().merge(goldenhoop_control::api::viewer_routes());
    let config = Arc::new(config);
    let limit = Arc::new(Semaphore::new(256));
    loop {
        let (tcp, peer) = listener.accept().await?;
        let std::net::IpAddr::V4(ip) = peer.ip() else {
            continue;
        };
        if !config.permits(ip) {
            continue;
        }
        let Ok(permit) = limit.clone().try_acquire_owned() else {
            continue;
        };
        let (acceptor, config, ui, limit) =
            (acceptor.clone(), config.clone(), ui.clone(), limit.clone());
        tokio::spawn(async move {
            let _permit = permit;
            if tcp.set_nodelay(true).is_err() {
                return;
            }
            let Ok(Ok(stream)) = timeout(START, acceptor.accept(tcp)).await else {
                return;
            };
            let handler = hyper::service::service_fn(move |req| {
                let (config, ui, limit) = (config.clone(), ui.clone(), limit.clone());
                async move {
                    let reply = config
                        .route(req, ui, limit)
                        .await
                        .unwrap_or_else(gateway_error);
                    Ok::<_, Infallible>(reply)
                }
            });
            let _ = hyper::server::conn::http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(Duration::from_secs(30))
                .serve_connection(TokioIo::new(stream), handler)
                .with_upgrades()
                .await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn browser_half_close_releases_the_backend() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (mut browser, a) = tokio::io::duplex(256);
        let (mut server, b) = tokio::io::duplex(256);
        let job = tokio::spawn(relay(a, b));
        browser.write_all(b"hi").await.unwrap();
        let mut buf = [0; 2];
        server.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"hi");
        browser.shutdown().await.unwrap();
        timeout(Duration::from_secs(1), job).await.unwrap().unwrap();
        assert_eq!(server.read(&mut buf).await.unwrap(), 0);
    }
    fn fixture() -> Config {
        Config {
            bind: "192.168.3.2:443".parse().unwrap(),
            clients: vec!["10.2.3.4/32".parse().unwrap()],
            unified: None,
            live: None,
            dev: None,
            instances: vec![Instance {
                port: 17892,
                kind: Kind::Desktop,
            }],
        }
    }

    #[test]
    fn private_addresses_and_fixed_destinations() {
        let mut c = fixture();
        assert!(c.validate().is_ok());
        assert!(c.permits("10.2.3.4".parse().unwrap()));
        assert!(!c.permits("10.2.3.5".parse().unwrap()));
        assert!(c.destination("/i/17892/console/").is_some());
        for path in [
            "/i/22/",
            "/i/17893/v1/sandboxes",
            "/i/17892//foo",
            "/i/17892/../x",
            "/i/017892/v1/audit",
        ] {
            assert!(c.destination(path).is_none());
        }
        c.clients = vec!["0.0.0.0/0".parse().unwrap()];
        assert!(c.validate().is_err());
        c = fixture();
        c.bind = "0.0.0.0:443".parse().unwrap();
        assert!(c.validate().is_err());
        c = fixture();
        c.instances.push(Instance {
            port: 17892,
            kind: Kind::Cluster,
        });
        assert!(c.validate().is_err());
    }
    #[test]
    fn exact_authority_and_origin_before_forwarding() {
        let c = fixture();
        let mut h = HeaderMap::new();
        h.insert(header::HOST, HeaderValue::from_static("192.168.3.2"));
        assert!(c.check_headers(&h).is_ok());
        h.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://192.168.3.2"),
        );
        assert!(c.check_headers(&h).is_ok());
        h.append(
            header::ORIGIN,
            HeaderValue::from_static("https://192.168.3.2"),
        );
        assert!(c.check_headers(&h).is_err());
        h.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://192.168.3.2"),
        );
        assert!(c.check_headers(&h).is_err());
        h.remove(header::ORIGIN);
        h.insert(header::HOST, HeaderValue::from_static("192.168.3.3"));
        assert!(c.check_headers(&h).is_err());
    }
    #[test]
    fn desktop_cookie_remains_secure_and_instance_scoped() {
        let mut h = HeaderMap::new();
        h.insert(header::SET_COOKIE,HeaderValue::from_static("goldenhoop_desktop=test; Path=/v1/workspaces/a/socket; HttpOnly; SameSite=Strict; Secure"));
        scope_cookie(&mut h, 17892).unwrap();
        assert_eq!(
            h[header::SET_COOKIE],
            "goldenhoop_desktop=test; Path=/i/17892/v1/workspaces/a/socket; HttpOnly; SameSite=Strict; Secure"
        );
        h.insert(
            header::SET_COOKIE,
            HeaderValue::from_static("other=test; Path=/"),
        );
        assert!(scope_cookie(&mut h, 17892).is_err());
    }
}
