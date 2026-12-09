//! The browser presents a ticket only at exchange and a cookie only at the
//! corresponding socket. All other GoldenHoop endpoints remain bearer-only.
use super::*;
use crate::api::desktop::{EXCHANGE_PATH, METADATA_PATH, SOCKET_PATH, TICKETS_PATH};
use crate::desktop_grants::{DesktopBrowserAuth, DesktopGrant};
use std::num::NonZeroU64;

#[derive(Clone, Copy)]
pub(super) struct BrowserBinding(pub WorkspaceDesktop);

pub(super) fn is_route(pattern: &str) -> bool {
    matches!(
        pattern,
        METADATA_PATH | SOCKET_PATH | TICKETS_PATH | EXCHANGE_PATH
    )
}

fn invalid() -> ApiError {
    ApiError::new(ErrorCode::InvalidRequest, "invalid desktop request")
}

async fn consume_ticket(
    auth: &DesktopBrowserAuth,
    request: &mut Request,
    id: Uuid,
    generation: NonZeroU64,
) -> Result<DesktopGrant, ApiError> {
    let mut media = request.headers().get_all(header::CONTENT_TYPE).iter();
    if !media
        .next()
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"))
        || media.next().is_some()
    {
        return Err(invalid());
    }
    // The body may be chunked: bound the actual bytes, not a client-supplied length.
    let body = axum::body::to_bytes(std::mem::take(request.body_mut()), 1024)
        .await
        .map_err(|_| invalid())?;
    let value: DesktopTicket = serde_json::from_slice(&body).map_err(|_| invalid())?;
    auth.consume_ticket(&value.ticket, id, generation.get())
}

pub(super) async fn principal(
    auth: &Authorizer,
    path: &str,
    request: &mut Request,
    request_id: Uuid,
) -> Result<Principal, ApiError> {
    let headers = request.headers();
    let cookie = DesktopBrowserAuth::has_desktop_cookie(headers);
    let bearer = headers.contains_key(header::AUTHORIZATION);
    let exchange = path == EXCHANGE_PATH;
    if (cookie && (bearer || path != SOCKET_PATH)) || (exchange && bearer) {
        return Err(invalid());
    }
    // Only the RFB binary subprotocol is meaningful. It is never a credential.
    if path == SOCKET_PATH {
        let mut values = headers.get_all(header::SEC_WEBSOCKET_PROTOCOL).iter();
        if values.next().is_some_and(|v| v.as_bytes() != b"binary") || values.next().is_some() {
            return Err(invalid());
        }
    }
    if cookie || exchange || headers.contains_key(header::ORIGIN) {
        let browser = auth.desktop_browser.as_ref().ok_or_else(denied)?;
        browser.check_origin(headers)?;
    }
    if !cookie && !exchange {
        return bearer_principal(auth, headers, request_id).await;
    }
    if request.uri().query().is_some()
        || (exchange && request.method() != Method::POST)
        || (cookie && request.method() != Method::GET)
    {
        return Err(invalid());
    }
    let mut parts = request.uri().path().split('/');
    let id = parts
        .nth(3)
        .and_then(|raw| Uuid::parse_str(raw).ok())
        .ok_or_else(invalid)?;
    let generation = parts
        .nth(1)
        .and_then(|raw| raw.parse::<NonZeroU64>().ok())
        .ok_or_else(invalid)?;
    let browser = auth.desktop_browser.as_ref().ok_or_else(denied)?;
    let grant = if exchange {
        consume_ticket(browser, request, id, generation).await?
    } else {
        browser.consume_cookie(headers, id, generation.get())?
    };
    request
        .extensions_mut()
        .insert(BrowserBinding(grant.binding));
    Ok(Principal {
        request_id,
        ..grant.principal
    })
}
