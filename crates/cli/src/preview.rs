//! A revocable, per-port loopback origin. The sandbox only sees HTTP bytes
//! over its agent channel, never the client credential or a host socket.
use super::*;
use bytes::Bytes;
use http_body_util::{BodyExt, Full, combinators::UnsyncBoxBody};
use hyper::{Request, Response, StatusCode, body::Incoming, header, service::service_fn};
use hyper_util::rt::TokioIo;
use std::{convert::Infallible, sync::Arc};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, DuplexStream},
    sync::{Semaphore, watch},
    task::JoinSet,
};

type ResponseBody = UnsyncBoxBody<Bytes, hyper::Error>;
type Failure = Box<dyn std::error::Error + Send + Sync>;

#[derive(Clone)]
struct Preview {
    client: Client,
    sandbox: Uuid,
    port: u16,
    host: String,
    permits: Arc<Semaphore>,
    revoked: watch::Receiver<bool>,
}

fn failure(status: StatusCode) -> Response<ResponseBody> {
    let body = Full::new(Bytes::from_static(b"GoldenHoop preview unavailable"))
        .map_err(|never| match never {})
        .boxed_unsync();
    let mut reply = Response::new(body);
    *reply.status_mut() = status;
    reply
}

async fn pipe(
    client: &Client,
    sandbox: Uuid,
    stream: Uuid,
    mut local: DuplexStream,
) -> std::result::Result<(), Failure> {
    let mut buffer = [0u8; 65536];
    let mut sequence = 0;
    let mut delay = Duration::from_millis(10);
    loop {
        let size = match tokio::time::timeout(delay, local.read(&mut buffer)).await {
            Ok(Ok(0)) => return Ok(()),
            Ok(result) => result?,
            Err(_) => 0,
        };
        sequence += 1;
        let frame = PreviewRequest::Exchange {
            stream,
            sequence,
            data_base64: STANDARD.encode(&buffer[..size]),
        };
        let PreviewResponse::Data {
            sequence: received,
            data_base64,
            eof,
        } = client.preview(sandbox, &frame).await?
        else {
            return Err("unexpected preview response".into());
        };
        if received != sequence {
            return Err("preview sequence mismatch".into());
        }
        let data = STANDARD.decode(data_base64)?;
        local.write_all(&data).await?;
        if eof {
            return Ok(());
        }
        delay = if data.is_empty() && size == 0 {
            (delay * 2).min(Duration::from_millis(500))
        } else {
            Duration::from_millis(2)
        };
    }
}
impl Preview {
    async fn forward(
        self,
        mut request: Request<Incoming>,
    ) -> std::result::Result<Response<ResponseBody>, Failure> {
        let headers = request.headers();
        if *self.revoked.borrow()
            || headers.get(header::HOST).and_then(|h| h.to_str().ok()) != Some(&self.host)
            || headers
                .get(header::ORIGIN)
                .is_some_and(|h| h.as_bytes() != format!("http://{}", self.host).as_bytes())
            || request.method() == hyper::Method::CONNECT
            || request.uri().authority().is_some()
        {
            return Ok(failure(StatusCode::FORBIDDEN));
        }
        let ws = headers
            .get(header::UPGRADE)
            .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"websocket"));
        let upgrade = ws.then(|| hyper::upgrade::on(&mut request));
        let permit = self.permits.clone().try_acquire_owned()?;
        for h in [
            header::AUTHORIZATION,
            header::PROXY_AUTHORIZATION,
            header::REFERER,
        ] {
            request.headers_mut().remove(h);
        }
        request
            .headers_mut()
            .insert(header::HOST, format!("localhost:{}", self.port).parse()?);
        if !ws {
            request.headers_mut().remove(header::UPGRADE);
            request.headers_mut().insert(
                header::CONNECTION,
                header::HeaderValue::from_static("close"),
            );
        }
        let PreviewResponse::Opened { stream } = self
            .client
            .preview(self.sandbox, &PreviewRequest::Open { port: self.port })
            .await?
        else {
            return Err("preview channel unavailable".into());
        };
        let (local, remote) = tokio::io::duplex(65536);
        let mut revoke = self.revoked.clone();
        tokio::spawn(async move {
            let _permit = permit;
            if !*revoke.borrow() {
                tokio::select! {
                    _ = revoke.changed() => {}
                    result = pipe(&self.client,self.sandbox,stream,remote) => if let Err(e) = result {eprintln!("preview stream: {e}");}
                }
            }
            if self
                .client
                .preview(self.sandbox, &PreviewRequest::Close { stream })
                .await
                .is_err()
            {
                eprintln!("preview channel close unconfirmed; the agent expires idle streams");
            }
        });
        let (mut sender, connection) =
            hyper::client::conn::http1::handshake(TokioIo::new(local)).await?;
        tokio::spawn(connection.with_upgrades());
        let mut response = sender.send_request(request).await?;
        response.headers_mut().insert(
            header::REFERRER_POLICY,
            header::HeaderValue::from_static("no-referrer"),
        );
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static("no-store"),
        );
        if let Some(browser) = upgrade
            && response.status() == StatusCode::SWITCHING_PROTOCOLS
        {
            let service = hyper::upgrade::on(&mut response);
            tokio::spawn(async move {
                if let Ok((a, b)) = tokio::try_join!(browser, service) {
                    let _ =
                        tokio::io::copy_bidirectional(&mut TokioIo::new(a), &mut TokioIo::new(b))
                            .await;
                }
            });
        }
        Ok(response.map(BodyExt::boxed_unsync))
    }
}

pub(super) async fn start(
    client: Client,
    sandbox: Uuid,
    port: Option<u16>,
    seconds: u64,
) -> CliResult<()> {
    let PreviewResponse::Ports { ports } = client.preview(sandbox, &PreviewRequest::Ports).await?
    else {
        return Err("expected a sandbox service list".into());
    };
    let Some(port) = port else {
        return print_json(&ports);
    };
    if !ports.contains(&port) {
        return Err("requested service is not listening".into());
    }
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    let host = format!(
        "{}.localhost:{}",
        Uuid::new_v4().simple(),
        listener.local_addr()?.port()
    );
    let (stop, revoked) = watch::channel(false);
    let state = Preview {
        client,
        sandbox,
        port,
        host,
        permits: Arc::new(Semaphore::new(12)),
        revoked,
    };
    print_json(
        &serde_json::json!({"url":format!("http://{}/",state.host),"expires_in":seconds,"port":port}),
    )?;
    std::io::stdout().flush()?;
    let mut tasks = JoinSet::new();
    let mut tick = tokio::time::interval(Duration::from_secs(2));
    let expiry = tokio::time::sleep(Duration::from_secs(seconds));
    tokio::pin!(expiry);
    let signal = tokio::signal::ctrl_c();
    tokio::pin!(signal);
    loop {
        tokio::select! {
            biased;
            _ = &mut expiry => break,
            _ = &mut signal => break,
            _ = tick.tick() => {
                if !tokio::time::timeout(Duration::from_secs(2),state.client.sandbox(sandbox)).await
                    .is_ok_and(|r|r.is_ok_and(|s|s.state==SandboxState::Running && s.desired_state==DesiredState::Running)) {break;}
            }
            Some(_) = tasks.join_next() => {}
            next = listener.accept(), if tasks.len()<48 => {
                let (tcp,_) = next?;
                let shared = state.clone();
                tasks.spawn(async move {
                    let service = service_fn(move |req| {
                        let server = shared.clone();
                        async move {
                            Ok::<_, Infallible>(server.forward(req).await.unwrap_or_else(|_|failure(StatusCode::BAD_GATEWAY)))
                        }
                    });
                    let _ = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(tcp),service).with_upgrades().await;
                });
            }
        }
    }
    stop.send_replace(true);
    drop(listener);
    tasks.shutdown().await;
    let _ = tokio::time::timeout(Duration::from_secs(12), state.permits.acquire_many(12)).await?;
    Ok(())
}
