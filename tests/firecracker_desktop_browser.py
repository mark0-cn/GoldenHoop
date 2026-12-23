"""Private stdio driver for an actual browser and an actual locally served KVM viewer.

Only the fixed loopback viewer is reachable from this contract; no proxy, debugger
port, or remote control endpoint is opened. Only single-use viewer URLs reach the
process. Production noVNC assets, exchange, socket and framebuffer are never mocked.
"""
import base64
from contextlib import contextmanager
import hashlib
import json
import os
import platform
import re
import sys
import time
from urllib.parse import urlsplit


# Reconnection mounts noVNC in a fresh container for each attempt. Locate
# the one focusable display under the current host independently of wrappers.
# The cursor is separate and the decoder backbuffer stays off-DOM.
DISPLAY = '#screen canvas[tabindex="-1"]'
INSPECT = """([selector,sample]) => {
    const label = document.querySelector('#status')?.textContent || '';
    const status = label === 'Connected' ? 'connected' : label.startsWith('Disconnected') ?
        'disconnected' : label.startsWith('Connecting') ? 'connecting' : label ? 'rejected' : 'missing';
    const canvases = document.querySelectorAll(selector), c = canvases[0];
    const d = {viewer:status, displays:canvases.length, width:c?.width || 0, height:c?.height || 0,
        close_code:window.__ghObservedClose ?? null, csp:window.__ghCsp || []};
    if (sample && canvases.length === 1 && d.width === 1024 && d.height === 768) {
        const data = c.getContext('2d').getImageData(0,0,c.width,c.height).data, rgb = new Set();
        for(let i=0;i<data.length;i+=64) if(data[i+3]) rgb.add((data[i]<<16) | (data[i+1]<<8) | data[i+2]);
        d.distinct_sampled_colors = rgb.size;
    }
    return d;
}"""


def listen_for_close(cdp):
    # The network domain reports closure without a close code. Attach a passive
    # listener to the existing native WebSocket; do not replace its constructor,
    # handlers, send/receive, or any browser request. Ignore the close reason.
    group = 'desktop-close-observer'
    try:
        proto = cdp.send('Runtime.evaluate', {'expression': 'WebSocket.prototype', 'objectGroup': group})
        sockets = cdp.send('Runtime.queryObjects', {'prototypeObjectId': proto['result']['objectId'],
                                                    'objectGroup': group})
        cdp.send('Runtime.callFunctionOn', {'objectId': sockets['objects']['objectId'],
            'functionDeclaration': """function() { for(const s of this) s.addEventListener('close', e => {
                window.__ghObservedClose = e.code >= 1000 && e.code <= 1015 ? e.code : 'other';
            }, {once:true}); }"""})
    finally:
        cdp.send('Runtime.releaseObjectGroup', {'objectGroup': group})


def console_category(message):
    if message.type not in ('error','warning'):
        return None
    # May contain a URL or guest-provided name. Classify known noVNC failures
    # without retaining or printing the message, its arguments, or its location.
    text = message.text.lower()
    for fragment, category in (('unsupported encoding','unsupported_encoding'),
                               ('decoding rect','rectangle_decode'),
                               ('unexpected server message','server_message'),
                               ('websocket on-error','socket_error'),
                               ('failed while connected','rfb_after_connect'),
                               ('failed when connecting','rfb_negotiation')):
        if fragment in text:
            return category
    return None


def binary_bytes(event):
    """Count CDP's base64-encoded WebSocket payload without retaining its content."""
    frame = event['response']
    if frame['opcode'] != 2:
        return 0
    encoded = frame['payloadData']
    padding = 2 if encoded.endswith('==') else int(encoded.endswith('='))
    return len(encoded) * 3 // 4 - padding


def pointer_frame(event):
    # noVNC flushes each RFB pointer event as its own binary frame. Keep only
    # the button mask and coordinates; never log keyboard or clipboard traffic.
    frame = event['response']
    payload = frame['payloadData']
    if frame['opcode'] != 2 or len(payload) not in (8, 12):
        return None
    raw = base64.b64decode(payload, validate=True)
    if len(raw) not in (6, 7) or raw[0] != 5 or bool(raw[1] & 128) != (len(raw) == 7):
        return None
    return {'buttons': (raw[1] & 127) | ((raw[6] << 7) if len(raw) == 7 else 0),
            'point': [int.from_bytes(raw[2:4], 'big'), int.from_bytes(raw[4:6], 'big')]}


@contextmanager
def diagnose(page, stats):
    try:
        yield
    except Exception as exc:
        # Playwright's exception text, events, launch URLs, close reasons and
        # console logs may include credentials. Only emit fixed labels/numbers.
        # Timestamp before leaving the context: browser teardown itself closes the socket.
        stats['failure_observed_unix_ms'] = time.time_ns() // 1_000_000
        try:
            stats['display'] = page.evaluate(INSPECT, [DISPLAY, False])
        except Exception:
            stats['display'] = {'viewer': 'unavailable'}
        print(json.dumps({'error': type(exc).__name__, 'diagnostic': stats}), flush=True)
        raise SystemExit(1) from None


def local(url):
    parsed = urlsplit(url)
    return (parsed.scheme == 'http' and parsed.hostname == '127.0.0.1' and parsed.port
            and not parsed.username and not parsed.password and not parsed.query)


def drive():
    from playwright.sync_api import TimeoutError as PlaywrightTimeout, expect, sync_playwright
    with sync_playwright() as pw:
        channel = os.environ.get('GH_DESKTOP_BROWSER_CHANNEL', 'msedge' if os.name == 'nt' else 'chrome')
        assert channel in ('chrome', 'msedge', 'chromium')
        assert os.name == 'nt' or os.geteuid() != 0, 'run the browser as a non-root account'
        browser = pw.chromium.launch(channel=channel, timeout=90000)
        try:
            ctx = browser.new_context(viewport={'width': 1150, 'height': 900}, device_scale_factor=1)
            ctx.add_init_script("""document.addEventListener('securitypolicyviolation', e => {
                const d = e.effectiveDirective;
                const allowed = ['connect-src','script-src','script-src-elem','worker-src',
                    'img-src','style-src','style-src-attr','style-src-elem','default-src'];
                const seen = window.__ghCsp ||= [], value = allowed.includes(d) ? d : 'other';
                if (!seen.includes(value)) seen.push(value);
            });""")
            page = ctx.new_page()
            page.set_default_timeout(15000)
            cdp = ctx.new_cdp_session(page)
            cdp.send('Network.enable')
            stats = {'stage':'start'}
            traffic = {}
            def reset():
                stats.clear()
                traffic.clear()
                traffic.update(sent_bytes=0, received_bytes=0)
                stats.update(stage='navigate', handshakes=[], exchange=None, asset_modules=0,
                             binary_frames=0, ws_closed=0, ws_errors=0, page_errors=[],
                             rfb_errors=[], outside_origin=False)
            reset()
            cdp.on('Network.webSocketHandshakeResponseReceived',
                   lambda e: stats['handshakes'].append(e['response']['status']) if len(stats['handshakes']) < 4 else None)
            def count(name):
                stats[name] += 1
            cdp.on('Network.webSocketClosed', lambda _: count('ws_closed'))
            cdp.on('Network.webSocketFrameError', lambda _: count('ws_errors'))
            def frame_received(event):
                if event['response']['opcode'] == 2:
                    count('binary_frames')
                    traffic['received_bytes'] += binary_bytes(event)
            def frame_sent(event):
                traffic['sent_bytes'] += binary_bytes(event)
            cdp.on('Network.webSocketFrameReceived', frame_received)
            cdp.on('Network.webSocketFrameSent', frame_sent)
            def page_error(error):
                name = getattr(error, 'name', None)
                category = name if name in ('Error','TypeError','RangeError','SecurityError','SyntaxError') else 'other'
                if category not in stats['page_errors']:
                    stats['page_errors'].append(category)
            page.on('pageerror', page_error)
            def console(message):
                category = console_category(message)
                if category and category not in stats['rfb_errors']:
                    stats['rfb_errors'].append(category)
            page.on('console', console)
            origin = None
            canvas = page.locator(DISPLAY)
            modules = set()
            unexpected_request = []
            def observe(response):
                u = urlsplit(response.url)
                if u.scheme == 'data' or (origin and response.url.startswith('blob:'+origin+'/')):
                    return  # Tight JPEG/PNG may decode a local Blob; it made no network request.
                if not (local(response.url) and 'http://' + u.netloc == origin
                        and 'authorization' not in response.request.headers):
                    unexpected_request.append(True)
                    stats['outside_origin'] = True
                if u.path.endswith('/exchange'):
                    stats['exchange'] = response.status
                if u.path.startswith('/desktop-assets/novnc/') and response.status == 200:
                    modules.add(u.path)
                    stats['asset_modules'] = len(modules)
            # Observation only. Every production asset and transport uses the real server.
            ctx.on('response', observe)
            print(json.dumps({'os': platform.system(), 'channel': channel, 'version': browser.version}), flush=True)
            with diagnose(page, stats):
                for line in sys.stdin:
                    request = json.loads(line)
                    op = request['op']
                    if op == 'quit':
                        return
                    if op == 'open':
                        url = request['url']
                        u = urlsplit(url)
                        assert local(url) and re.fullmatch(r'/v1/workspaces/[0-9a-f-]{36}/desktop/[1-9][0-9]*/viewer', u.path)
                        assert re.fullmatch(r'ticket=[0-9a-f]{64}', u.fragment)
                        assert origin in (None, 'http://' + u.netloc)
                        origin = 'http://' + u.netloc
                        reset()
                        modules.clear()
                        input_at = None
                        opened_at = time.perf_counter()
                        page.goto(url)
                        stats['stage'] = 'rfb_connect'
                        expect(page.locator('#status')).to_have_text('Connected', timeout=20000)
                        listen_for_close(cdp)
                        assert page.url == origin + u.path and stats['handshakes'] == [101]
                        assert not unexpected_request and len(modules) > 5 and '/desktop-assets/novnc/core/rfb.js' in modules
                        navigator = page.evaluate('({platform:navigator.platform,agent:navigator.userAgent})')
                        assert ('Windows' in navigator['agent']) == (platform.system() == 'Windows')
                        if channel == 'msedge':
                            assert 'Edg/' in navigator['agent']
                        result = {'ws': 101, 'fragment_cleared': True, 'browser_platform': navigator['platform'],
                                  'same_origin_asset_modules': len(modules),
                                  'initial_display':page.evaluate(INSPECT, [DISPLAY, True])}
                    elif op == 'input':
                        stats['stage'] = 'input'
                        dims = canvas.evaluate('c => [c.width,c.height]')
                        assert dims == [1024, 768], dims
                        box = canvas.bounding_box()
                        x, y = request['point']
                        assert 0 < x < dims[0] and 0 < y < dims[1]
                        # Observe this generation's canvas and outgoing pointer messages
                        # without manufacturing a mousemove or replacing any noVNC handler.
                        canvas.evaluate("""c => {
                            c.__ghMouse = [];
                            for (const type of ['mousedown','mouseup']) c.addEventListener(type,e => {
                                const b = c.getBoundingClientRect();
                                c.__ghMouse.push({type, trusted:e.isTrusted,
                                    point:[Math.floor((e.clientX-b.x)*c.width/b.width),
                                           Math.floor((e.clientY-b.y)*c.height/b.height)]});
                            }, {capture:true, once:true, passive:true});
                        }""")
                        wire = []
                        def sent(event):
                            point = pointer_frame(event)
                            if point is not None and len(wire) < 16:
                                wire.append(point)
                        cdp.on('Network.webSocketFrameSent', sent)
                        try:
                            input_at = time.perf_counter()
                            page.mouse.click(box['x'] + (x+.5)*box['width']/dims[0],
                                             box['y'] + (y+.5)*box['height']/dims[1])
                            page.keyboard.press('Control+End')
                            assert re.fullmatch('[a-z0-9-]{1,64}', request['text'])
                            page.keyboard.type(request['text'], delay=18)
                            dom = canvas.evaluate('c => c.__ghMouse')
                        finally:
                            cdp.remove_listener('Network.webSocketFrameSent', sent)
                        result = {'mouse': [x,y], 'canvas_mouse':dom, 'rfb_pointer':wire,
                                  'keyboard_chars': len(request['text'])}
                    elif op == 'screen':
                        # A connection banner or an empty canvas is not a framebuffer.
                        stats['stage'] = 'framebuffer'
                        different_from = request.get('different_from')
                        assert different_from is None or re.fullmatch('[0-9a-f]{64}', different_from)
                        deadline = time.monotonic() + 8
                        stats['unchanged_captures'] = 0
                        stats.pop('reason', None)
                        while True:
                            remaining = deadline - time.monotonic()
                            if remaining <= 0:
                                stats.setdefault('reason', 'unchanged_frame_deadline' if stats['unchanged_captures']
                                                 else 'first_frame_deadline')
                                raise AssertionError
                            # A disconnect removes the display element. Inspect the document
                            # directly so no locator auto-wait can obscure this distinction.
                            view = stats['last_sample'] = page.evaluate(INSPECT, [DISPLAY, True])
                            if view['viewer'] != 'connected':
                                stats['reason'] = 'viewer_left_connected_state'
                                raise AssertionError
                            assert view['displays'] <= 1
                            if view.get('distinct_sampled_colors', 0) > 16:
                                # Hash the composited PNG, not an RFB packet or sample statistic.
                                # All retries share the same wall-clock deadline.
                                remaining = deadline - time.monotonic()
                                if remaining <= 0:
                                    continue
                                try:
                                    png = canvas.screenshot(type='png', timeout=max(1,min(5000,int(1000*remaining))))
                                except PlaywrightTimeout:
                                    # A single compositor stall need not consume the whole
                                    # deadline. Recheck the live display before another try.
                                    stats['reason'] = 'canvas_capture_timeout'
                                    continue
                                stats.pop('reason', None)
                                if page.evaluate(INSPECT, [DISPLAY,False])['viewer'] != 'connected':
                                    stats['reason'] = 'viewer_closed_during_capture'
                                    raise AssertionError
                                assert png.startswith(b'\x89PNG\r\n\x1a\n') and 1000 < len(png) < 4*1024**2
                                digest = hashlib.sha256(png).hexdigest()
                                if digest != different_from:
                                    if time.monotonic() <= deadline:
                                        break
                                else:
                                    stats['unchanged_captures'] += 1
                            page.wait_for_timeout(max(0, min(100, 1000*(deadline-time.monotonic()))))
                        frame_at = time.perf_counter()
                        if different_from is None:
                            traffic['first_frame_ms'] = round((frame_at - opened_at) * 1000, 3)
                        elif input_at is not None:
                            traffic['input_to_update_ms'] = round((frame_at - input_at) * 1000, 3)
                            traffic['window_ms'] = round((frame_at - opened_at) * 1000, 3)
                        result = {'framebuffer_size': [view['width'],view['height']],
                                  'distinct_sampled_colors': view['distinct_sampled_colors'],
                                  'png_bytes': len(png), 'png_sha256': digest}
                        if request.get('keep_private'):
                            result['png'] = base64.b64encode(png).decode('ascii')
                    elif op == 'measure':
                        result = traffic.copy()
                    elif op == 'disconnected':
                        stats['stage'] = 'expected_disconnect'
                        expect(page.locator('#status')).to_have_text(re.compile('^Disconnected'), timeout=20000)
                        result = {'disconnected': True}
                    else:
                        raise ValueError('invalid browser driver request')
                    assert not unexpected_request
                    print(json.dumps(result), flush=True)
        finally:
            browser.close()


if __name__ == '__main__':
    try:
        drive()
    except Exception as error:
        # Playwright error strings can include the full originally navigated fragment.
        print(json.dumps({'error': type(error).__name__, 'location':
              [f.lineno for f in __import__('traceback').extract_tb(error.__traceback__)
               if f.filename == __file__]}), flush=True)
        sys.exit(1)
