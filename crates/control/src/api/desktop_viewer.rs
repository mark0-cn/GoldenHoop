use axum::{
    Router,
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
    routing::get,
};

// These assets contain no user data. All three authenticated requests are handled
// by the ordinary API router; embedding the viewer does not confer sandbox access.
/// Serve the credential-free viewer without granting a connection.
pub fn routes() -> Router {
    Router::new()
        .route(
            "/v1/workspaces/{id}/desktop/{generation}/viewer",
            get(|| async { asset("text/html; charset=utf-8", HTML) }),
        )
        .route(
            "/v1/workspaces/{id}/desktop/{generation}/viewer.js",
            get(|| async { asset("application/javascript; charset=utf-8", JS) }),
        )
        .route(
            "/v1/workspaces/{id}/desktop/{generation}/recorder.js",
            get(|| async {
                asset(
                    "application/javascript; charset=utf-8",
                    include_str!("recorder.js"),
                )
            }),
        )
        .route(
            "/v1/workspaces/{id}/desktop/{generation}/viewer.css",
            get(|| async { asset("text/css; charset=utf-8", format_css()) }),
        )
}

/// Serve only the exact, locally installed noVNC release. Nothing is downloaded
/// by the daemon, and request paths never become filesystem paths.
pub fn desktop_asset_routes(path: &std::path::Path) -> std::io::Result<Router> {
    use axum::{body::Bytes, extract::Path, http::StatusCode};
    use sha2::{Digest, Sha256};
    use std::{
        collections::HashMap,
        io::{Error, ErrorKind, Read},
        sync::Arc,
    };

    const SIZE: u64 = 628191;
    const DIGEST: &str = "b2f53eb00e7ec13b3c5112e66042d7a3ae49ab4b44fd341e33a294a4f6fc110e";
    let file = std::fs::File::open(path)?;
    let meta = file.metadata()?;
    let invalid = || {
        Error::new(
            ErrorKind::InvalidData,
            "desktop assets must match the pinned noVNC bundle",
        )
    };
    if !meta.is_file() || meta.len() != SIZE {
        return Err(invalid());
    }
    let mut data = Vec::with_capacity(SIZE as usize);
    file.take(SIZE + 1).read_to_end(&mut data)?;
    if format!("{:x}", Sha256::digest(&data)) != DIGEST {
        return Err(invalid());
    }
    let files: HashMap<String, String> = serde_json::from_slice(&data)?;
    let files: Arc<HashMap<_, _>> = Arc::new(
        files
            .into_iter()
            .map(|(k, v)| (k, Bytes::from(v)))
            .collect(),
    );
    Ok(Router::new().route(
        "/desktop-assets/novnc/{*file}",
        get(move |Path(name): Path<String>| {
            let files = files.clone();
            async move {
                let Some(body) = files.get(&name) else {
                    return StatusCode::NOT_FOUND.into_response();
                };
                let kind = if name.ends_with(".js") {
                    "application/javascript; charset=utf-8"
                } else {
                    "text/plain; charset=utf-8"
                };
                (
                    [
                        (header::CONTENT_TYPE, kind),
                        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                        (header::CACHE_CONTROL, "no-cache"),
                    ],
                    body.clone(),
                )
                    .into_response()
            }
        }),
    ))
}

/// Enable the administrator's local launch page only for an installation that pins
/// a desktop image. The public defaults contain no grant or instance credentials.
pub fn desktop_portal_routes(image: &str) -> std::io::Result<Router> {
    if !image.strip_prefix("sha256:").is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }) {
        return Err(std::io::Error::other(
            "desktop image must be a lowercase sha256 digest",
        ));
    }
    let image = image.to_owned();
    Ok(Router::new()
        .route(
            "/desktop/",
            get(|| async {
                asset(
                    "text/html; charset=utf-8",
                    include_str!("desktop_portal.html"),
                )
            }),
        )
        .route(
            "/desktop/app.js",
            get(|| async {
                asset(
                    "application/javascript; charset=utf-8",
                    include_str!("desktop_portal.js"),
                )
            }),
        )
        .route(
            "/desktop/app.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("desktop_portal.css"),
                )
            }),
        )
        .route(
            "/desktop/provision.js",
            get(|| async { asset("application/javascript; charset=utf-8", PROVISION_JS) }),
        )
        .route(
            "/desktop/defaults.json",
            get(move || async move {
                (
                    [(header::CACHE_CONTROL, "no-store")],
                    axum::Json(serde_json::json!({
                        "image": image,
                        "ttl_seconds": goldenhoop_protocol::DESKTOP_TTL_SECONDS,
                        "service_seconds": goldenhoop_protocol::DESKTOP_SERVICE_SECONDS,
                        "max_idle_seconds": goldenhoop_protocol::DESKTOP_MAX_IDLE_SECONDS,
                    })),
                )
            }),
        ))
}

// Both portals and the control plane use the very same initial desktop check.
pub(super) const PROVISION_JS: &str = concat!(
    "const firstView = String.raw`",
    include_str!("desktop_first_view.sh"),
    "`;\n",
    include_str!("desktop_provision.js")
);

pub(super) fn asset(media_type: &'static str, body: &'static str) -> Response {
    let mut response = body.into_response();
    let h = response.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(media_type));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; media-src blob:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"));
    response
}

const HTML: &str = r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>Desktop · GoldenHoop</title><link rel="stylesheet" href="viewer.css">
<script type="module" src="viewer.js"></script></head><body>
<header><strong>GoldenHoop Desktop</strong><span role="status" id="status">Connecting…</span>
<button id="inputMode" disabled>等待连接</button><button id="reconnect" hidden>重新连接</button>
<a href="../../../../../console/#workspaces" target="_blank" rel="noopener noreferrer">返回云电脑</a>
<button id="record" disabled>开始录像</button><button id="privacy" hidden>遮挡画面</button>
<button id="replay" hidden>回放</button><small id="recordStatus"></small></header>
<dialog id="movie"><video controls playsinline></video><div id="timeline"></div>
<a id="saveMovie">保存录像</a> · <a id="saveEvents">保存时间轴</a>
<button id="erase">删除</button><button id="closeMovie">关闭</button></dialog>
<main id="screen" aria-label="Remote desktop"></main>
<noscript>Enable JavaScript to connect to the desktop.</noscript></body></html>"#;

const CSS: &str = r#"*{box-sizing:border-box}body{margin:0;height:100dvh;display:flex;flex-direction:column;background:#172a25;color:#f5f4ed;font:16px system-ui,sans-serif}
button{border:0;border-radius:6px;padding:.45rem .8rem;cursor:pointer}button:disabled{cursor:default}dialog{width:min(95vw,1100px);border:0;border-radius:10px}video{display:block;width:100%;max-height:65vh;background:#111}#timeline{max-height:12vh;overflow:auto;margin-block:.7rem}dialog button{margin:.2rem}dialog::backdrop{background:#0009}
header{padding:.65rem 1rem;display:flex;flex-wrap:wrap;align-items:center;gap:1rem;background:#203830}header a{color:#def3ee}#status{font-size:.875rem}#screen{flex:1;min-height:0;overflow:hidden}"#;

fn format_css() -> &'static str {
    static VIEWER: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    VIEWER.get_or_init(|| format!("{CSS}\n{}", include_str!("desktop_tools.css")))
}

const JS: &str = r#"const status = document.getElementById('status');
const fragment = location.hash;
history.replaceState(null, '', location.pathname);
async function attach() {
    const match = /^#ticket=([0-9a-f]{64})(?:&reply=([0-9a-f-]{36})(&tools=1)?)?$/.exec(fragment);
    if (!match) throw new Error('请从云电脑列表重新连接。');
    const reconnect=document.getElementById('reconnect');
    const input=document.getElementById('inputMode');
    if (match[2] && typeof BroadcastChannel !== 'undefined') {
        const reply=new BroadcastChannel('goldenhoop-login-'+match[2]);
        let retryTimer;
        reply.onmessage=({data})=>{
            if (data==='inactive' || data==='retry') {
                clearTimeout(retryTimer);
                reconnect.disabled=false;
                reconnect.hidden=data==='inactive';
                status.textContent=data==='inactive'?'原桌面已停止或更换，请返回控制台的「云电脑」查看。':'重连失败，请稍后重试。';
                return;
            }
            if (!/^[0-9a-f]{64}$/.test(data)) return;
            location.hash='ticket='+data+'&reply='+match[2]+(match[3]||'');
            location.reload();
        };
        reconnect.onclick=()=>{
            reconnect.disabled=true;
            reply.postMessage('reconnect');
            status.textContent='正在重新连接…';
            retryTimer=setTimeout(()=>{reconnect.disabled=false;status.textContent='请返回已登录的控制台重新连接。';},8000);
        };
        reconnect.hidden=false;
        window.addEventListener('pagehide',()=>reply.close(),{once:true});
    }
    // Load assets before consuming the one-time ticket. Never send it to an asset URL.
    const {default: RFB} = await import('../../../../../desktop-assets/novnc/core/rfb.js');
    const response = await fetch(new URL('exchange', location.href), {
        method: 'POST', credentials: 'same-origin', redirect: 'error', cache: 'no-store',
        headers: {'Content-Type':'application/json'}, body: JSON.stringify({ticket:match[1]})
    });
    if (response.status !== 204) throw new Error('This desktop link was rejected. Open a new one from your SDK.');
    const socket = new URL('socket', location.href);
    socket.protocol = location.protocol === 'https:' ? 'wss:' : 'ws:';
    const rfb = new RFB(document.getElementById('screen'), socket.href, {shared:true});
    const peers=typeof BroadcastChannel === 'undefined' ? null : new BroadcastChannel('goldenhoop-focus-'+location.pathname);
    function control(active) {
        rfb.viewOnly=!active;
        input.textContent=active ? '切换为只读' : '接管操作';
        input.setAttribute('aria-pressed',String(active));
        if (active) {peers?.postMessage('focus');rfb.focus();}
    }
    if (peers) peers.onmessage=({data})=>{if (data==='focus') control(false);};
    input.onclick=()=>control(rfb.viewOnly);
    if(match[3] && typeof BroadcastChannel!=='undefined'){
        import('../../../../../console/desktop_tools.js').then(({viewerTools})=>{
            viewerTools(match[2],document.getElementById('screen'),input,()=>!input.disabled&&!rfb.viewOnly);
        }).catch(()=>{document.getElementById('recordStatus').textContent='桌面工具加载失败，请返回控制台重新打开。';});
    }
    rfb.scaleViewport = true;
    rfb.addEventListener('connect', async () => {
        status.textContent = 'Connected';
        reconnect.hidden=true;
        input.disabled=false;
        control(true);
        try { (await import('./recorder.js')).setup(rfb); }
        catch { document.getElementById('recordStatus').textContent = '录像功能不可用'; }
    });
    rfb.addEventListener('disconnect', () => {
        status.textContent = 'Disconnected · 连接已断开，请重新连接或返回云电脑列表。';
        input.disabled=true;
        if (match[2] && typeof BroadcastChannel !== 'undefined') reconnect.hidden=false;
        peers?.close();
    });
    rfb.addEventListener('securityfailure', () => { status.textContent = 'The desktop rejected the connection.'; });
    window.addEventListener('pagehide', () => {peers?.close();rfb.disconnect();}, {once:true});
}
attach().catch(e => { status.textContent = e instanceof TypeError ? 'Desktop assets or gateway unavailable.' : e.message; });"#;
