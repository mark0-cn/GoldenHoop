//! Optional OTLP/HTTP JSON export. Only route templates, identifiers from the
//! W3C trace context and status codes cross the instrumentation boundary.
use axum::{
    extract::{MatchedPath, Request, State},
    http::{HeaderMap, HeaderValue},
    middleware::Next,
    response::Response,
};
use goldenhoop_protocol::{ApiError, ErrorCode};
use serde_json::{Value, json};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;
use uuid::Uuid;

#[derive(Clone)]
pub(crate) struct Exporter(Option<mpsc::Sender<Value>>);

tokio::task_local! {
    static TRACE_PARENT: HeaderValue;
}

pub(crate) fn child_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    if let Ok(parent) = TRACE_PARENT.try_with(Clone::clone) {
        headers.insert("traceparent", parent);
    }
    headers
}

fn parent(value: &str) -> Option<(&str, &str, bool)> {
    let mut parts = value.split('-');
    if parts.next()? != "00" {
        return None;
    }
    let (trace, span, flags) = (parts.next()?, parts.next()?, parts.next()?);
    let valid = |v: &str, len| {
        v.len() == len
            && v.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    };
    if parts.next().is_some()
        || !valid(trace, 32)
        || !valid(span, 16)
        || !valid(flags, 2)
        || trace.bytes().all(|b| b == b'0')
        || span.bytes().all(|b| b == b'0')
    {
        return None;
    }
    Some((trace, span, u8::from_str_radix(flags, 16).ok()? & 1 == 1))
}

impl Exporter {
    pub(crate) fn new(service: &'static str) -> Result<Self, ApiError> {
        let Some(raw) = std::env::var_os("OTEL_EXPORTER_OTLP_TRACES_ENDPOINT") else {
            return Ok(Self(None));
        };
        let invalid = || ApiError::new(ErrorCode::InvalidRequest, "invalid OTLP trace endpoint");
        let url = reqwest::Url::parse(raw.to_str().ok_or_else(invalid)?).map_err(|_| invalid())?;
        let local = url
            .host_str()
            .is_some_and(|v| matches!(v, "localhost" | "127.0.0.1" | "[::1]"));
        if !(url.scheme() == "https" || local && url.scheme() == "http")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(invalid());
        }
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(3))
            .build()
            .map_err(|_| invalid())?;
        let (tx, mut rx) = mpsc::channel(512);
        tokio::spawn(async move {
            let mut spans = Vec::with_capacity(64);
            while rx.recv_many(&mut spans, 64).await > 0 {
                let packet = json!({"resourceSpans":[{
                    "resource":{"attributes":[{"key":"service.name","value":{"stringValue":service}}]},
                    "scopeSpans":[{"scope":{"name":"goldenhoop.http"},"spans":spans}]
                }]});
                let result = http.post(url.clone()).json(&packet).send().await;
                if !result.is_ok_and(|response| response.status().is_success()) {
                    eprintln!(r#"{{"event":"trace_export_failed"}}"#);
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                spans.clear();
            }
        });
        Ok(Self(Some(tx)))
    }
}

fn nanos() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .to_string()
}

pub(crate) async fn record(
    State(exporter): State<Exporter>,
    request: Request,
    next: Next,
) -> Response {
    let Some(tx) = exporter.0 else {
        return next.run(request).await;
    };
    let Some(route) = request.extensions().get::<MatchedPath>().cloned() else {
        return next.run(request).await;
    };
    let incoming = request
        .headers()
        .get("traceparent")
        .and_then(|v| v.to_str().ok())
        .and_then(parent);
    let (trace, caller, sampled) = match incoming {
        Some((trace, caller, sampled)) => (trace.to_owned(), Some(caller.to_owned()), sampled),
        None => (Uuid::new_v4().simple().to_string(), None, true),
    };
    let span = Uuid::new_v4().simple().to_string()[..16].to_owned();
    let flags = u8::from(sampled);
    let header = HeaderValue::from_str(&format!("00-{trace}-{span}-{flags:02x}"))
        .expect("hexadecimal trace context");
    let start = nanos();
    let name = format!("{} {}", request.method(), route.as_str());
    let response = TRACE_PARENT.scope(header, next.run(request)).await;
    if sampled {
        let status = response.status();
        let mut data = json!({"traceId":trace,"spanId":span,"name":name,"kind":2,
            "startTimeUnixNano":start,"endTimeUnixNano":nanos(),
            "attributes":[{"key":"http.response.status_code","value":{"intValue":status.as_u16().to_string()}}],
            "status":{"code":if status.is_server_error(){2}else{0}}});
        if let Some(caller) = caller {
            data["parentSpanId"] = json!(caller);
        }
        // Telemetry backpressure must never block workload dispatch.
        let _ = tx.try_send(data);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_canonical_w3c_identifiers() {
        let trace = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
        assert!(parent(trace).unwrap().2);
        assert!(parent(&trace.replace("00f067aa0ba902b7", "0000000000000000")).is_none());
        assert!(parent(&format!("{trace}-secret")).is_none());
    }
}
