"""Continue an unsaved editor window and an independent command through public KVM restore."""
import base64
from contextlib import closing
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timedelta, timezone
import hashlib
import json
import os
import sqlite3
import threading
from pathlib import Path
import re
import time
import uuid

import httpx
from goldenhoop import Client, Command
from firecracker_desktop_clients import browser, rust, screenshot


DESKTOP = '/usr/local/bin/goldenhoop-desktop'
RESIDENT = """import json, os, time
from pathlib import Path
with Path('command-starts').open('a') as marker:
    marker.write('started\\n')
identity = dict(pid=os.getpid(),
                start_ticks=int(Path('/proc/self/stat').read_text().rsplit(')', 1)[1].split()[19]),
                token=os.urandom(32).hex())
print(json.dumps(dict(identity, phase='ready')), flush=True)
release = Path('command-release')
while not release.exists():
    time.sleep(.05)
print(json.dumps(dict(identity, phase='resumed', release=release.read_text())), flush=True)
"""


def stdout_json(client, eid, *, live):
    """Read the readiness line of a live task, or its complete remaining output after restore."""
    stdout, stderr = bytearray(), bytearray()
    with closing(client.events(eid, _deadline=time.monotonic() + 60)) as stream:
        for event in stream:
            assert event['execution_id'] == eid, event
            kind, data = event['kind'], event['data']
            if kind in ('stdout', 'stderr'):
                assert data['encoding'] == 'base64', event
                (stdout if kind == 'stdout' else stderr).extend(base64.b64decode(data['data'], validate=True))
                if live and b'\n' in stdout:
                    return json.loads(stdout)
            elif kind == 'completed':
                assert not live and data['state'] == 'succeeded' and data['exit_code'] == 0, (data, stderr)
                assert data['id'] == eid and data['cleanup'] == 'complete', data
                return json.loads(stdout)
    raise AssertionError(f'execution {eid} ended without the expected output: {stdout!r}, {stderr!r}')


def window(value, expected_text):
    assert value['text'] == expected_text and value['title'].startswith('*') and 'Mousepad' in value['title'], value
    assert value['uid'] == 1000 and value['display'] == ':1', value
    assert re.fullmatch(r'RFB \d{3}\.\d{3}', value['rfb_banner']), value
    identity = tuple(value[field] for field in ('pid', 'start_ticks', 'window_id'))
    assert all(isinstance(field, int) and field > 0 for field in identity), value
    return identity


def failure_cleanup(client, workspace, endpoint, token, database, root, sandboxes, snapshots, evidence):
    """Discover this fixture's lineage, and discard an already hibernated generation without booting."""
    assert workspace == sandboxes[0] and str(uuid.UUID(workspace)) == workspace
    def lineage():
        with closing(sqlite3.connect(database.as_uri()+'?mode=ro', uri=True)) as db:
            rows = db.execute('SELECT generation,sandbox_id,hibernate_snapshot_id,resume_sandbox_id '
                              'FROM desktop_workspace_generations WHERE workspace_id=? ORDER BY generation',
                              (workspace,)).fetchall()
        for i,(g,s,cap,target) in enumerate(rows):
            assert g == i+1 and s == (rows[i-1][3] if i else workspace)
            if target and target not in sandboxes:
                sandboxes.append(str(uuid.UUID(target)))
            if cap and cap not in snapshots:
                snapshots.append(str(uuid.UUID(cap)))
        return rows

    lineage()  # also covers loss of an admitted restore reply
    try:
        until = time.monotonic()+180
        requested = None
        while time.monotonic() < until:
            state = client.workspace_desktop_state(workspace)
            assert state['workspace_id'] == workspace
            g, s, phase = state['generation'], state['sandbox_id'], state['phase']
            rows = lineage()
            assert len(rows) >= g and rows[g-1][:2] == (g,s)
            if requested is not None:
                assert requested == (g,s) and phase in ('hibernated','discarding','discarded')
            if phase == 'hibernated':
                # Strictly bound, idempotent, and intentionally never calls resume.
                requested = (g,s)
                admission = client.discard_workspace(workspace,g)
                assert (admission['workspace_id'],admission['generation'],admission['sandbox_id']) == (workspace,g,s)
                assert admission['phase'] in ('discarding','discarded')
            elif phase == 'discarded':
                cap = rows[g-1][2]
                assert cap and rows[g-1][3] is None
                snapshot = client.snapshot(cap)
                assert (snapshot['source_sandbox_id'],snapshot['state'],snapshot['cleanup']) == (s,'collected','complete')
                checkpoint = root/'checkpoints'
                native = json.loads((checkpoint/f'capture-{uuid.UUID(cap)}.json').read_bytes())
                owner = native['intent']['source']
                assert owner['capture'] == cap and owner['sandbox'] == s and native['phase'] == 'collected'
                for role in ('state','memory','disk'):
                    assert not os.path.lexists(checkpoint/f'capture-{cap}-{role}.bin')
                evidence.update(workspace_id=workspace,sandbox_id=s,generation=g,snapshot_id=cap,
                                phase='discarded',native_phase=native['phase'],objects_absent=True)
                # Verify a second SDK can safely repeat the same generation after physical GC.
                with rust('discard',endpoint,token,state) as replay:
                    assert replay() == state
                evidence['rust_replay'] = 'discarded'
                return
            elif phase in ('active','unavailable','failed'):
                return
            else:
                assert phase in ('hibernating','resuming','discarding')
            time.sleep(.2)
        raise TimeoutError('desktop discard did not settle')
    finally:
        lineage()


def exercise(client, endpoint, token, cfg, complete, terminate, record, manager, report, sandboxes, snapshots):
    observed = report['observations']['desktop'] = {}
    probe_dir = Path(cfg['data_root']) / 'memory-probes'
    probes = [json.loads(path.read_bytes()) for path in probe_dir.glob('*.json')]
    assert len(probes) == 1 and probes[0]['checked'] and probes[0]['collected'], probes
    observed['memory_capability_probe'] = probes[0]
    for probe_vm in (probes[0]['source'], probes[0]['target']):
        native = record(probe_vm['id'])
        assert native['phase'] == 'collected' and not any(manager.observe(native)['paths'].values()), native

    request = {'profile': 'local-firecracker', 'image': cfg['image'], 'ttl_seconds': 1200,
               'resources': {'cpu_millis': 1000, 'memory_bytes': 512 * 1024**2, 'pids': 256},
               'required_capabilities': ['commands', 'files', 'memory_snapshot', 'network_isolation']}

    def desktop(sid, *args):
        output = client.run(sid, Command([DESKTOP, *args], timeout_seconds=60, max_output_bytes=16384))
        done = output.execution
        assert done['state'] == 'succeeded' and done['exit_code'] == 0 and done['cleanup'] == 'complete', (done, output.stderr)
        if args != ('stop',):
            return json.loads(output.stdout)

    def collect_vm(sid):
        native = record(sid)
        terminate(sid)
        samples = []
        manager.wait_collected(native, time.monotonic() + 10, samples)
        return {'sandbox': client.sandbox(sid), 'owner': native['owner'], 'host': samples[-1]}

    created = client.create(request, 'desktop-source')
    source = created['sandbox']['id']
    sandboxes.append(source)
    observed['source'] = source
    complete(created['operation'])

    def rust_call(action, b, **args):
        with rust(action, endpoint, token, b, **args) as execute:
            return execute()

    initial = {'workspace_id':source, 'sandbox_id':source, 'generation':1}
    gui = client.start_desktop_service(source, 1140, 'start-desktop')['id']
    assert rust_call('start', initial, key='start-desktop') == gui
    gui_ready = observed['desktop_ready'] = stdout_json(client, gui, live=True)
    assert gui_ready['ready'] is True, gui_ready
    job = client.start(source, Command(['python3', '-c', RESIDENT], timeout_seconds=1140,
                                      max_output_bytes=4096), 'start-command')['id']
    ready = stdout_json(client, job, live=True)
    assert ready['phase'] == 'ready' and re.fullmatch('[0-9a-f]{64}', ready['token']), ready
    assert ready['pid'] > 0 and ready['start_ticks'] > 0, ready
    def resident_identity(value):
        return {**{k:value[k] for k in ('pid','start_ticks','phase')},
                'ram_nonce_sha256':hashlib.sha256(bytes.fromhex(value['token'])).hexdigest()}
    observed['resident_ready'] = resident_identity(ready)

    text = 'unsaved-' + uuid.uuid4().hex
    before = observed['window_before_capture'] = desktop(source, 'seed', text)
    original_window = window(before, text)
    assert before['pid'] != ready['pid'], (before, ready)
    assert client.read_file(source, 'command-starts') == b'started\n'
    running = observed['source_executions'] = {eid: client.execution(eid) for eid in (gui, job)}
    assert all(e['sandbox_id'] == source and e['state'] == 'running' and e['started_at']
               for e in running.values()), running
    report['cases'].append('unsaved_editor_and_independent_RAM_command_live_in_one_guest_before_capture')

    enroll = client.enroll_workspace_desktop(source)
    bound = client.workspace_desktop(source)
    assert rust_call('enroll',initial) == enroll == bound and bound['generation'] == 1 and bound['sandbox_id'] == source
    current_gui, current_job = gui, job
    cycles = observed['generations'] = []
    target = source
    output = os.environ.get('GH_DESKTOP_PRIVATE_SCREENSHOTS')
    screenshots = (Path(output).resolve(strict=True) / ('desktop-' + source)) if output else None

    def state(phase, generation):
        deadline = time.monotonic()+180
        while True:
            value = client.workspace_desktop_state(source)
            if value['phase'] == phase and value['generation'] == generation:
                return value
            assert value['phase'] not in ('failed', 'unavailable') and time.monotonic() < deadline, value
            time.sleep(.15)

    def simultaneous(action, b):
        py = client.hibernate_workspace if action == 'hibernate' else client.resume_workspace
        with rust(action, endpoint, token, b) as run_rust, ThreadPoolExecutor(2) as pool:
            barrier = threading.Barrier(2, timeout=10)
            def request(f):
                barrier.wait()
                return f()
            first = pool.submit(request, lambda: py(source, b['generation']))
            second = pool.submit(request, run_rust)
            return {'python': first.result(), 'rust': second.result()}

    def geometry(sid, xid):
        # Ask guest X11 independently of the browser, using the desktop user's Xauthority.
        script = """import json,os,re,subprocess,sys
os.environ.update(DISPLAY=':1',XAUTHORITY='/tmp/goldenhoop-desktop/Xauthority',LANG='C')
geo=subprocess.check_output(['xwininfo','-id',sys.argv[1]],text=True)
fields=[int(re.search(k+r':\\s*(-?\\d+)',geo)[1]) for k in ['Absolute upper-left X','Absolute upper-left Y','Width','Height']]
pointer=subprocess.check_output(['xdotool','getmouselocation','--shell'],text=True)
print(json.dumps([fields,[int(re.search(r'^'+k+r'=(\\d+)',pointer,re.M)[1]) for k in ['X','Y']]]))"""
        result = client.run(sid, Command(['python3','-c',script,str(xid)], timeout_seconds=15))
        assert result.execution['exit_code'] == 0 and result.execution['cleanup'] == 'complete', result.stderr
        return json.loads(result.stdout)

    def ready_for_capture(sid):
        # A terminal command output ACK prevents memory admission until the worker
        # settles it. Observe that precondition; do not retry the competing SDK calls.
        deadline = time.monotonic()+20
        db = (Path(cfg['data_root']).parent/'public.db').as_uri() + '?mode=ro'
        with closing(sqlite3.connect(db, uri=True)) as conn:
            while conn.execute('SELECT 1 FROM execution_output_acks WHERE sandbox_id=? LIMIT 1',(sid,)).fetchone():
                assert time.monotonic() < deadline, 'terminal command output ACK remained pending'
                time.sleep(.1)

    with browser() as (browser_info, drive):
        observed['browser'] = browser_info
        for generation in (1, 2, 3):
            sid = target
            bound = client.workspace_desktop(source)
            assert bound['generation'] == generation and bound['sandbox_id'] == sid
            trace = {'binding':bound, 'stage_unix_ms':{}}
            def mark(stage):
                trace['stage_unix_ms'][stage] = time.time_ns() // 1_000_000
            cycles.append(trace)
            # Use only a short-lived scoped grant in this viewer. The browser never
            # inherits the issuer/admin bearer and never sees a long-lived token.
            issued = client.issue_api_key({'permissions':['read','execute'],
                'resources':{'sandboxes':sorted({source,sid})},
                'expires_at':(datetime.now(timezone.utc)+timedelta(minutes=10)).isoformat()})
            try:
                if generation == 2:
                    with rust('link', endpoint, issued['token'], bound) as run:
                        url = run()['url']
                    trace['viewer_sdk'] = 'rust'
                else:
                    with Client(endpoint, issued['token']) as scoped:
                        url = scoped.desktop_viewer_link(bound).url
                    trace['viewer_sdk'] = 'python'
                mark('attach_start')
                trace['attach'] = drive('open', url=url)
                mark('attach_connected')
                mark('observe_start')
                before_reconnect = desktop(sid, 'observe')
                mark('observe_end')
                assert window(before_reconnect, text) == original_window and before_reconnect['title'] == before['title']
                mark('first_screen_start')
                trace['before_input'] = screenshot(drive, f'g{generation}-before', screenshots)
                mark('first_screen_verified')
                (x,y,w,h), prior_pointer = geometry(sid, original_window[2])
                candidates = [(x+w//3,y+h//2), (x+2*w//3,y+2*h//3)]
                point = next(p for p in candidates if 0 < p[0] < 1024 and 0 < p[1] < 768
                             and max(abs(a-b) for a,b in zip(p,prior_pointer)) > 5)
                suffix = '-g'+str(generation)+'-'+uuid.uuid4().hex[:10]
                trace['input'] = drive('input', point=point, text=suffix)
                text += suffix
                deadline = time.monotonic()+10
                while True:
                    edited = desktop(sid, 'observe')
                    if edited['text'] == text:
                        break
                    assert time.monotonic()<deadline, 'browser keyboard edit not observed by guest AT-SPI'
                    time.sleep(.1)
                assert window(edited,text) == original_window
                _, new_pointer = geometry(sid, original_window[2])
                assert max(abs(a-b) for a,b in zip(point,new_pointer)) <= 2, (point,new_pointer)
                trace.update(guest_pointer=new_pointer, window=edited)
                trace['after_input'] = screenshot(drive, f'g{generation}-after', screenshots,
                                                  different_from=trace['before_input']['png_sha256'])
                assert trace['after_input']['png_sha256'] != trace['before_input']['png_sha256']
                if generation < 3:
                    # Exercise each SDK's native guest actions independently of the browser input.
                    # Verify effects with a real X11 window, a PNG and the original live GTK buffer.
                    def action(name, arg=None):
                        key = str(uuid.uuid4())
                        if generation == 2:
                            params = {'point':arg} if name == 'click' else {'text':arg} if arg else {}
                            return rust_call(name, bound, key=key, **params)
                        if name == 'click':
                            client.desktop_click(bound, *arg, 1, key)
                        elif name == 'screenshot':
                            png = client.desktop_screenshot(bound,key)
                            assert png[16:24] == bytes.fromhex('0000040000000300')
                            return {'size':[1024,768], 'png_bytes':len(png),'png_sha256':hashlib.sha256(png).hexdigest()}
                        else:
                            getattr(client,'desktop_'+name)(bound,arg,key)
                    action('launch','xterm')
                    activate = client.run(sid, Command(['env','DISPLAY=:1',
                        'XAUTHORITY=/tmp/goldenhoop-desktop/Xauthority','xdotool','search','--onlyvisible',
                        '--class','^XTerm$','windowactivate','--sync','getactivewindow'], timeout_seconds=10))
                    assert activate.execution['exit_code'] == 0 and int(activate.stdout) > 0
                    shown = action('screenshot')
                    assert shown['png_bytes'] > 1000
                    action('key','alt+F4')  # close the observed xterm, never the retained editor
                    ensure_closed = client.run(sid, Command(['sh','-c',
                        "export DISPLAY=:1 XAUTHORITY=/tmp/goldenhoop-desktop/Xauthority; "
                        "for i in $(seq 60); do if ! xdotool search --onlyvisible --class '^XTerm$' >/dev/null; "
                        "then exit 0; fi; sleep 0.1; done; exit 1"],timeout_seconds=10))
                    assert ensure_closed.execution['exit_code'] == 0
                    sdk_point = candidates[0] if tuple(point) != candidates[0] else candidates[1]
                    action('click',sdk_point)
                    _, sdk_pointer = geometry(sid, original_window[2])
                    assert tuple(sdk_pointer) == sdk_point
                    action('key','ctrl+End')
                    marker = '-sdk-'+uuid.uuid4().hex[:10]
                    action('type',marker)
                    text += marker
                    sdk_edited = desktop(sid,'observe')
                    assert window(sdk_edited,text) == original_window
                    image = action('screenshot')
                    assert image['png_sha256'] != shown['png_sha256'] and image['png_bytes'] > 1000
                    trace['sdk_actions'] = {'client':'rust' if generation == 2 else 'python',
                        'xterm_xid':int(activate.stdout),'xterm_screen':shown,'edited_screen':image,
                        'pointer':sdk_pointer,'title':sdk_edited['title'],'text_observed':True}
                assert client.read_file(sid, 'command-starts') == b'started\n'
                if generation == 3:
                    break
                ready_for_capture(sid)
                active_vms = {s['id'] for s in client.list()['items']}
                original_vm = record(sid)
                assert original_vm['phase'] == 'running' and original_vm['process'] and original_vm['supervisor']
                trace['hibernate_calls'] = simultaneous('hibernate', bound)
                for s in trace['hibernate_calls'].values():
                    assert s['generation'] == generation and s['phase'] in ('hibernating','hibernated'), s
                trace['socket_closed_by_hibernation'] = drive('disconnected')
                trace['hibernated'] = state('hibernated', generation)
                same = client.hibernate_workspace(source,generation)
                assert same == trace['hibernated']
                snap = client.list_snapshots(sid)['items']
                assert len(snap) == 1 and snap[0]['source_sandbox_id'] == sid, snap
                snapshot = snap[0]['id']
                snapshots.append(snapshot)
                captured = client.snapshot(snapshot)
                assert captured['kind'] == 'memory_and_disk' and captured['state'] == 'ready'
                assert captured['manifest']['source_sandbox_id'] == sid
                native = record(sid)
                samples = []
                manager.wait_collected(original_vm, time.monotonic()+10, samples)
                assert native['owner'] == original_vm['owner'] and native['phase'] == 'collected'
                assert client.sandbox(sid)['cleanup'] == 'complete'
                trace.update(snapshot_id=snapshot, source_vm_owner=native['owner'], source_collection=samples[-1])
                trace['resume_calls'] = simultaneous('resume', bound)
                for s in trace['resume_calls'].values():
                    assert (s['generation'], s['phase']) in ((generation, 'resuming'), (generation+1, 'active')), s
                resumed_state = trace['resumed'] = state('active', generation+1)
                assert client.resume_workspace(source,generation) == resumed_state
                stale = httpx.post(f'{endpoint}/v1/workspaces/{source}/desktop/{generation}/tickets',
                                   headers={'Authorization':'Bearer '+token},trust_env=False,timeout=15)
                assert stale.status_code == 409 and stale.json()['code'] == 'conflict', stale.status_code
                trace['stale_generation_ticket_status'] = stale.status_code
                target = resumed_state['sandbox_id']
                assert {s['id'] for s in client.list()['items']} - active_vms == {target} and target not in sandboxes
                sandboxes.append(target)
                restored = client.snapshot_restoration(target)
                assert restored['snapshot_id'] == snapshot and restored['operation']['state'] == 'succeeded'
                bindings = {b['source_execution_id']:b['execution']['id'] for b in restored['executions']}
                assert set(bindings) == {current_gui,current_job} and len(set(bindings.values())) == 2
                assert not set(bindings).intersection(bindings.values())
                current_gui, current_job = bindings[current_gui], bindings[current_job]
                for old, new in ((gui,current_gui),(job,current_job)):
                    exe = client.execution(new)
                    assert exe['sandbox_id'] == target and exe['state'] == 'running'
                    assert exe['started_at'] == running[old]['started_at']
                trace.update(restored_executions=bindings, restore_operation=restored['operation']['id'])
            finally:
                mark('viewer_grant_revocation_started')
                client.revoke_api_key(issued['key']['id'])
    report['cases'] += ['real_browser_socket_mouse_key_and_rendered_screenshots_on_three_generations',
                        'real_Python_and_Rust_desktop_service_enroll_launch_screenshot_key_click_type',
                        'parallel_real_Rust_and_Python_SDK_hibernation_and_resume_produce_one_capture_and_one_successor_per_generation',
                        'two_rounds_physically_collect_the_previous_VM_before_restore_and_retain_editor_and_execution_identity']
    bindings = {gui:current_gui,job:current_job}
    release = uuid.uuid4().hex
    client.write_file(target, 'command-release', release.encode())
    resumed = stdout_json(client, bindings[job], live=False)
    assert resumed == dict(ready, phase='resumed', release=release), resumed
    observed['resident_after_restore'] = resident_identity(resumed)
    assert client.read_file(target, 'command-starts') == b'started\n'
    report['cases'].append('restored_command_retains_original_PID_RAM_nonce_and_one_disk_start_marker')
    desktop(target, 'stop')
    stopped = observed['desktop_stopped'] = stdout_json(client, bindings[gui], live=False)
    assert stopped == {'stopped': True}, stopped
    for old, new in bindings.items():
        done = client.wait_execution(new, timeout=45)
        assert done['state'] == 'succeeded' and done['exit_code'] == 0 and done['cleanup'] == 'complete', done
        observed.setdefault('completed_executions', {})[old] = done
    observed['target_collection'] = collect_vm(target)
    for snapshot in snapshots:
        complete(client.delete_snapshot(snapshot, 'collect-desktop-'+snapshot))
        deleted = client.snapshot(snapshot)
        assert deleted['state'] == 'collected' and deleted['cleanup'] == 'complete', deleted
        observed.setdefault('snapshot_collection', []).append(deleted['id'])
    report['cases'].append('retained_desktop_and_command_completed_and_target_VM_and_snapshot_collected')
    observed['completed_kvm_cycles'] = 2
    observed['windows_edge_against_kvm'] = browser_info['os'] == 'Windows' and browser_info['channel'] == 'msedge'
    report['scope'] = (f"Two real KVM hibernation cycles, three browser-attached generations, and native "
                       f"Python/Rust desktop actions; browser was {browser_info['channel']} "
                       f"{browser_info['version']} on {browser_info['os']}.")
