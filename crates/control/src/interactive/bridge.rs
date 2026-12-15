use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use hyper::Method;
use std::sync::atomic::Ordering;
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

type Failure = Box<dyn std::error::Error + Send + Sync>;
const BOOT: &str = r#"<!DOCTYPE html><meta charset="utf-8"><title>GoldenHoop</title>
<body>GoldenHoop…<script>
(async()=>{const key=location.hash.slice(1);history.replaceState(null,"","/_goldenhoop/open");
try{const res=await fetch("/_goldenhoop/session",{method:"POST",headers:{"X-GoldenHoop-Preview":key}});
if(res.status===204){location.replace("/");return}}catch{}
document.body.textContent="Preview expired. Open the app again from GoldenHoop."})();
</script>"#;

impl Session {
    pub(super) async fn route(
        self: Arc<Self>,
        mut req: Request<Incoming>,
    ) -> Result<Response, Failure> {
        let h = req.headers();
        let forbidden = || Ok(StatusCode::FORBIDDEN.into_response());
        if self.expires <= Utc::now()
            || self.cancelled.has_changed().is_err()
            || h.get(header::HOST)
                .is_none_or(|v| v.as_bytes() != self.authority.as_bytes())
            || h.get_all(header::HOST).iter().count() != 1
            || h.get_all(header::ORIGIN)
                .iter()
                .any(|v| v.as_bytes() != self.origin.as_bytes())
            || h.contains_key("service-worker")
            || req.method() == Method::CONNECT
            || req.uri().authority().is_some()
            || !req.uri().path().starts_with('/')
            || req.uri().path().starts_with("//")
        {
            return forbidden();
        }
        if req.uri().path() == "/_goldenhoop/open" && req.method() == Method::GET {
            return Ok(axum::response::Html(BOOT).into_response());
        }
        if h.get("sec-fetch-site")
            .is_some_and(|v| v != "same-origin" && v != "none")
        {
            return forbidden();
        }
        if req.uri().path() == "/_goldenhoop/session" {
            if req.method() != Method::POST
                || !h.contains_key(header::ORIGIN)
                || !h
                    .get("x-goldenhoop-preview")
                    .is_some_and(|v| bool::from(self.bootstrap.as_bytes().ct_eq(v.as_bytes())))
                || self.claimed.swap(true, Ordering::AcqRel)
            {
                return forbidden();
            }
            let secure = if self.origin.starts_with("https:") {
                "; Secure"
            } else {
                ""
            };
            let max_age = (self.expires - Utc::now()).num_seconds().max(1);
            let value = format!(
                "{}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}{secure}",
                self.cookie.as_str()
            );
            return Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, value)]).into_response());
        }
        if !self.claimed.load(Ordering::Acquire)
            || !h
                .get_all(header::COOKIE)
                .iter()
                .filter_map(|v| v.to_str().ok())
                .flat_map(|v| v.split(';'))
                .any(|v| bool::from(self.cookie.as_bytes().ct_eq(v.trim().as_bytes())))
        {
            return forbidden();
        }
        let ws = h
            .get(header::UPGRADE)
            .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"websocket"));
        if ws && (req.method() != Method::GET || !h.contains_key(header::ORIGIN)) {
            return forbidden();
        }
        let upgrade = ws.then(|| hyper::upgrade::on(&mut req));
        let permit = self.permits.clone().try_acquire_owned()?;
        let path = req.uri().path().to_owned();
        let h = req.headers_mut();
        for k in [
            header::COOKIE,
            header::AUTHORIZATION,
            header::PROXY_AUTHORIZATION,
            header::REFERER,
            header::FORWARDED,
            header::CONNECTION,
            header::UPGRADE,
            header::TE,
            header::TRAILER,
            header::EXPECT,
        ] {
            h.remove(k);
        }
        let remove: Vec<_> = h
            .keys()
            .filter(|k| {
                let name = k.as_str();
                name.starts_with("x-goldenhoop-")
                    || name.starts_with("x-forwarded-")
                    || matches!(name, "x-real-ip" | "proxy-connection" | "x-api-key")
            })
            .cloned()
            .collect();
        for k in remove {
            h.remove(k);
        }
        self.app_cookies.send(&path, h);
        h.insert(header::HOST, format!("localhost:{}", self.port).parse()?);
        if h.contains_key(header::ORIGIN) {
            h.insert(
                header::ORIGIN,
                format!("http://localhost:{}", self.port).parse()?,
            );
        }
        if ws {
            h.insert(header::CONNECTION, "upgrade".parse()?);
            h.insert(header::UPGRADE, "websocket".parse()?);
        } else {
            h.insert(header::CONNECTION, "close".parse()?);
        }
        let PreviewResponse::Opened { stream } = self
            .backend
            .rpc(PreviewRequest::Open { port: self.port })
            .await
            .map_err(|_| "open refused")?
        else {
            return Err("invalid channel".into());
        };
        let (a, b) = tokio::io::duplex(65536);
        let session = self.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let mut stop = session.cancelled.clone();
            tokio::select! {biased;_=stop.changed()=>{},_=relay_bytes(&*session.backend,stream,b)=>{}}
            let _ = timeout(
                Duration::from_secs(6),
                session.backend.rpc(PreviewRequest::Close { stream }),
            )
            .await;
        });
        let (mut sender, driver) = hyper::client::conn::http1::handshake(TokioIo::new(a)).await?;
        tokio::spawn(driver.with_upgrades());
        let mut res = sender.send_request(req).await?;
        if res.status() == StatusCode::SWITCHING_PROTOCOLS {
            let Some(client) = upgrade else {
                return forbidden();
            };
            if !res
                .headers()
                .get(header::UPGRADE)
                .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"websocket"))
            {
                return forbidden();
            }
            let app = hyper::upgrade::on(&mut res);
            let mut stop = self.cancelled.clone();
            tokio::spawn(async move {
                let bridge = async {
                    if let Ok((left, right)) = tokio::try_join!(client, app) {
                        let _ = tokio::io::copy_bidirectional(
                            &mut TokioIo::new(left),
                            &mut TokioIo::new(right),
                        )
                        .await;
                    }
                };
                tokio::select! {biased;_=stop.changed()=>{},_=bridge=>{}}
            });
        }
        let h = res.headers_mut();
        self.app_cookies.receive(&path, h, self.expires);
        // Never let an application mutate state or navigation policy of the console.
        for k in [
            "set-cookie",
            "clear-site-data",
            "service-worker-allowed",
            "alt-svc",
            "strict-transport-security",
            "report-to",
            "reporting-endpoints",
            "nel",
            "www-authenticate",
            "proxy-authenticate",
            "access-control-allow-origin",
            "access-control-allow-credentials",
            "referrer-policy",
            "cache-control",
            "cross-origin-opener-policy",
            "x-content-type-options",
        ] {
            h.remove(k);
        }
        if let Some(location) = h
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
        {
            for host in ["localhost", "127.0.0.1", "0.0.0.0"] {
                if let Some(path) = location.strip_prefix(&format!("http://{host}:{}/", self.port))
                {
                    h.insert(header::LOCATION, format!("{}/{path}", self.origin).parse()?);
                    break;
                }
            }
        }
        Ok(res.map(Body::new))
    }
}

/// Relay this already-authorized stream until EOF. The caller owns cancellation and closure.
pub async fn relay_bytes(
    backend: &dyn Backend,
    stream: Uuid,
    mut socket: DuplexStream,
) -> Result<(), Failure> {
    let mut buf = [0u8; 65536];
    let mut sequence = 0;
    let mut delay = Duration::from_millis(1);
    loop {
        let count = match timeout(delay, socket.read(&mut buf)).await {
            Ok(Ok(0)) => return Ok(()),
            Ok(result) => result?,
            Err(_) => 0,
        };
        sequence += 1;
        let req = PreviewRequest::Exchange {
            stream,
            sequence,
            data_base64: STANDARD.encode(&buf[..count]),
        };
        let PreviewResponse::Data {
            sequence: seen,
            data_base64,
            eof,
        } = backend
            .rpc(req)
            .await
            .map_err(|_| "preview exchange failed")?
        else {
            return Err("invalid response".into());
        };
        if sequence != seen {
            return Err("out-of-order preview data".into());
        }
        let bytes = STANDARD.decode(data_base64)?;
        socket.write_all(&bytes).await?;
        if eof {
            return Ok(());
        }
        delay = if count == 0 && bytes.is_empty() {
            (delay * 2).min(Duration::from_millis(150))
        } else {
            Duration::from_millis(1)
        };
    }
}
