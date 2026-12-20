//! Each application gets its own bounded, temporary browser origin. Only the
//! sandbox agent may select the other end of a stream. No host port forwards.
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, Utc};
use goldenhoop_protocol::{
    ApiError, CreatePreviewLink, ErrorCode, InteractivePreview, PreviewAccess, PreviewRequest,
    PreviewResponse,
};
use hyper::{body::Incoming, service::service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::{
    collections::HashMap,
    convert::Infallible,
    net::Ipv4Addr,
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{Semaphore, watch},
    time::{sleep, timeout},
};
use tokio_rustls::TlsAcceptor;
use uuid::Uuid;
use zeroize::Zeroizing;
mod bridge;
pub use bridge::relay_bytes;
mod cookies;
#[cfg(test)]
mod tests;

#[async_trait::async_trait]
/// The authorized issuing principal and sandbox are fixed for the lifetime of a preview.
pub trait Backend: Send + Sync {
    /// Reserve shared capacity before returning a link. Standalone listeners
    /// keep their own safety limits when no control plane is attached.
    async fn admit(&self, _ttl: i64) -> Result<bool, ApiError> {
        Ok(false)
    }
    async fn rpc(&self, request: PreviewRequest) -> Result<PreviewResponse, ApiError>;
    async fn valid(&self) -> bool;
}
/// One registry per serving API or TLS gateway. Dropping the registry closes all listeners.
pub struct Hub {
    bind: Ipv4Addr,
    tls: Option<TlsAcceptor>,
    allows: Arc<dyn Fn(Ipv4Addr) -> bool + Send + Sync>,
    sessions: Mutex<HashMap<Uuid, Lease>>,
}
struct Lease {
    sandbox: Uuid,
    owner: Option<Uuid>,
    port: u16,
    expires: DateTime<Utc>,
    cancel: watch::Sender<()>,
}
impl Lease {
    fn visible(&self, sandbox: Uuid, owner: Option<Uuid>) -> bool {
        self.sandbox == sandbox && (owner.is_none() || owner == self.owner)
    }
}
struct Session {
    backend: Arc<dyn Backend>,
    authority: String,
    origin: String,
    port: u16,
    bootstrap: Zeroizing<String>,
    cookie: Zeroizing<String>,
    app_cookies: cookies::Cookies,
    claimed: AtomicBool,
    expires: DateTime<Utc>,
    permits: Arc<Semaphore>,
    cancelled: watch::Receiver<()>,
}
fn nonce() -> Zeroizing<String> {
    Zeroizing::new(format!(
        "{}{}",
        Uuid::new_v4().simple(),
        Uuid::new_v4().simple()
    ))
}
fn unavailable() -> ApiError {
    ApiError::new(
        ErrorCode::BackendUnavailable,
        "interactive preview unavailable",
    )
}
impl Hub {
    /// Create an HTTP registry reachable only from the API machine.
    pub fn loopback() -> Self {
        Self::new(Ipv4Addr::LOCALHOST, None, |ip| ip.is_loopback())
    }
    /// Use the gateway's certificate and source IP policy. Remote plaintext is refused at issuance.
    pub fn new(
        bind: Ipv4Addr,
        tls: Option<TlsAcceptor>,
        allows: impl Fn(Ipv4Addr) -> bool + Send + Sync + 'static,
    ) -> Self {
        Self {
            bind,
            tls,
            allows: Arc::new(allows),
            sessions: Default::default(),
        }
    }
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, HashMap<Uuid, Lease>>, ApiError> {
        let mut map = self.sessions.lock().map_err(|_| unavailable())?;
        map.retain(|_, v| v.expires > Utc::now() && !v.cancel.is_closed());
        Ok(map)
    }
    /// Return unexpired lease metadata without bootstrap credentials. None denotes the administrator.
    pub fn list(&self, sandbox: Uuid, owner: Option<Uuid>) -> Result<Vec<PreviewAccess>, ApiError> {
        let mut values: Vec<_> = self
            .lock()?
            .iter()
            .filter(|(_, v)| v.visible(sandbox, owner))
            .map(|(id, v)| PreviewAccess {
                id: *id,
                port: v.port,
                expires_at: v.expires,
            })
            .collect();
        values.sort_by_key(|x| x.expires_at);
        Ok(values)
    }
    /// Revoke one owned grant and signal its listener, streams and active WebSockets to close.
    pub fn revoke(&self, sandbox: Uuid, owner: Option<Uuid>, link: Uuid) -> Result<(), ApiError> {
        let mut map = self.lock()?;
        if !map.get(&link).is_some_and(|v| v.visible(sandbox, owner)) {
            return Err(ApiError::new(
                ErrorCode::NotFound,
                "preview unavailable or expired",
            ));
        }
        map.remove(&link);
        Ok(())
    }
    /// Verify the workload port and issue one new browser grant. Repeating this call creates a new lease.
    pub async fn issue(
        &self,
        sandbox: Uuid,
        owner: Option<Uuid>,
        limit: DateTime<Utc>,
        spec: CreatePreviewLink,
        backend: Arc<dyn Backend>,
    ) -> Result<InteractivePreview, ApiError> {
        if spec.port < 1024
            || matches!(spec.port, 5900 | 31808 | 31809)
            || !(1..=600).contains(&spec.ttl_seconds)
        {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "expected an application port and a lifetime of 1..600 seconds",
            ));
        }
        if !(self.bind.is_loopback() || self.tls.is_some()) || !backend.valid().await {
            return Err(unavailable());
        }
        if !matches!(backend.rpc(PreviewRequest::Ports).await?,PreviewResponse::Ports{ports} if ports.contains(&spec.port))
        {
            return Err(ApiError::new(
                ErrorCode::NotFound,
                "application port is not listening",
            ));
        }
        let listener = TcpListener::bind((self.bind, 0))
            .await
            .map_err(|_| unavailable())?;
        let authority = listener
            .local_addr()
            .map_err(|_| unavailable())?
            .to_string();
        let id = Uuid::new_v4();
        let (scheme, prefix) = if self.tls.is_some() {
            ("https", "__Host-")
        } else {
            ("http", "")
        };
        let origin = format!("{scheme}://{authority}");
        let expires_at = limit.min(Utc::now() + chrono::Duration::seconds(spec.ttl_seconds.into()));
        let lifetime = (expires_at - Utc::now())
            .to_std()
            .map_err(|_| unavailable())?;
        let (cancel, cancelled) = watch::channel(());
        let bootstrap = nonce();
        let url = format!("{origin}/_goldenhoop/open#{}", bootstrap.as_str());
        let cookie = Zeroizing::new(format!(
            "{prefix}ghlive-{}={}",
            id.simple(),
            nonce().as_str()
        ));
        let (shutdown, signal) = watch::channel(());
        let shared = backend
            .admit((expires_at - Utc::now()).num_seconds().max(0) + 1)
            .await?;
        let live = Arc::new(Session {
            backend,
            authority,
            origin,
            port: spec.port,
            bootstrap,
            cookie,
            app_cookies: Default::default(),
            claimed: AtomicBool::new(false),
            expires: expires_at,
            permits: Arc::new(Semaphore::new(16)),
            cancelled: signal,
        });
        let mut map = self.lock()?;
        if !shared
            && (map.len() >= 64 || map.values().filter(|v| v.sandbox == sandbox).count() >= 8)
        {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "interactive preview limit reached",
            ));
        }
        map.insert(
            id,
            Lease {
                sandbox,
                owner,
                port: spec.port,
                expires: expires_at,
                cancel,
            },
        );
        let tls = self.tls.clone();
        let allows = self.allows.clone();
        tokio::spawn(async move {
            let mut stop = cancelled;
            let check = async {
                loop {
                    sleep(Duration::from_secs(2)).await;
                    if !matches!(
                        timeout(Duration::from_secs(6), live.backend.valid()).await,
                        Ok(true)
                    ) {
                        break;
                    }
                }
            };
            let serve = async {
                let slots = Arc::new(Semaphore::new(32));
                while let Ok((socket, addr)) = listener.accept().await {
                    let std::net::IpAddr::V4(ip) = addr.ip() else {
                        continue;
                    };
                    if !allows(ip) {
                        continue;
                    }
                    let Ok(slot) = slots.clone().try_acquire_owned() else {
                        continue;
                    };
                    let preview = live.clone();
                    let tls = tls.clone();
                    let _ = socket.set_nodelay(true);
                    tokio::spawn(async move {
                        let _slot = slot;
                        let mut revoked = preview.cancelled.clone();
                        let connection = async {
                            if let Some(acceptor) = tls {
                                if let Ok(Ok(io)) =
                                    timeout(Duration::from_secs(8), acceptor.accept(socket)).await
                                {
                                    preview.serve(io).await
                                }
                            } else {
                                preview.serve(socket).await
                            }
                        };
                        tokio::select! {biased;_=revoked.changed()=>{},_=connection=>{}}
                    });
                }
            };
            tokio::select! {_=stop.changed()=>{},_=sleep(lifetime)=>{},_=check=>{},_=serve=>{}}
            drop(shutdown);
        });
        Ok(InteractivePreview {
            id,
            expires_at,
            url,
        })
    }
}
impl Session {
    async fn serve<T>(self: Arc<Self>, socket: T)
    where
        T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let _ = hyper::server::conn::http1::Builder::new()
            .timer(TokioTimer::new())
            .header_read_timeout(Duration::from_secs(15))
            .serve_connection(
                TokioIo::new(socket),
                service_fn(move |req| self.clone().handle(req)),
            )
            .with_upgrades()
            .await;
    }
    async fn handle(self: Arc<Self>, req: Request<Incoming>) -> Result<Response, Infallible> {
        let mut res = match timeout(Duration::from_secs(30), self.route(req)).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => StatusCode::BAD_GATEWAY.into_response(),
            Err(_) => StatusCode::GATEWAY_TIMEOUT.into_response(),
        };
        let h = res.headers_mut();
        for (k, v) in [
            (header::CACHE_CONTROL, "no-store"),
            (header::REFERRER_POLICY, "no-referrer"),
            (
                header::CONTENT_SECURITY_POLICY,
                "frame-ancestors 'none'; worker-src 'self' blob:; object-src 'none'",
            ),
            (
                header::HeaderName::from_static("cross-origin-opener-policy"),
                "same-origin",
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ] {
            h.append(k, header::HeaderValue::from_static(v));
        }
        Ok(res)
    }
}
