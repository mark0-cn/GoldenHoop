"""Exercise the production viewer, ticket exchange and socket handshake in a real browser.

Run python tests/desktop_browser_contract.py with Playwright and Microsoft Edge installed.
The sandbox binding is synthetic. The fixture reports the real gateway HTTP response.
"""
import argparse
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import platform
import queue
import re
import subprocess
import runpy
import tempfile
import threading
import time
import urllib.request

from playwright.sync_api import Error as PlaywrightError, expect, sync_playwright

from firecracker_desktop_browser import DISPLAY


ROOT = Path(__file__).resolve().parents[1]
INSTALL = runpy.run_path(str(ROOT / 'scripts' / 'install_desktop_viewer.py'))


def build_fixture():
    output = subprocess.check_output([
        'cargo', 'test', '--locked', '-p', 'goldenhoop-control', '--test', 'snapshots_http',
        '--no-run', '--message-format=json-render-diagnostics',
    ], cwd=ROOT, text=True, encoding='utf-8')
    for line in output.splitlines():
        event = json.loads(line)
        if event.get('target', {}).get('name') == 'snapshots_http' and event.get('executable'):
            return Path(event['executable'])
    raise RuntimeError('cargo did not report the browser fixture executable')


@contextmanager
def server(binary, mode, asset_bundle):
    assert mode in ('0', '1', 'desktop', 'disconnect')
    process = subprocess.Popen([
        str(binary.resolve()), '--exact', 'desktop_browser::serve', '--ignored', '--nocapture',
    ], cwd=ROOT, env=dict(os.environ, GOLDENHOOP_BROWSER_FIXTURE='1',
                         GH_DESKTOP_ASSETS=str(asset_bundle), GOLDENHOOP_BROWSER_RFB=mode), stdin=subprocess.PIPE,
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, encoding='utf-8')
    ready = queue.Queue()
    events = []

    def collect():
        with process.stdout:
            for line in process.stdout:
                if 'GH_BROWSER_READY ' in line:
                    ready.put(json.loads(line.split('GH_BROWSER_READY ', 1)[1]))
                elif 'GH_BROWSER_EVENT ' in line:
                    events.append(json.loads(line.split('GH_BROWSER_EVENT ', 1)[1]))
        ready.put(None)

    reader = threading.Thread(target=collect, daemon=True)
    reader.start()
    try:
        info = ready.get(timeout=30)
        if not info:
            raise RuntimeError('browser fixture exited before opening its loopback listener')
        def release_frame():
            process.stdin.write('f')
            process.stdin.flush()
        yield info, events, release_frame
    finally:
        process.stdin.close()
        try:
            process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
            raise RuntimeError('browser fixture did not shut down gracefully') from None
        reader.join(timeout=2)
        if process.returncode:
            raise RuntimeError(f'browser fixture exit code {process.returncode}')


@contextmanager
def other_origin():
    class EmptyPage(BaseHTTPRequestHandler):
        def do_GET(self):
            self.send_response(200)
            self.send_header('Content-Type', 'text/html')
            self.end_headers()
            self.wfile.write(b'<!doctype html><title>Other origin</title>')

        def log_message(self, *_):
            pass

    with ThreadingHTTPServer(('127.0.0.1', 0), EmptyPage) as http:
        thread = threading.Thread(target=http.serve_forever, daemon=True)
        thread.start()
        try:
            yield f'http://127.0.0.1:{http.server_port}'
        finally:
            http.shutdown()
            thread.join()


def wait_request(events, *, path, status, origin, upgrade=False, cookie=False):
    until = time.monotonic() + 8
    while time.monotonic() < until:
        for event in events:
            if (event['path'], event['status'], event['origin'], event['upgrade'],
                    event['cookie']) == (path, status, origin, upgrade, cookie):
                assert not event['authorization'] and not event['query'], event
                return event
        time.sleep(.025)
    observed = [(e['method'], e['status'], e['cookie']) for e in events if e['path'] == path]
    raise AssertionError(f'{path} expected {status} with cookie={cookie}; observed {observed}')


def first_frame(binary, bundle, mode, channel):
    from firecracker_desktop_clients import browser
    os.environ['GH_DESKTOP_BROWSER_CHANNEL'] = channel
    with server(binary, mode, bundle) as (fixture, _, release), browser() as (_, drive):
        binding = fixture['binding']
        base = (f"{fixture['origin']}/v1/workspaces/{binding['workspace_id']}"
                f"/desktop/{binding['generation']}")
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        req = urllib.request.Request(base+'/tickets', method='POST',
                                     headers={'Authorization':'Bearer ' + fixture['issuer']})
        with opener.open(req, timeout=5) as response:
            ticket = json.load(response)['ticket']
        opened = drive('open', url=base+'/viewer#ticket='+ticket)
        initial = opened['initial_display']
        assert opened['ws'] == 101 and initial['viewer'] == 'connected'
        assert (initial['width'], initial['height']) == (1024, 768)
        assert initial['distinct_sampled_colors'] <= 1, initial
        release()
        if mode == 'desktop':
            frame = drive('screen')
            assert frame['framebuffer_size'] == [1024, 768] and frame['distinct_sampled_colors'] > 16
            # The synthetic peer only verifies instrumentation. Real typing
            # requires the KVM guest's independent accessibility observation.
            drive('input', point=[480, 400], text='probe')
            # The second rectangle changes pixels but has exactly the same number
            # of sampled colors. Wait for the composited image to change.
            later = threading.Timer(.4, release)
            later.start()
            try:
                changed = drive('screen', different_from=frame['png_sha256'])
            finally:
                later.join()
            assert changed['png_sha256'] != frame['png_sha256']
            assert changed['distinct_sampled_colors'] == frame['distinct_sampled_colors']
            timing = drive('measure')
            assert timing['sent_bytes'] > 0 and timing['received_bytes'] >= 1024 * 768
            assert 0 < timing['first_frame_ms'] < timing['window_ms']
            assert 0 < timing['input_to_update_ms'] < timing['window_ms']
            # No further rectangle is sent: a populated but stale PNG must fail.
            try:
                drive('screen', different_from=changed['png_sha256'])
            except AssertionError as error:
                diag = error.args[0]['diagnostic']
                assert diag['reason'] == 'unchanged_frame_deadline' and diag['unchanged_captures'] > 0, diag
                assert diag['display']['viewer'] == 'connected', diag
            else:
                raise AssertionError('unchanged pixels incorrectly counted as a rendered update')
            return {'colors_before_update':initial['distinct_sampled_colors'], **frame,
                    'changed_png_sha256':changed['png_sha256'], 'stale_frame_rejected':True}
        try:
            drive('screen')
        except AssertionError as err:
            diag = err.args[0]['diagnostic']
            assert diag['reason'] == 'viewer_left_connected_state' and ticket not in json.dumps(diag)
            assert diag['stage'] == 'framebuffer' and diag['display']['viewer'] == 'disconnected', diag
            assert diag['display']['displays'] == 0 and diag['handshakes'] == [101], diag
            assert diag['display']['close_code'] in (1000, 1005, 1006, 1008, 1011), diag
            assert diag['binary_frames'] > 0 and diag['ws_closed'] == 1, diag
            return diag
        raise AssertionError('the disconnected synthetic RFB worker was incorrectly accepted')


def exercise(args, fixture, events, *, with_worker):
    origin = fixture['origin']
    binding = fixture['binding']
    base = f"/v1/workspaces/{binding['workspace_id']}/desktop/{binding['generation']}"
    viewer, exchange, socket = (base + '/' + part for part in ('viewer', 'exchange', 'socket'))
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))

    def issue():
        request = urllib.request.Request(origin + base + '/tickets', method='POST',
                                        headers={'Authorization': 'Bearer ' + fixture['issuer']})
        with opener.open(request, timeout=5) as response:
            assert response.status == 200
            ticket = json.load(response)['ticket']
            assert re.fullmatch('[0-9a-f]{64}', ticket)
            return ticket

    expired = issue() if with_worker else None
    expires_after = time.monotonic() + 61
    ticket = issue()
    with sync_playwright() as playwright, other_origin() as foreign:
        browser = playwright.chromium.launch(channel=args.channel)
        try:
            ctx = browser.new_context()
            page = ctx.new_page()
            page.goto(foreign)
            page.evaluate("""async ([url,ticket]) => {
                await fetch(url, {method:'POST', mode:'no-cors', body:JSON.stringify({ticket})});
            }""", [origin + exchange, ticket])
            wait_request(events, path=exchange, status=403, origin=foreign)

            page.goto(origin + viewer + '#ticket=' + ticket)
            expected = '^Connected$' if with_worker else '^Disconnected'
            expect(page.locator('#status')).to_have_text(re.compile(expected), timeout=20000)
            assert page.url == origin + viewer and page.evaluate('location.hash') == ''
            assets_requested = {e['path'] for e in events if e['path'].startswith('/desktop-assets/novnc/')
                                and e['status'] == 200 and e['method'] == 'GET'}
            assert '/desktop-assets/novnc/core/rfb.js' in assets_requested and len(assets_requested) > 5
            wait_request(events, path=exchange, status=204, origin=origin)
            first = wait_request(events, path=socket, status=101 if with_worker else 503,
                                 origin=origin, upgrade=True, cookie=True)
            if not with_worker:
                return first['status']
            # Read the decoded RFB pixels from the real noVNC display in Edge.
            canvas = page.locator(DISPLAY)
            pixel = []
            until = time.monotonic() + 5
            while time.monotonic() < until:
                pixel = canvas.evaluate("""c => Array.from(
                    c.getContext('2d').getImageData(2, 1, 1, 1).data)""")
                if pixel == [27, 149, 215, 255]:
                    break
                time.sleep(.05)
            assert pixel == [27, 149, 215, 255], pixel
            page.locator("#record").click(timeout=5000)
            page.locator("#privacy").click()
            expect(page.locator("#recordStatus")).to_contain_text("遮挡")
            page.locator("#privacy").click()
            expect(page.locator("#recordStatus")).to_contain_text("录制中")
            expect(page.locator("#recordStatus")).to_contain_text(re.compile(r"[1-9]\d* 秒"))
            page.locator("#record").click()
            page.locator("#replay").click(timeout=5000)
            deadline = time.monotonic() + 5
            while not page.locator("video").evaluate("v => v.readyState >= 1"):
                assert time.monotonic() < deadline, "recorded WebM metadata did not load"
                time.sleep(.1)
            assert page.locator("#timeline button").count() >= 4
            page.locator("#erase").click()
            assert page.locator("#replay").is_hidden()
            assert not page.locator("#saveMovie").get_attribute("href")
            # Edge accepts Secure on loopback and the real handshake above proves delivery.
            # Playwright's URL-side filter removes Secure cookies for every http URL.
            cookies = [c for c in ctx.cookies() if c['name'] == 'goldenhoop_desktop']
            assert len(cookies) == 1
            cookie = cookies[0]
            assert cookie['httpOnly'] and cookie['secure'] and cookie['sameSite'] == 'Strict'
            assert cookie['path'] == socket and not ctx.cookies(origin + viewer)
            assert 'goldenhoop_desktop' not in page.evaluate('document.cookie')

            def exchange_again(value):
                return page.evaluate("""async ([url,ticket]) => (await fetch(url, {
                    method:'POST', headers:{'Content-Type':'application/json'},
                    body:JSON.stringify({ticket})
                })).status""", [origin + exchange, value])

            assert exchange_again(ticket) == 401
            page.evaluate("""url => new Promise(resolve => {
                const socket = new WebSocket(url); socket.onclose = () => resolve();
            })""", origin.replace('http:', 'ws:', 1) + socket)
            wait_request(events, path=socket, status=401, origin=origin, upgrade=True, cookie=True)
            time.sleep(max(0, expires_after - time.monotonic()))
            expired_status = exchange_again(expired)
            assert expired_status == 401
            assert all(not e['authorization'] and not e['query'] for e in events
                       if not e['path'].endswith('/tickets'))
            return {'os': platform.system(), 'browser': args.channel, 'browser_version': browser.version,
                    'novnc': '1.7.0', 'archive_sha256': INSTALL['ARCHIVE_SHA256'],
                    'upstream_asset_modules_loaded': len(assets_requested),
                    'fragment_cleared': True, 'secure_httponly_cookie': True,
                    'exchange_status': 204, 'cross_origin_status': 403,
                    'ticket_replay_status': 401, 'expired_ticket_status': expired_status,
                    'socket_replay_status': 401, 'first_socket_status': first['status'],
                    'websocket_upgraded': first['status'] == 101,
                    'fixture_framebuffer_rgba': pixel, 'kvm_tested': False}
        finally:
            browser.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--fixture', type=Path, help='already built snapshots_http test binary')
    parser.add_argument('--novnc-archive', type=Path, help='pinned upstream v1.7.0 tar.gz')
    parser.add_argument('--output', type=Path, help='write the browser observations as JSON')
    parser.add_argument('--channel', default='msedge', help='installed Playwright Chromium channel')
    parser.add_argument('--rust-driver', type=Path, help='also exercise the KVM private Rust SDK and native browser drivers')
    args = parser.parse_args()
    binary = args.fixture or build_fixture()
    with tempfile.TemporaryDirectory(prefix='goldenhoop-desktop-viewer-') as temp:
        bundle = Path(temp) / 'novnc.json'
        digest = INSTALL['install'](bundle, args.novnc_archive)
        with server(binary, '0', bundle) as (fixture, events, _):
            offline_status = exercise(args, fixture, events, with_worker=False)
        with server(binary, '1', bundle) as (fixture, events, _):
            result = exercise(args, fixture, events, with_worker=True)
            if args.rust_driver:
                from firecracker_desktop_clients import browser, rust
                os.environ.update(GH_DESKTOP_RUST_DRIVER=str(args.rust_driver.resolve(strict=True)),
                                  GH_DESKTOP_BROWSER_CHANNEL=args.channel)
                with rust('link', fixture['origin'], fixture['issuer'], fixture['binding']) as fetch:
                    link = fetch()['url']
                with browser() as (identity, drive):
                    result['live_drivers'] = {'browser':identity, 'sdk':'rust',
                                              'handshake':drive('open',url=link)}
        result['delayed_synthetic_frame'] = first_frame(binary, bundle, 'desktop', args.channel)
        result['disconnected_before_first_frame'] = first_frame(binary, bundle, 'disconnect', args.channel)
    result['production_asset_bundle_sha256'] = digest
    result['unregistered_worker_status'] = offline_status
    if args.output:
        args.output.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(result, indent=2))


if __name__ == '__main__':
    try:
        main()
    except PlaywrightError as error:
        # An unsuccessful Playwright navigation can include the unconsumed ticket.
        raise SystemExit(f'Browser contract failed: {type(error).__name__}') from None
