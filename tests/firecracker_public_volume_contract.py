"""Real REST gateway, worker, configured formatter and jailed KVM volumes."""
import fcntl
import json
import os
import re
import signal
import shutil
import sqlite3
import subprocess
import time
import traceback
import urllib.error
import urllib.request
import uuid
from contextlib import closing
from pathlib import Path

from firecracker_guest_contract import digest, run
from firecracker_manager_fixture import Manager
from firecracker_prepared_volume_fixture import PreparedVolumeFixture


def volume_root_binding(store, installation):
    value = json.loads(os.getxattr(store, 'user.goldenhoop.volume.store.v1', follow_symlinks=False))
    assert value['format'] in (1, 2) and value['installation'] == installation
    assert value['path'] == str(store) and uuid.UUID(value['store']).int
    return value


def suite(control, native, volume_binary, source_config, fixture, data, images, base, builder, inventory,
          snapshot_support=False, installed_service=False, supervisor_upgrade=None, unit_template=None):
    assert supervisor_upgrade is None or (installed_service and not snapshot_support)
    assert unit_template is None or installed_service
    public = fixture / 'p'
    assert data.parent == fixture and not os.path.lexists(data)
    public.mkdir(mode=0o700)
    store, config, database = (public / name for name in ('v', 'driver.json', 'control.db'))
    token = uuid.uuid4().hex + uuid.uuid4().hex
    owner_env = dict(PATH='/usr/sbin:/usr/bin:/sbin:/bin', LANG='C.UTF-8',
                     GOLDENHOOP_API_TOKEN=token, DOCKER_HOST='unix:///var/empty/no-docker.sock')
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    processes = {}
    volumes, sandboxes, snapshots = set(), set(), set()
    report = dict(result='failed', cleanup='unknown', cases=[], observations={},
                  control_sha256=digest(control))
    installation, endpoint, manager = None, None, None
    policy_path = public / 'volume-policy.json'
    prepared = PreparedVolumeFixture(public, database, images, base, builder, inventory,
                                      host_mount=installed_service)
    report['images_binary_sha256'] = digest(images)

    def write(path, value):
        path.write_text(json.dumps(value)); path.chmod(0o600)
        return path

    def events(name):
        path = public / f'{name}.log'
        if not path.exists():
            return []
        found = []
        for line in path.read_text(errors='replace').splitlines():
            try:
                entry = json.loads(line)
            except ValueError:
                continue
            if entry.get('event') == name + '_started':
                found.append(entry)
        return found

    def start(name):
        before = len(events(name))
        args = [str(control), '--database', str(database), name]
        if name == 'api':
            args += ['--bind', '127.0.0.1:0']
        else:
            args += ['--runtime', 'firecracker', '--firecracker-config', str(config),
                     '--artifact-root', str(public / 'artifacts')]
        env = owner_env if name == 'api' else dict(owner_env, DOCKER_HOST='unix:///var/run/docker.sock')
        with (public / f'{name}.log').open('ab') as output:
            child = subprocess.Popen(args, stdin=subprocess.DEVNULL, stdout=output,
                                      stderr=subprocess.STDOUT, env=env)
        processes[name] = child
        deadline = time.monotonic() + (480 if name == 'worker' and snapshot_support else 300)
        while len(events(name)) == before:
            assert child.poll() is None and time.monotonic() < deadline, f'{name} did not start'
            time.sleep(.05)
        return events(name)[-1]

    def stop(name, kill=False):
        child = processes.get(name)
        if child and child.poll() is None:
            child.send_signal(signal.SIGKILL if kill else signal.SIGINT)
            status = child.wait(timeout=40)
            assert status == (-signal.SIGKILL if kill else 0), (name, status)
        if child:
            assert not Path(f'/proc/{child.pid}').exists(), (name, child.pid)

    def http(method, route, body=None, key=None, expected=200, auth=True):
        headers = {'Authorization': 'Bearer ' + token} if auth else {}
        if key is not None:
            headers['Idempotency-Key'] = key
        if body is not None:
            headers['Content-Type'] = 'application/json'
        request = urllib.request.Request(endpoint + route, method=method,
                                         data=None if body is None else json.dumps(body).encode(),
                                         headers=headers)
        try:
            result = opener.open(request, timeout=8)
        except urllib.error.HTTPError as error:
            result = error
        with result:
            value = json.loads(result.read())
            assert result.code == expected, (method, route, result.code, value)
        return value

    def wait(route, state, timeout=120, starting=None):
        deadline = time.monotonic() + timeout
        while True:
            value = http('GET', route)
            if value['state'] == state:
                return value
            if starting is not None and (data/'records'/f'{starting}.json').exists():
                original = journal(starting)
                if original['phase'] in ('vm_collected', 'collected') and not original['ever_ready']:
                    report['observations']['first_failed_boot'] = dict(api=value, original=original)
                    raise AssertionError(f"original start closed before readiness: {original['error']}")
            assert value['state'] not in ('failed', 'cancelled', 'timed_out') and time.monotonic() < deadline, value
            time.sleep(.08)

    def native_call(value, expect_ok=True):
        result = subprocess.run([str(native), 'driver-call', '--config', str(config), '--request',
                                 str(write(public / 'call.json', value))], capture_output=True, timeout=90)
        assert result.stdout, result.stderr.decode(errors='replace')[-2000:]
        answer = json.loads(result.stdout)
        assert result.returncode == (0 if expect_ok else 2) and answer['ok'] is expect_ok, answer
        return answer['data' if expect_ok else 'error']

    def journal(sid):
        value = json.loads((data / 'records' / f'{sid}.json').read_bytes())
        assert value['owner']['installation_id'] == installation and value['owner']['sandbox_id'] == sid
        return value

    def absent(value):
        assert value['phase'] == 'collected', value
        found = manager.observe(value)
        assert not any(found['paths'].values()), found
        assert all(not p['present'] or p.get('identity_start_matches') is False
                   for p in found['processes'].values()), found
        return found

    def observe_original_under_lock(sid, binding):
        before = journal(sid)
        assert before['phase'] == 'running' and before['error'] is None
        handle = dict(sandbox_id=sid, profile='local-firecracker',
                      backend_ref=f"fc1:{installation}:{before['owner']['generation']}")
        request = dict(operation='inspect', handle=handle)
        fd = os.open(store / 'quota.lock', os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC)
        try:
            inode = os.fstat(fd)
            assert (inode.st_dev, inode.st_ino) == (binding['quota']['device'], binding['quota']['inode'])
            until = time.monotonic() + 3
            while True:
                try:
                    fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    break
                except BlockingIOError:
                    assert time.monotonic() < until
                    time.sleep(.02)
            refused = native_call(request, expect_ok=False)
            assert refused['code'] == 'backend_unavailable' and refused['retryable'] is True, refused
            # Observe an actual worker tick under the same lock. A check
            # after unlock can miss a transient Unknown in the API store.
            until = time.monotonic() + 10
            while True:
                public_state = http('GET', '/v1/sandboxes/' + sid)
                assert public_state['state'] == 'running' and public_state['cleanup'] == 'pending', public_state
                with (public/'worker.log').open(encoding='utf-8') as worker_log:
                    events = [json.loads(line) for line in worker_log if line.endswith('\n')]
                if any(e.get('event') == 'native_volume_observation_deferred' and e.get('sandbox_id') == sid
                       for e in events):
                    break
                assert time.monotonic() < until, 'worker did not observe the original volume lock'
                time.sleep(.05)
            during = journal(sid)
            assert during['phase'] == 'running' and during['error'] is None
            assert during['owner'] == before['owner'] and during['process'] == before['process']
        finally:
            os.close(fd)
        observed = native_call(request)
        assert observed['state'] == 'running'
        return dict(error_code=refused['code'], retryable=refused['retryable'],
                    generation=before['owner']['generation'], state_after=observed['state'],
                    public_state_during=public_state['state'], original_worker_observed_lock=True)

    def disk(volume):
        return store / uuid.UUID(volume).hex[:2] / f'volume-{volume}.disk'

    def snapshot_disk(sid):
        return data / 'volume-snapshots' / uuid.UUID(sid).hex[:2] / f'snapshot-{sid}-0.disk'

    def collect_snapshot(sid):
        route = '/v1/snapshots/' + sid
        if http('GET', route)['state'] != 'collected':
            deleted = http('DELETE', route, key='collect-' + sid, expected=202)
            wait('/v1/operations/' + deleted['id'], 'succeeded')
        result = http('GET', route)
        assert result['state'] == 'collected' and result['cleanup'] == 'complete'
        assert not snapshot_disk(sid).exists()
        return result

    def snapshot_restore(source, volume, readonly, test_key):
        route = f'/v1/sandboxes/{source}/snapshots'
        request = dict(kind='volumes')
        captured = http('POST', route, request, test_key + '-capture', 202)
        sid = captured['snapshot']['id']; snapshots.add(sid)
        assert http('POST', route, request, test_key + '-capture', 202)['snapshot']['id'] == sid
        wait('/v1/operations/' + captured['operation']['id'], 'succeeded')
        publication = wait('/v1/snapshots/' + sid, 'ready')
        assert set(publication['manifest']['objects']) == {'volume:data'}
        assert publication['manifest']['source_sandbox_id'] == source
        assert snapshot_disk(sid).is_file()
        target = boot_request(volume, readonly)
        target.pop('volumes')
        request = dict(target=target)
        restore_path = f'/v1/snapshots/{sid}/restore'
        rejected = dict(target=boot_request(volume, readonly))
        http('POST', restore_path, rejected, test_key + '-forbidden-substitution', 400)
        accepted = http('POST', restore_path, request, test_key + '-restore', 202)
        restored = accepted['sandbox']['id']; sandboxes.add(restored)
        assert restored != source and accepted['operation']['resource_id'] == restored
        replay = http('POST', restore_path, request, test_key + '-restore', 202)
        assert replay['sandbox']['id'] == restored and replay['operation']['id'] == accepted['operation']['id']
        wait('/v1/operations/' + accepted['operation']['id'], 'succeeded', starting=restored)
        ready = http('GET', f'/v1/sandboxes/{restored}/restoration')
        slot, = ready['volumes']
        new_volume = slot['volume_id']; volumes.add(new_volume)
        assert ready['snapshot_id'] == sid and ready['operation']['state'] == 'succeeded'
        assert ready['sandbox']['state'] == 'running' and not ready['executions']
        assert new_volume != volume and slot['mount_name'] == 'data' and slot['read_only'] is readonly
        assert (disk(new_volume).stat().st_dev, disk(new_volume).stat().st_ino) != (
            disk(volume).stat().st_dev, disk(volume).stat().st_ino)
        assert disk(new_volume).stat().st_size == disk(volume).stat().st_size
        record = journal(restored)
        selected(record, new_volume)
        assert record['volume_boot']['guest']['devices'][0]['read_only'] is readonly
        serialized = json.dumps(ready)
        assert 'backend_ref' not in serialized and 'manifest_sha256' not in serialized and str(data) not in serialized
        return sid, restored, new_volume, ready

    def collect_volume(volume):
        http('DELETE', '/v1/volumes/' + volume, expected=202)
        observed = wait('/v1/volumes/' + volume, 'collected')
        assert observed['cleanup'] == 'complete' and not disk(volume).exists()
        return observed

    def ext4_state(volume, backing):
        fd = os.open(disk(volume), os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC)
        try:
            inode = os.fstat(fd)
            assert (inode.st_dev, inode.st_ino, inode.st_size) == (backing.st_dev, backing.st_ino, backing.st_size)
            block = os.pread(fd, 1024, 1024)
        finally:
            os.close(fd)
        assert len(block) == 1024 and block[0x38:0x3a] == b'\x53\xef'
        state = int.from_bytes(block[0x3a:0x3c], 'little')
        features = int.from_bytes(block[0x60:0x64], 'little')
        return dict(state=state, incompatible_features=features,
                    clean=(state & 3) == 1 and not bool(features & 4))

    def boot_request(volume, read_only=False):
        caps = ['commands', 'network_isolation', 'managed_volumes']
        if snapshot_support:
            caps.append('volume_snapshot')
        return dict(profile='local-firecracker', image=selected_image, ttl_seconds=300,
                    resources=dict(cpu_millis=500, memory_bytes=256*1024**2, pids=32),
                    required_capabilities=caps,
                    volumes=[dict(volume_id=volume, mount_name='data', read_only=read_only)])

    def boot(body, key):
        accepted = http('POST', '/v1/sandboxes', body, key, 202)
        sid = accepted['sandbox']['id']; sandboxes.add(sid)
        wait('/v1/operations/' + accepted['operation']['id'], 'succeeded', starting=sid)
        assert http('GET', '/v1/sandboxes/' + sid)['state'] == 'running'
        return sid, accepted

    def terminate(sid):
        accepted = http('DELETE', '/v1/sandboxes/' + sid, key='stop-' + sid, expected=202)
        wait('/v1/operations/' + accepted['id'], 'succeeded')
        actual = http('GET', '/v1/sandboxes/' + sid)
        assert actual['state'] == 'terminated' and actual['cleanup'] == 'complete', actual
        return absent(journal(sid))

    def command(sid, script):
        accepted = http('POST', f'/v1/sandboxes/{sid}/commands',
                        dict(argv=['python3', '-c', script], timeout_seconds=20, max_output_bytes=8192),
                        str(uuid.uuid4()), 202)
        value = wait('/v1/executions/' + accepted['id'], 'succeeded', 30)
        assert value['exit_code'] == 0 and value['cleanup'] == 'complete', value
        return value['id']

    def selected(record, volume):
        assert record['selected_image'] == prepared.info
        assert record['artifacts']['rootfs']['sha256'] == prepared.info['manifest']['disk']['sha256']
        assert [item['volume']['volume'] for item in record['volume_boot']['requests']] == [volume]

    def image_job():
        if not prepared.submitted:
            return None
        with closing(sqlite3.connect('file:' + str(database) + '?mode=ro', uri=True)) as connection:
            found = connection.execute('SELECT payload_json FROM image_jobs WHERE id=?', (prepared.job,)).fetchone()
            return json.loads(found[0]) if found else None

    try:
        ready = start('api')
        installation = str(uuid.UUID(ready['installation_id']))
        assert re.fullmatch(r'127\.0\.0\.1:[1-9][0-9]*', ready['address'])
        endpoint = 'http://' + ready['address']
        policy = dict(source_config['native_volumes']['policy'], max_volumes=4, max_bytes=64*1024**2)
        assert policy['runtime'] == 'runsc' and not policy.get('allow_runc_development')
        result = run([str(volume_binary), '--root', str(store), '--installation', installation,
                      '--policy', str(write(policy_path, policy)), 'initialize'])
        assert json.loads(result) == dict(result='initialized', installation=installation,
                                          lease_dispatch_supported=False)
        binding = volume_root_binding(store, installation)
        assert binding['format'] == 2
        report['observations']['native_root_binding'] = binding
        selected_image = prepared.prepare()
        base_disk = source_config['artifacts']['rootfs']['size']
        images_policy = prepared.policy(base_disk)
        capacity = dict(source_config['capacity'])
        if snapshot_support:
            # The public isolation test deliberately keeps both generations live.
            capacity['memory_bytes'] = max(capacity['memory_bytes'], 2304 * 1024**2)
            images_policy['disk_budget_bytes'] = 2 * max(base_disk, images_policy['max_disk_bytes'])
        cfg = dict(source_config, installation_id=installation, data_root=str(data), capacity=capacity,
                   native_volumes=dict(path=str(store), policy=policy),
                   volume_snapshots=source_config['volume_snapshots'] if snapshot_support else None,
                   prepared_images=images_policy)
        before_binary, before_config = native, cfg
        if supervisor_upgrade:
            previous, baseline_revision = supervisor_upgrade
            before_binary = public / 'previous-manager'
            shutil.copyfile(previous, before_binary)
            before_binary.chmod(0o500)
            previous_sha = digest(before_binary)
            assert previous_sha == digest(previous) and previous_sha != digest(native)
            before_config = {**cfg, 'supervisor': {
                'path': str(before_binary), 'size': before_binary.stat().st_size, 'sha256': previous_sha}}
            report['observations']['supervisor_upgrade'] = {
                'baseline_source': baseline_revision, 'baseline_binary_sha256': previous_sha,
                'candidate_binary_sha256': digest(native)}
        write(config, before_config)
        if installed_service:
            from firecracker_installed_volume_manager import InstalledVolumeManager
            manager = InstalledVolumeManager(before_binary, config, before_config, unit_template=unit_template)
        else:
            manager = Manager(native, config, cfg)
        manager.start()
        start('worker')
        profiles = http('GET', '/v1/profiles')
        assert len(profiles) == 1 and profiles[0]['id'] == 'local-firecracker', profiles
        assert profiles[0]['availability'] == 'available' and 'managed_volumes' in profiles[0]['capabilities'], profiles
        snapshot_probes = sorted((data / 'volume-snapshot-probes').glob('*.json'))
        report['observations']['snapshot_probe_records'] = [json.loads(path.read_bytes()) for path in snapshot_probes]
        assert ('volume_snapshot' in profiles[0]['capabilities']) is snapshot_support, (
            profiles, report['observations']['snapshot_probe_records'])
        if snapshot_support:
            proof, = report['observations']['snapshot_probe_records']
            assert proof['checked'] and proof['failure'] is None
            assert re.fullmatch(r'[a-f0-9]{64}', proof['source_unchanged_sha256'])
            assert proof['data_store'] == binding['store'] and proof['snapshot_store'] != proof['data_store']
            closure = proof['closure']
            assert closure['capture'] == dict(kind='collected', capture=proof['capture'])
            assert closure['restore']['kind'] == 'imported'
            assert not snapshot_disk(proof['capture']).exists()
            assert closure['source_backing']['backing_absent'] and closure['restore']['backing']['backing_absent']
            for probe_endpoint, lease in [(proof['source'], closure['source_lease']),
                                          (proof['target'], closure['target_lease'])]:
                assert lease['closed'] and lease['attachment'] == probe_endpoint['lease']
                assert not disk(probe_endpoint['volume']['volume']).exists()
                absent(journal(probe_endpoint['sandbox']['id']))
            report['cases'].append('installed_volume_snapshot_probe_proves_independent_read_write_and_exact_collection')
        probes = list((data / 'volume-probes').glob('*.json'))
        assert len(probes) == 1
        probe = json.loads(probes[0].read_bytes())
        assert probe['checked'] and probe['closure']['backing']['backing_absent'] is True
        assert probe['closure']['lease']['closed'] is True and not disk(probe['volume']['volume']).exists()
        probe_absent = absent(journal(probe['sandbox']['id']))
        report['observations'].update(profiles=profiles, probe=probe, probe_absence=probe_absent)
        report['cases'].append('real_installed_runtime_capability_requires_original_probe_volume_and_vm_collection')

        spec = dict(profile='local-firecracker', capacity_bytes=16*1024**2)
        http('POST', '/v1/volumes', spec, 'denied', 401, auth=False)
        created = http('POST', '/v1/volumes', spec, 'volume', 202)
        volume = created['id']; volumes.add(volume)
        assert http('POST', '/v1/volumes', spec, 'volume', 202)['id'] == volume
        http('POST', '/v1/volumes', dict(spec, capacity_bytes=spec['capacity_bytes'] + 4096), 'volume', 409)
        value = wait('/v1/volumes/' + volume, 'ready')
        assert set(value) == {'id', 'profile', 'capacity_bytes', 'state', 'cleanup', 'created_at'}
        assert [item['id'] for item in http('GET', '/v1/volumes')['items']] == [volume]
        backing = disk(volume).lstat()
        assert backing.st_size == spec['capacity_bytes'] and backing.st_nlink == 1
        report['cases'].append('authenticated_rest_volume_creation_is_idempotent_and_observes_owned_backing')

        original, _ = boot(boot_request(volume), 'writer')
        assert http('POST', '/v1/sandboxes', boot_request(volume), 'writer', 202)['sandbox']['id'] == original
        http('POST', '/v1/sandboxes', boot_request(volume), 'conflicting-writer', 409)
        assert [item['id'] for item in http('GET', '/v1/sandboxes')['items']] == [original]
        nonce = str(uuid.uuid4())
        path = '/workspace/volumes/data/nonce'
        image_marker = f"assert Path('/prepared-volume-marker').read_text()=={prepared.owner!r}"
        command(original, f"from pathlib import Path\nimport os\n{image_marker}\np=Path({path!r})\n"
                          f"with p.open('w') as f:\n f.write({nonce!r}); f.flush(); os.fsync(f.fileno())\n"
                          f"assert p.read_text()=={nonce!r}")
        if snapshot_support:
            report['observations']['volume_metadata_contention'] = observe_original_under_lock(original, binding)
            sid, restored, fresh, status = snapshot_restore(original, volume, False, 'rw')
            mutation = 'restored:' + nonce
            command(restored, f"from pathlib import Path\n{image_marker}\np=Path({path!r})\nassert p.read_text()=={nonce!r}\np.write_text({mutation!r})\nassert p.read_text()=={mutation!r}")
            command(original, f"from pathlib import Path\nassert Path({path!r}).read_text()=={nonce!r}")
            snapshot_collected = collect_snapshot(sid)
            command(restored, f"from pathlib import Path\nassert Path({path!r}).read_text()=={mutation!r}")
            absence = terminate(restored)
            backing_collected = collect_volume(fresh)
            report['observations']['rw_snapshot_restore'] = dict(
                restored=status, snapshot=snapshot_collected, volume=backing_collected, vm_absence=absence)
            report['cases'].append('rest_volume_snapshot_restore_generates_independent_writable_copy_and_collects_it')
        old = journal(original)
        selected(old, volume)
        assert not old['volume_boot']['guest']['devices'][0]['read_only']
        mounted_ext4 = ext4_state(volume, backing)
        report['observations'].update(writer=old, writer_mounted_ext4=mounted_ext4)
        first_absence = terminate(original)
        assert disk(volume).stat().st_ino == backing.st_ino and http('GET', '/v1/volumes/' + volume)['state'] == 'ready'
        closed_ext4 = ext4_state(volume, backing)
        report['observations'].update(writer_absence=first_absence, writer_collected_ext4=closed_ext4,
                                      writer_collected_journal=journal(original))
        assert closed_ext4['clean'], 'original writer did not leave clean ext4 for read-only boot'

        if supervisor_upgrade:
            evidence = report['observations']['supervisor_upgrade']
            original_owner = manager.owner
            assert original_owner['process']['executable_sha256'] == evidence['baseline_binary_sha256']
            same_namespace = manager.namespace_inode
            store_identity = volume_root_binding(store, installation)
            stop('worker')
            stop('api')
            _, drained = manager.stop_drained()
            assert drained['drain']['inventory']['volumes']['store'] == binding['store']
            assert drained['drain']['inventory']['volumes']['attachment_leases'] > 0
            original_state = disk(volume).lstat()
            original_disk_sha = digest(disk(volume))
            assert original_state.st_nlink == 1 and original_state.st_ino == backing.st_ino
            candidate_config = write(public / 'candidate-driver.json', cfg)
            prepare_upgrade = [str(native), 'prepare-installed-upgrade', '--config', str(config),
                               '--candidate-config', str(candidate_config)]
            expected_prepared = {'upgrade': 'prepared', 'requires_service_start': True}
            assert json.loads(run(prepare_upgrade, timeout=20)) == expected_prepared
            assert manager._receipt()['drain'] == drained['drain']
            cancelled = run([str(native), 'cancel-installed-upgrade', '--config', str(config)], timeout=20)
            assert json.loads(cancelled) == {'upgrade': 'cancelled'} and manager._receipt() == drained
            manager.start()
            assert manager.namespace_inode == same_namespace and manager.owner['epoch'] != original_owner['epoch']
            assert manager.owner['process']['executable_sha256'] == evidence['baseline_binary_sha256']
            cancelled_disk = disk(volume).stat()
            assert (cancelled_disk.st_dev, cancelled_disk.st_ino) == (original_state.st_dev, original_state.st_ino)
            assert digest(disk(volume)) == original_disk_sha and volume_root_binding(store, installation) == store_identity
            _, repeated_drain = manager.stop_drained()
            assert repeated_drain['drain'] == drained['drain']
            evidence['pre_activation_rollback_preserved_original_backing'] = True
            assert json.loads(run(prepare_upgrade, timeout=20)) == expected_prepared
            assert manager._receipt()['drain'] == drained['drain']
            manager.install_replacement(native, candidate_config, cfg)
            # The native driver client reads the candidate config after the switch.
            config = candidate_config
            manager.start()
            assert manager.namespace_inode == same_namespace and manager.owner['epoch'] != original_owner['epoch']
            assert manager.owner['process']['executable_sha256'] == evidence['candidate_binary_sha256']
            assert manager._receipt()['configuration_sha256'] == manager.owner['config_sha256']
            assert 'supervisor_upgrade' not in manager._receipt()
            assert len(manager._receipt()['closed_journal_upgrades']) == 1
            assert journal(original) == report['observations']['writer_collected_journal']
            assert (disk(volume).stat().st_dev, disk(volume).stat().st_ino) == (original_state.st_dev, original_state.st_ino)
            assert digest(disk(volume)) == original_disk_sha
            assert volume_root_binding(store, installation) == store_identity
            ready = start('api')
            assert ready['installation_id'] == installation
            assert re.fullmatch(r'127\.0\.0\.1:[1-9][0-9]*', ready['address'])
            endpoint = 'http://' + ready['address']
            assert http('GET', '/v1/volumes/' + volume) == value
            start('worker')
            after_probes = set((data / 'volume-probes').glob('*.json'))
            [replacement_probe] = after_probes - set(probes)
            assert after_probes == {*probes, replacement_probe}
            assert json.loads(replacement_probe.read_bytes())['checked'] is True
            probes = list((data / 'volume-probes').glob('*.json'))
            old_command = http('POST', f'/v1/sandboxes/{original}/commands',
                               dict(argv=['python3', '-c', "raise SystemExit(1)"]),
                               'late-previous-work', 409)
            evidence.update(original_store=store_identity, namespace=same_namespace,
                            original_backing={'device': original_state.st_dev, 'inode': original_state.st_ino,
                                              'size': original_state.st_size, 'sha256': original_disk_sha},
                            original_manager_epoch=original_owner['epoch'], candidate_manager_epoch=manager.owner['epoch'],
                            original_drain=drained['drain'], original_api_installation=installation,
                            late_previous_command_refused=old_command, fresh_candidate_volume_probe=True,
                            collected_writer_journal_unchanged=True)
            report['cases'].append('actual_installed_supervisor_replaced_after_drain_on_original_backing')

        reader, _ = boot(boot_request(volume, True), 'reader')
        assert reader != original
        reader_record = journal(reader)
        selected(reader_record, volume)
        assert reader_record['owner']['generation'] != old['owner']['generation']
        assert reader_record['volume_boot']['guest']['devices'][0]['read_only']
        read_only = f"""from pathlib import Path
import errno
{image_marker}
p=Path({path!r})
assert p.read_text()=={nonce!r}
try:
    p.write_text('forbidden')
except OSError as error:
    assert error.errno==errno.EROFS
else:
    raise AssertionError('read-only volume changed')
"""
        command(reader, read_only)
        if supervisor_upgrade:
            evidence['candidate_kvm_guest_read_original_volume_bytes'] = True
            assert digest(disk(volume)) == evidence['original_backing']['sha256']
        restored_ro = None
        if snapshot_support:
            ro_snapshot, restored_ro, ro_volume, ro_status = snapshot_restore(reader, volume, True, 'ro')
            command(restored_ro, read_only)
        prepared.collect_image()
        deleting = http('DELETE', '/v1/volumes/' + volume, expected=202)
        assert deleting['state'] == 'deleting' and deleting['cleanup'] == 'pending'
        http('POST', '/v1/sandboxes', boot_request(volume, True), 'closed-admission', 409)
        if installed_service:
            report['observations']['original_installed_volume_mounts'] = manager.observe_mounts(reader_record)
            manager.expect_live_retirement_refused()
            report['cases'].append('installed_namespace_retirement_refused_live_volume_workload')
        stop('worker', kill=True); manager.hard_kill(); manager.start(); start('worker')
        assert list((data / 'volume-probes').glob('*.json')) == probes, 'worker restart must reuse a settled probe'
        assert 'managed_volumes' in http('GET', '/v1/profiles')[0]['capabilities']
        if snapshot_support:
            assert 'volume_snapshot' in http('GET', '/v1/profiles')[0]['capabilities']
            assert sorted((data/'volume-snapshot-probes').glob('*.json')) == snapshot_probes
            assert json.loads(snapshot_probes[0].read_bytes()) == proof, 'closed installed snapshot proof was not reused'
        recovered = journal(reader)
        for name in ('owner', 'process', 'supervisor', 'selected_image', 'volume_boot'):
            assert recovered[name] == reader_record[name], name
        assert disk(volume).stat().st_ino == backing.st_ino
        assert http('GET', '/v1/volumes/' + volume)['state'] == 'deleting'
        command(reader, read_only)
        if installed_service:
            report['observations']['recovered_installed_volume_mounts'] = manager.observe_mounts(recovered)
            report['cases'].append('installed_service_recovered_original_kvm_vm_volume_mounts_and_guest_io')
        second_absence = terminate(reader)
        settled = wait('/v1/volumes/' + volume, 'collected')
        assert settled['cleanup'] == 'complete' and not disk(volume).exists()
        if restored_ro is not None:
            resumed = http('GET', f'/v1/sandboxes/{restored_ro}/restoration')
            assert resumed['operation']['id'] == ro_status['operation']['id'] and resumed['volumes'] == ro_status['volumes']
            snapshot_collected = collect_snapshot(ro_snapshot)
            command(restored_ro, read_only)
            absence = terminate(restored_ro)
            backing_collected = collect_volume(ro_volume)
            report['observations']['ro_snapshot_restore'] = dict(
                restored=resumed, snapshot=snapshot_collected, volume=backing_collected,
                vm_absence=absence, cached_probe_reused=True)
            report['cases'].append('rest_volume_snapshot_restore_remains_read_only_after_restart_and_original_collection')
        report['cases'].append('rest_mount_conflict_read_only_restart_deferred_delete_and_physical_collection')
        assert image_job()['phase'] == 'collected'
        prepared.assert_artifact_absent()
        report['cases'].append('selected_prepared_image_and_exact_volume_readback_survive_manager_and_worker_restart_after_image_gc')
        report['observations'].update(volume=settled, reader=reader_record, reader_absence=second_absence)
        report['result'] = 'passed'
    except Exception as error:
        report.update(error=f'{type(error).__name__}: {error}', traceback=traceback.format_exc())
        path = public/'worker.log'
        if path.exists():
            with path.open('rb') as original_log:
                distinct = list(dict.fromkeys(original_log.read(256*1024).decode(errors='replace')
                                               .replace(token, '[fixture token]').splitlines()))
            report['observations']['worker_first_diagnostics'] = [line[:1800] for line in distinct[:24]]
    finally:
        errors = []
        if endpoint and processes.get('worker') and processes['worker'].poll() is None:
            try:
                for item in http('GET', '/v1/sandboxes')['items']:
                    sandboxes.add(item['id'])
                for item in http('GET', '/v1/volumes')['items']:
                    volumes.add(item['id'])
                for sid in sorted(sandboxes):
                    if http('GET', '/v1/sandboxes/' + sid)['cleanup'] != 'complete':
                        if (data/'records'/f'{sid}.json').exists():
                            terminate(sid)
                        else:
                            removal = http('DELETE', '/v1/sandboxes/' + sid, key='stop-' + sid, expected=202)
                            wait('/v1/operations/' + removal['id'], 'succeeded')
                if snapshot_support:
                    snapshots.update(s['id'] for s in http('GET', '/v1/snapshots')['items'])
                    for sid in sorted(snapshots):
                        collect_snapshot(sid)
                for volume in sorted(volumes):
                    if http('GET', '/v1/volumes/' + volume)['state'] != 'collected':
                        http('DELETE', '/v1/volumes/' + volume, expected=202)
                        wait('/v1/volumes/' + volume, 'collected', 35)
            except Exception as error:
                errors.append(f'public drain: {error}')
        for name in ('worker', 'api'):
            try:
                stop(name)
            except Exception as error:
                errors.append(f'{name} collection: {error}')
        if manager and (not installed_service or manager.owner is not None):
            try:
                manager.ensure_collection_owner()
                for path in sorted((data / 'records').glob('*.json')):
                    current = journal(path.stem)
                    if current['phase'] != 'collected':
                        native_call(dict(operation='remove', handle=dict(sandbox_id=path.stem,
                            profile='local-firecracker', backend_ref=f"fc1:{installation}:{current['owner']['generation']}")))
                    absent(journal(path.stem))
                requests = []
                if database.exists():
                    with sqlite3.connect('file:' + str(database) + '?mode=ro', uri=True) as connection:
                        for raw, phase in connection.execute('SELECT request,phase FROM managed_volumes'):
                            value = json.loads(raw)
                            if phase == 'collected':
                                assert not disk(value['volume']).exists()
                            else:
                                requests.append(value)
                requests += [json.loads(path.read_bytes())['volume'] for path in (data/'volume-probes').glob('*.json')]
                for path in (data/'volume-snapshot-probes').glob('*.json'):
                    value = json.loads(path.read_bytes())
                    if value.get('closure'):
                        for probe_endpoint in (value['source'], value['target']):
                            assert not disk(probe_endpoint['volume']['volume']).exists()
                        assert not snapshot_disk(value['capture']).exists()
                    else:
                        requests.append(value['source']['volume'])
                        if value.get('imported'):
                            requests.append(value['target']['volume'])
                for value in requests:
                    assert value['installation'] == installation
                    outcome = native_call(dict(operation='managed_volume', request=value, action='collect'))
                    assert outcome['phase'] == 'collected' and not disk(value['volume']).exists()
            except Exception as error:
                errors.append(f'native drain: {error}')
            finally:
                try:
                    assert not manager.close(), manager.stop_error
                except Exception as error:
                    errors.append(f'manager collection: {error}')
                report['observations']['manager'] = manager.diagnostics()
                if installed_service and report['result'] == 'passed':
                    installed = report['observations']['manager']
                    ended = installed['retirement']
                    if (not installed['unit_collected'] or not ended or not ended['actual_stored_descriptor_absent']
                            or not ended['original_mounts_and_leases']):
                        errors.append('original installed native volume retirement remains unconfirmed')
        elif manager:
            try:
                manager.cleanup_before_admission()
            except Exception as error:
                errors.append(f'unadmitted manager collection: {error}')
            report['observations']['manager'] = manager.diagnostics()
        try:
            job = image_job()
        except Exception as error:
            errors.append(f'prepared image fixture collection: {error}')
            job = None
        prepared_errors = prepared.cleanup(job['phase'] if job else None)
        errors.extend(prepared_errors)
        if not prepared_errors and job and job['phase'] == 'collected':
            report['observations']['prepared_artifact_source_and_staging_absent'] = True
        try:
            assert not list(store.glob('??/volume-*.disk'))
            assert not list((data/'volume-snapshots').glob('??/snapshot-*.disk'))
            if snapshot_support:
                report['observations']['original_snapshot_backings_absent'] = True
            if installation:
                assert not run(['docker','ps','-aq','--filter','label=dev.goldenhoop.installation='+installation]).strip()
                assert not run(['docker','volume','ls','-q','--filter','label=dev.goldenhoop.installation='+installation]).strip()
        except Exception as error:
            errors.append(f'owned volume or provider resources remain: {error}')
        if errors:
            report.update(result='failed', cleanup='unknown', cleanup_errors=errors)
        else:
            report['cleanup'] = 'complete'
        for name in ('api', 'worker'):
            path = public / f'{name}.log'
            if report['result'] != 'passed' and path.exists():
                report['observations'][name+'_log_tail'] = path.read_text(errors='replace')[-1800:].replace(token, '[fixture token]')
    return report
