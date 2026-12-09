"""Private stdio driver for an actual browser and an actual locally served KVM viewer.

Only the fixed loopback viewer is reachable from this contract; no proxy, debugger
port, or remote control endpoint is opened. Only single-use viewer URLs reach the
process. Production noVNC assets, exchange, socket and framebuffer are never mocked.
"""
import base64
import hashlib
import json
import os
import platform
import re
import sys
import time
from urllib.parse import urlsplit


def local(url):
    parsed = urlsplit(url)
    return (parsed.scheme == 'http' and parsed.hostname == '127.0.0.1' and parsed.port
            and not parsed.username and not parsed.password and not parsed.query)


def drive():
    from playwright.sync_api import expect, sync_playwright
    with sync_playwright() as pw:
        channel = os.environ.get('GH_DESKTOP_BROWSER_CHANNEL', 'msedge' if os.name == 'nt' else 'chrome')
        assert channel in ('chrome', 'msedge', 'chromium')
        assert os.name == 'nt' or os.geteuid() != 0, 'run the browser as a non-root account'
        browser = pw.chromium.launch(channel=channel)
        try:
            ctx = browser.new_context(viewport={'width': 1150, 'height': 900}, device_scale_factor=1)
            page = ctx.new_page()
            page.set_default_timeout(15000)
            cdp = ctx.new_cdp_session(page)
            cdp.send('Network.enable')
            handshakes = []
            cdp.on('Network.webSocketHandshakeResponseReceived', lambda e: handshakes.append(e['response']['status']))
            origin = None
            canvas = page.locator('#screen canvas')
            modules = set()
            unexpected_request = []
            def observe(response):
                u = urlsplit(response.url)
                if u.scheme == 'data' or (origin and response.url.startswith('blob:'+origin+'/')):
                    return  # Tight JPEG/PNG may decode a local Blob; it made no network request.
                if not (local(response.url) and 'http://' + u.netloc == origin
                        and 'authorization' not in response.request.headers):
                    unexpected_request.append(True)
                if u.path.startswith('/desktop-assets/novnc/') and response.status == 200:
                    modules.add(u.path)
            # Observation only. Every production asset and transport uses the real server.
            ctx.on('response', observe)
            print(json.dumps({'os': platform.system(), 'channel': channel, 'version': browser.version}), flush=True)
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
                    handshakes.clear()
                    page.goto(url)
                    expect(page.locator('#status')).to_have_text('Connected')
                    assert page.url == origin + u.path and handshakes == [101]
                    assert not unexpected_request and len(modules) > 5 and '/desktop-assets/novnc/core/rfb.js' in modules
                    navigator = page.evaluate('({platform:navigator.platform,agent:navigator.userAgent})')
                    assert ('Windows' in navigator['agent']) == (platform.system() == 'Windows')
                    if channel == 'msedge':
                        assert 'Edg/' in navigator['agent']
                    result = {'ws': 101, 'fragment_cleared': True, 'browser_platform': navigator['platform'],
                              'same_origin_asset_modules': len(modules)}
                elif op == 'input':
                    dims = canvas.evaluate('c => [c.width,c.height]')
                    assert dims == [1024, 768], dims
                    box = canvas.bounding_box()
                    x, y = request['point']
                    assert 0 < x < dims[0] and 0 < y < dims[1]
                    page.mouse.click(box['x'] + (x+.5)*box['width']/dims[0],
                                     box['y'] + (y+.5)*box['height']/dims[1])
                    page.keyboard.press('Control+End')
                    assert re.fullmatch('[a-z0-9-]{1,64}', request['text'])
                    page.keyboard.type(request['text'], delay=18)
                    result = {'mouse': [x,y], 'keyboard_chars': len(request['text'])}
                elif op == 'screen':
                    # A connection banner or an empty canvas is not a framebuffer.
                    deadline = time.monotonic() + 8
                    while True:
                        geometry = canvas.evaluate("""c => {
                            let data=c.getContext('2d').getImageData(0,0,c.width,c.height).data, colors=new Set();
                            for(let i=0;i<data.length;i+=64) colors.add(data[i]*65536+data[i+1]*256+data[i+2]);
                            return [c.width,c.height,colors.size];
                        }""")
                        if geometry[:2] == [1024,768] and geometry[2] > 16:
                            break
                        if time.monotonic() > deadline:
                            raise AssertionError('no populated 1024x768 guest frame')
                        page.wait_for_timeout(50)
                    # Capture the browser-composited canvas, never browser chrome / credential UI.
                    png = canvas.screenshot(type='png')
                    assert png.startswith(b'\x89PNG\r\n\x1a\n') and 1000 < len(png) < 4*1024**2
                    result = {'framebuffer_size': geometry[:2], 'distinct_sampled_colors': geometry[2],
                              'png_bytes': len(png), 'png_sha256': hashlib.sha256(png).hexdigest()}
                    if request.get('keep_private'):
                        result['png'] = base64.b64encode(png).decode('ascii')
                elif op == 'disconnected':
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
