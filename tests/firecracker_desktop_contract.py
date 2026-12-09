"""Continue an unsaved editor window and an independent command through public KVM restore."""
import base64
from contextlib import closing
import json
from pathlib import Path
import re
import time
import uuid

from goldenhoop import Command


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


def exercise(client, cfg, complete, terminate, record, manager, report, sandboxes, snapshots):
    observed = report['observations']['desktop'] = {}
    probe_dir = Path(cfg['data_root']) / 'memory-probes'
    probes = [json.loads(path.read_bytes()) for path in probe_dir.glob('*.json')]
    assert len(probes) == 1 and probes[0]['checked'] and probes[0]['collected'], probes
    observed['memory_capability_probe'] = probes[0]
    for probe_vm in (probes[0]['source'], probes[0]['target']):
        native = record(probe_vm['id'])
        assert native['phase'] == 'collected' and not any(manager.observe(native)['paths'].values()), native

    request = {'profile': 'local-firecracker', 'image': cfg['image'], 'ttl_seconds': 600,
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

    gui = client.start(source, Command([DESKTOP, 'serve'], timeout_seconds=540,
                                      max_output_bytes=16384), 'start-desktop')['id']
    gui_ready = observed['desktop_ready'] = stdout_json(client, gui, live=True)
    assert gui_ready['ready'] is True, gui_ready
    job = client.start(source, Command(['python3', '-c', RESIDENT], timeout_seconds=540,
                                      max_output_bytes=4096), 'start-command')['id']
    ready = observed['resident_ready'] = stdout_json(client, job, live=True)
    assert ready['phase'] == 'ready' and re.fullmatch('[0-9a-f]{64}', ready['token']), ready
    assert ready['pid'] > 0 and ready['start_ticks'] > 0, ready

    text = 'unsaved-' + uuid.uuid4().hex
    before = observed['window_before_capture'] = desktop(source, 'seed', text)
    original_window = window(before, text)
    assert before['pid'] != ready['pid'], (before, ready)
    assert client.read_file(source, 'command-starts') == b'started\n'
    running = observed['source_executions'] = {eid: client.execution(eid) for eid in (gui, job)}
    assert all(e['sandbox_id'] == source and e['state'] == 'running' and e['started_at']
               for e in running.values()), running
    report['cases'].append('unsaved_editor_and_independent_RAM_command_live_in_one_guest_before_capture')

    capture = client.create_snapshot(source, {'kind': 'memory_and_disk'}, 'capture-desktop')
    snapshot = capture['snapshot']['id']
    snapshots.append(snapshot)
    observed['snapshot_admission'] = capture
    complete(capture['operation'])
    captured = observed['snapshot_ready'] = client.snapshot(snapshot)
    assert captured['state'] == 'ready' and captured['kind'] == 'memory_and_disk', captured
    assert captured['manifest']['source_sandbox_id'] == source, captured
    observed['source_collection'] = collect_vm(source)
    report['cases'].append('memory_and_disk_snapshot_ready_and_original_VM_physically_collected_before_restore')

    restore = client.restore_snapshot(snapshot, {'target': request}, 'restore-desktop')
    target = restore['sandbox']['id']
    sandboxes.append(target)
    observed['restore_admission'] = restore
    assert target != source and restore['operation']['resource_id'] == target, restore
    complete(restore['operation'])
    restored = client.snapshot_restoration(target)
    assert restored['operation']['id'] == restore['operation']['id'] and restored['sandbox']['state'] == 'running', restored
    bindings = {b['source_execution_id']: b['execution']['id'] for b in restored['executions']}
    assert len(restored['executions']) == len(set(bindings.values())) == 2 and set(bindings) == {gui, job}, bindings
    assert not set(bindings).intersection(bindings.values()), bindings
    assert {b['source_execution_id']: b['execution']['id'] for b in restore['executions']} == bindings, restore
    observed['restored_executions'] = {old: client.execution(new) for old, new in bindings.items()}
    for old, current in observed['restored_executions'].items():
        assert current['sandbox_id'] == target and current['state'] == 'running', current
        assert current['started_at'] == running[old]['started_at'], current

    after = observed['window_after_restore'] = desktop(target, 'observe')
    assert window(after, text) == original_window and after['title'] == before['title'], after
    suffix = '-continued-' + uuid.uuid4().hex
    edited = observed['window_after_edit'] = desktop(target, 'append', '--', suffix)
    assert window(edited, text + suffix) == original_window, edited
    report['cases'].append('original_dirty_window_text_and_process_survive_restore_and_accept_new_input')

    release = uuid.uuid4().hex
    client.write_file(target, 'command-release', release.encode())
    resumed = observed['resident_after_restore'] = stdout_json(client, bindings[job], live=False)
    assert resumed == dict(ready, phase='resumed', release=release), resumed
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
    complete(client.delete_snapshot(snapshot, 'collect-desktop'))
    deleted = observed['snapshot_collection'] = client.snapshot(snapshot)
    assert deleted['state'] == 'collected' and deleted['cleanup'] == 'complete', deleted
    report['cases'].append('retained_desktop_and_command_completed_and_target_VM_and_snapshot_collected')
