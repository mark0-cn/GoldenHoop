"""Actual public disk-only lifecycle. Python submits and observes Rust effects."""
import asyncio
import copy
import json
import os
from pathlib import Path
import subprocess
import time
import uuid

import httpx
from goldenhoop import ApiError, AsyncClient, Command


def exercise(client, endpoint, token, cli, native, config, fixture, root,
             manager, start, stop, report, sandboxes, snapshots):
    cfg = json.loads(config.read_bytes())
    seen = report['observations']['public_rootfs'] = {}
    environment = dict(os.environ, GOLDENHOOP_ENDPOINT=endpoint, GOLDENHOOP_API_TOKEN=token,
                       DOCKER_HOST='unix:///var/empty/goldenhoop-no-docker.sock')

    def complete(operation):
        value = client.wait_operation(operation['id'], timeout=150)
        assert value['state'] == 'succeeded', value
        return value

    def record(sid):
        return json.loads((root/'records'/f'{uuid.UUID(sid)}.json').read_bytes())

    def handle(value):
        owner = value['owner']
        return dict(sandbox_id=owner['sandbox_id'], profile='local-firecracker',
                    backend_ref='fc1:'+owner['installation_id']+':'+owner['generation'])

    def native_call(value, expected=True):
        path = fixture/'rootfs-public-native-request.json'
        path.write_text(json.dumps(value)); path.chmod(0o600)
        answer = subprocess.run([str(native), 'driver-call', '--config', str(config), '--request', str(path)],
                                capture_output=True, timeout=160)
        response = json.loads(answer.stdout)
        assert answer.returncode == (0 if expected else 2) and response['ok'] is expected, response
        return response['data'] if expected else response['error']

    def command(*args):
        result = subprocess.run([str(cli), *args], env=environment, capture_output=True,
                                timeout=40, check=True)
        return json.loads(result.stdout)

    proofs = [json.loads(path.read_bytes()) for path in (root/'rootfs-probes').glob('*.json')]
    assert len(proofs) == 1 and proofs[0]['checked'] and proofs[0]['collected'], proofs
    proof = proofs[0]
    seen['capability_probe'] = dict(receipt=proof, generations=[])
    for sid in [proof['source']['id'], proof['target']['id']]:
        value = record(sid)
        observed = manager.observe(value)
        assert value['phase'] == 'collected' and not any(observed['paths'].values()), observed
        assert all(not p['present'] or p.get('identity_start_matches') is False
                   for p in observed['processes'].values()), observed
        seen['capability_probe']['generations'].append(dict(owner=value['owner'], observation=observed))
    closed = native_call(dict(operation='rootfs_collect', handle=proof['source_handle'], capture=proof['capture']))
    assert closed['disk_absent'] and closed['reserved_bytes'] == 0
    seen['capability_probe']['content_collection'] = closed
    report['cases'].append('rootfs_capability_requires_actual_capture_inspection_fresh_boot_execution_and_positive_probe_collection')

    request = dict(profile='local-firecracker', image=cfg['image'], ttl_seconds=300,
                   resources=dict(cpu_millis=500, memory_bytes=256*1024**2, pids=32),
                   required_capabilities=['commands', 'files', 'pause', 'network_isolation', 'rootfs_snapshot', 'artifacts'])
    admitted = client.create(request, 'rootfs-public-source')
    source = admitted['sandbox']['id']; sandboxes.append(source)
    complete(admitted['operation'])
    payload = ('rootfs-public-'+uuid.uuid4().hex).encode()
    client.write_file(source, 'rootfs-public-disk', payload)
    program = ("from pathlib import Path\nimport os,time\n"
               "p=Path('/workspace/rootfs-public-counter'); t=p.with_suffix('.next'); n=0\n"
               "while True:\n n+=1; t.write_text(str(n)); os.replace(t,p); time.sleep(.02)\n")
    execution = client.start(source, Command(['python3', '-c', program], timeout_seconds=260,
                                             max_output_bytes=512), 'rootfs-public-source-execution')
    deadline = time.monotonic()+20
    while True:
        original = client.execution(execution['id'])
        if original['state'] == 'running' and original['started_at']:
            try:
                if int(client.read_file(source, 'rootfs-public-counter')) >= 2:
                    break
            except ApiError as error:
                assert error.code == 'not_found', error
        assert time.monotonic() < deadline, original
        assert original['state'] in ['pending', 'running'], original
        time.sleep(.05)

    # Raw REST, synchronous Python and Rust client all retry the same intent.
    response = httpx.post(endpoint+f'/v1/sandboxes/{source}/snapshots',
        headers={'authorization':'Bearer '+token, 'idempotency-key':'rootfs-public-capture'},
        json={'kind':'rootfs'}, timeout=30, trust_env=False)
    seen['REST_capture_response'] = dict(status=response.status_code, body=response.json())
    response.raise_for_status()
    captured = response.json()
    snapshot = captured['snapshot']['id']; snapshots.append(snapshot)
    complete(captured['operation'])
    ready = client.snapshot(snapshot)
    seen['capture_ready'] = ready
    assert ready['kind'] == 'rootfs' and ready['state'] == 'ready', ready
    assert ready['manifest']['source_sandbox_id'] == source
    assert client.create_snapshot(source, {'kind':'rootfs'}, 'rootfs-public-capture')['snapshot']['id'] == snapshot
    assert command('snapshots', 'create', source, '--kind', 'rootfs', '--idempotency-key',
                   'rootfs-public-capture', '--no-wait')['snapshot']['id'] == snapshot
    assert command('snapshots', 'get', snapshot)['state'] == 'ready'
    assert client.execution(execution['id'])['state'] == 'running'
    report['cases'].append('REST_Python_SDK_and_Rust_CLI_capture_exact_retry_share_one_Ready_disk_while_original_source_continues')

    targets = []
    for index, pids in enumerate([48, 64]):
        target_request = copy.deepcopy(request)
        target_request['resources']['pids'] = pids
        target_request['ttl_seconds'] = 240
        restore = {'target':target_request}
        key = 'rootfs-public-target-'+str(index)
        if index == 0:
            reply = client.restore_snapshot(snapshot, restore, key)
        else:
            path = fixture/'rootfs-public-target.json'
            path.write_text(json.dumps(restore)); path.chmod(0o600)
            reply = command('snapshots', 'restore', snapshot, '--request', str(path),
                            '--idempotency-key', key, '--no-wait')
        sid = reply['sandbox']['id']; sandboxes.append(sid)
        complete(reply['operation'])
        current = client.snapshot_restoration(sid)
        assert current['sandbox']['state'] == 'running' and current['executions'] == [], current
        assert current['sandbox']['resources'] == target_request['resources']
        actual = record(sid)
        assert actual['rootfs_boot']['target']['reference']['capture'] == snapshot
        assert actual['resources']['pids'] == pids and actual['phase'] == 'running'
        assert client.read_file(sid, 'rootfs-public-disk') == payload
        missing = native_call(dict(operation='rpc', handle=handle(actual),
                                   request=dict(method='inspect', id=execution['id'])))
        assert missing['status'] == 'error' and missing['data']['code'] == 'not_found', missing
        frozen = client.read_file(sid, 'rootfs-public-counter')
        time.sleep(.15)
        assert client.read_file(sid, 'rootfs-public-counter') == frozen
        targets.append(dict(id=sid, request=restore, key=key, reply=current, record=actual, counter=frozen.decode()))
    assert len({record(source)['owner']['generation'], *(t['record']['owner']['generation'] for t in targets)}) == 3
    assert len({source, *(t['id'] for t in targets)}) == 3
    seen['targets'] = targets
    report['cases'].append('two_actual_fresh_rootfs_targets_accept_different_resources_without_retained_executions_or_counter_writers')
    changed = copy.deepcopy(targets[0]['request'])
    changed['target']['resources']['cpu_millis'] = 750
    try:
        client.restore_snapshot(snapshot, changed, targets[0]['key'])
    except ApiError as error:
        assert error.code == 'conflict', error
    else:
        raise AssertionError('changed rootfs request reused an existing target intent')

    async def observe_async():
        async with AsyncClient(endpoint, token) as owner:
            assert (await owner.snapshot(snapshot))['id'] == snapshot
            for target in targets:
                current = await owner.snapshot_restoration(target['id'])
                assert current['sandbox']['state'] == 'running' and current['executions'] == []
                assert await owner.read_file(target['id'], 'rootfs-public-disk') == payload
    asyncio.run(observe_async())
    report['cases'].append('asynchronous_Python_SDK_observes_same_rootfs_snapshot_and_both_independent_targets')

    deletion = command('snapshots', 'delete', snapshot, '--idempotency-key', 'rootfs-public-content-gc', '--no-wait')
    complete(deletion)
    assert client.snapshot(snapshot)['state'] == 'collected' and client.snapshot(snapshot)['cleanup'] == 'complete'
    assert not os.path.lexists(root/'rootfs'/f'capture-{snapshot}.disk')
    for index, target in enumerate(targets):
        client.write_file(target['id'], 'rootfs-public-disk', ('independent-'+str(index)).encode())
        assert client.restore_snapshot(snapshot, target['request'], target['key'])['sandbox']['id'] == target['id']
    assert client.read_file(source, 'rootfs-public-disk') == payload
    for index, target in enumerate(targets):
        assert client.read_file(target['id'], 'rootfs-public-disk') == ('independent-'+str(index)).encode()
        result = client.run(target['id'], Command(['python3', '-c', f"print('independent-{index}',end='')"]))
        assert result.stdout == ('independent-'+str(index)).encode() and result.execution['cleanup'] == 'complete'
    before_admission = {item['id'] for item in client.list()['items']}
    before_journals = sorted(path.name for path in (root/'records').glob('*.json'))
    try:
        client.restore_snapshot(snapshot, targets[0]['request'], 'rootfs-public-new-target-after-gc')
    except ApiError as error:
        assert error.code == 'invalid_state', error
    else:
        raise AssertionError('collected rootfs content admitted a new target')
    assert {item['id'] for item in client.list()['items']} == before_admission
    assert sorted(path.name for path in (root/'records').glob('*.json')) == before_journals
    report['cases'].append('Rust_CLI_content_GC_preserves_two_live_independent_writable_targets_and_exact_retry_but_refuses_new_copy')

    before = {sid: record(sid) for sid in [source, *(t['id'] for t in targets)]}
    counter = int(client.read_file(source, 'rootfs-public-counter'))
    stop('worker', kill=True)
    death = manager.hard_kill()
    assert death['actual_process_absent'] and death['exit_status'] == -9
    owner = manager.start()
    start('worker')
    seen['manager_death'] = dict(death=death, recovered=owner, generations=[])
    for sid, previous in before.items():
        current = record(sid)
        for field in ['owner', 'process', 'supervisor', 'rootfs_boot']:
            assert current.get(field) == previous.get(field), field
        observed = manager.observe(current)
        assert all(observed['paths'].values()), observed
        assert all(p['present'] and p['identity_start_matches'] for p in observed['processes'].values()), observed
        seen['manager_death']['generations'].append(dict(owner=current['owner'], observation=observed))
    after = [json.loads(path.read_bytes()) for path in (root/'rootfs-probes').glob('*.json')]
    assert len(after) == 1 and after[0]['id'] == proof['id'] and after[0]['checked'] and after[0]['collected']
    assert 'rootfs_snapshot' in client.profiles()[0]['capabilities']
    for target in targets:
        retried = client.restore_snapshot(snapshot, target['request'], target['key'])
        assert retried['sandbox']['id'] == target['id'] and retried['executions'] == []
        assert command('snapshots', 'restoration', target['id'])['sandbox']['state'] == 'running'
    actual = client.execution(execution['id'])
    assert actual['state'] == 'running' and actual['started_at'] == original['started_at']
    assert int(client.read_file(source, 'rootfs-public-counter')) > counter
    report['cases'].append('worker_and_manager_SIGKILL_preserve_same_original_source_two_targets_collected_probe_and_exact_restore_retries_without_spare_VM_capacity')

    # All three original VMs still occupy the installation. A fresh target
    # cannot acquire a VM before cancellation, including across worker death.
    second = client.create_snapshot(source, {'kind':'rootfs'}, 'rootfs-public-cancel-source')
    cancel_snapshot = second['snapshot']['id']; snapshots.append(cancel_snapshot)
    complete(second['operation'])
    assert client.snapshot(cancel_snapshot)['state'] == 'ready'
    request = targets[1]['request']
    pending = client.restore_snapshot(cancel_snapshot, request, 'rootfs-public-cancel-target')
    pending_id = pending['sandbox']['id']; sandboxes.append(pending_id)
    cancellation = seen['pending_target_cancellation'] = dict(admission=pending)
    assert pending['executions'] == []
    assert not (root/'records'/f'{pending_id}.json').exists()
    termination = client.terminate(pending_id, 'rootfs-public-cancel')
    stop('worker', kill=True)
    start('worker')
    complete(termination)
    value = client.sandbox(pending_id)
    assert value['state'] == 'terminated' and value['cleanup'] == 'complete', value
    old = client.operation(pending['operation']['id'])
    assert old['state'] == 'cancelled', old
    assert not (root/'records'/f'{pending_id}.json').exists()
    assert not (root/'rootfs'/f'boot-{pending_id}.json').exists()
    closure_path = root/'restore-closures'/f'{pending_id}.json'
    closure = json.loads(closure_path.read_bytes())
    assert closure['target'] == pending_id and closure['restoration'] == pending['operation']['id']
    assert closure['installation'] == cfg['installation_id']
    native_request = copy.deepcopy(request['target'])
    native_request['required_capabilities'] = [cap for cap in native_request['required_capabilities'] if cap != 'artifacts']
    late = native_call(dict(operation='create', sandbox=pending['sandbox'], request=native_request), expected=False)
    assert late['code'] == 'invalid_state', late
    assert json.loads(closure_path.read_bytes()) == closure
    repeated = client.restore_snapshot(cancel_snapshot, request, 'rootfs-public-cancel-target')
    assert repeated['sandbox']['id'] == pending_id and repeated['sandbox']['state'] == 'terminated'
    assert repeated['executions'] == [] and not (root/'records'/f'{pending_id}.json').exists()
    complete(client.delete_snapshot(cancel_snapshot, 'rootfs-public-cancel-content-gc'))
    collected = client.snapshot(cancel_snapshot)
    assert collected['state'] == 'collected' and collected['cleanup'] == 'complete'
    cancellation.update(collected_target=value, cancelled_operation=old, original_closure=closure,
        late_native_create_error=late, collected_snapshot=collected,
        no_native_journal=True, no_source_boot_reference=True)
    assert client.execution(execution['id'])['state'] == 'running'
    assert all(client.sandbox(target['id'])['state'] == 'running' for target in targets)
    report['cases'].append('public_rootfs_target_cancellation_before_VM_allocation_survives_worker_SIGKILL_closes_original_ID_refuses_late_create_and_releases_source_content')


def collect(cfg, manager, native, config, fixture):
    """After native drain, collect only original probe/public content owners."""
    from firecracker_rootfs_inspector_parent_contract import collect_owned, observe_owned
    from firecracker_rootfs_coldboot_contract import collect_observed
    root = Path(cfg['data_root'])

    def record(sid):
        return json.loads((root/'records'/f'{uuid.UUID(sid)}.json').read_bytes())

    def call(value):
        path = fixture/'rootfs-public-collect-request.json'
        path.write_text(json.dumps(value)); path.chmod(0o600)
        result = subprocess.run([str(native), 'driver-call', '--config', str(config), '--request', str(path)],
                                capture_output=True, timeout=160)
        answer = json.loads(result.stdout)
        assert result.returncode == 0 and answer['ok'], answer
        return answer['data']

    result = dict(result='failed')
    try:
        # The ordinary public finalizer already drained and closed this manager.
        # Reopen the same installation explicitly for original-owner GC; the
        # hard-kill recovery helper intentionally does not reopen clean exits.
        if manager.process is None or manager.process.poll() is not None:
            manager.start()
        else:
            manager.ensure_collection_owner()
        for path in sorted((root/'records').glob('*.json')):
            value = json.loads(path.read_bytes()); owner = value['owner']
            assert owner['installation_id'] == cfg['installation_id']
            call(dict(operation='remove', handle=dict(sandbox_id=owner['sandbox_id'], profile='local-firecracker',
                backend_ref='fc1:'+owner['installation_id']+':'+owner['generation'])))
        result['content'] = collect_owned(cfg, manager, call, record)
        result['references'] = collect_observed(cfg)
        result['provider'] = observe_owned(cfg)
        assert result['provider']['original_provider_containers_and_volumes_absent']
        result['result'] = 'passed'
    finally:
        error = manager.close()
        assert not error, error
    result['generations'] = []
    for path in sorted((root/'records').glob('*.json')):
        value = json.loads(path.read_bytes()); observed = manager.observe(value)
        assert value['phase'] == 'collected' and not any(observed['paths'].values()), observed
        assert all(not p['present'] or p.get('identity_start_matches') is False
                   for p in observed['processes'].values()), observed
        result['generations'].append(dict(owner=value['owner'], observation=observed))
    return result
