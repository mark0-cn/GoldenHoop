"""Actual configured Rust native volumes in jailed Firecracker guests.

Python prepares owned fixtures and observes effects. Formatting, VM creation,
mounts, snapshot capture, recovery and collection all use production Rust.
The private volume snapshot is restored into independent native volumes.
An independently configured gateway and worker exercise the public volume API.
"""
import argparse
import base64
import copy
import ctypes
import datetime
import errno
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import signal
import socket
import stat
import subprocess
import tarfile
import time
import traceback
import uuid

from firecracker_guest_contract import artifact, digest, download, run
from firecracker_manager_fixture import Manager
from firecracker_public_volume_contract import suite as public_volume_suite
from firecracker_public_volume_contract import volume_root_binding
from rootfs_host_fixture import absent as host_absent, identity as host_identity, observe as host_observe


LEGACY_VOLUME_SOURCE = '21c17ae78f042876552cef715e644a116d849e41'


def migration_inventory(store, installation, volumes):
    binding = volume_root_binding(store, installation)
    quota = (store / 'quota.lock').lstat()
    assert stat.S_ISREG(quota.st_mode) and quota.st_uid == 0 and quota.st_nlink == 1
    assert (quota.st_dev, quota.st_ino) == (binding['quota']['device'], binding['quota']['inode'])
    disks = {}
    for item in volumes:
        volume_id = str(uuid.UUID(item['request']['volume']))
        disk = store / uuid.UUID(volume_id).hex[:2] / ('volume-' + volume_id + '.disk')
        descriptor = os.open(disk, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC)
        with os.fdopen(descriptor, 'rb') as source:
            metadata = os.fstat(source.fileno())
            assert stat.S_ISREG(metadata.st_mode) and metadata.st_uid == 0 and metadata.st_nlink == 1
            reference = item['reference']
            assert (metadata.st_dev, metadata.st_ino) == (reference['backing']['device'], reference['backing']['inode'])
            assert metadata.st_size == item['request']['spec']['capacity_bytes']
            disks[volume_id] = dict(device=metadata.st_dev, inode=metadata.st_ino, bytes=metadata.st_size,
                                    sha256=hashlib.file_digest(source, 'sha256').hexdigest(), reference=reference)
    return dict(root=binding, quota=[quota.st_dev, quota.st_ino], disks=disks)


def socket_path_preflight(fixture, data_root):
    """Bind the real fixed VM socket paths before any manager or claim exists."""
    assert data_root.is_relative_to(fixture) and data_root != fixture
    generation = uuid.uuid4()
    root = data_root / 'vm' / generation.hex[:12]
    jail = root / 'j/firecracker' / str(generation) / 'root'
    created = []
    bound = []
    observations = []
    try:
        for path in [jail / 'api.sock', jail / 'vsock.sock', root / 'control.sock']:
            parent = fixture
            for part in path.parent.relative_to(fixture).parts:
                parent = parent / part
                try:
                    parent.mkdir(mode=0o700)
                    created.append(parent)
                except FileExistsError:
                    metadata = parent.lstat()
                    assert stat.S_ISDIR(metadata.st_mode) and metadata.st_uid == 0 and not metadata.st_mode & 0o022
            assert not os.path.lexists(path)
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as endpoint:
                endpoint.bind(str(path))
                metadata = path.lstat()
                assert stat.S_ISSOCK(metadata.st_mode)
                bound.append((path, metadata.st_dev, metadata.st_ino))
                observations.append(dict(path=str(path), encoded_bytes=len(os.fsencode(path)), actual_bind=True))
    finally:
        for path, device, inode in reversed(bound):
            metadata = path.lstat()
            assert stat.S_ISSOCK(metadata.st_mode) and (metadata.st_dev, metadata.st_ino) == (device, inode)
            path.unlink()
            assert not os.path.lexists(path)
        for path in reversed(created):
            path.rmdir()
            assert not os.path.lexists(path)
    return dict(data_root=str(data_root), sockets=observations, original_preflight_sockets_and_directories_absent=True)


def diagnostic_file(root, path, limit=131072, tail=False):
    """Bounded read of owned host metadata, without following any symlink."""
    parts = path.relative_to(root).parts
    assert parts and all(part not in ['', '.', '..'] for part in parts)
    descriptors = [os.open(root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC)]
    try:
        for part in parts[:-1]:
            descriptors.append(os.open(part, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC,
                                       dir_fd=descriptors[-1]))
        descriptor = os.open(parts[-1], os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC,
                             dir_fd=descriptors[-1])
        descriptors.append(descriptor)
        metadata = os.fstat(descriptor)
        assert stat.S_ISREG(metadata.st_mode), 'diagnostic input is not a regular file'
        if tail:
            os.lseek(descriptor, max(0, metadata.st_size - limit), os.SEEK_SET)
        value = os.read(descriptor, limit)
        result = dict(device=metadata.st_dev, inode=metadata.st_ino, size=metadata.st_size,
                      truncated=metadata.st_size > limit, text=value.decode(errors='replace'))
        if not result['truncated'] and path.suffix == '.json':
            result['value'] = json.loads(value)
        return result
    finally:
        for descriptor in reversed(descriptors):
            os.close(descriptor)


def diagnostics(fixture, installation, manager):
    """Fresh observations only; never repair metadata or infer collection."""
    result = dict(timestamp=datetime.datetime.now(datetime.timezone.utc).isoformat(),
                  records={}, metadata={}, errors={})

    def attempt(name, operation):
        try:
            return operation()
        except Exception as error:
            result['errors'][name] = f'{type(error).__name__}: {error}'
            return None

    marker = attempt('owner', lambda: diagnostic_file(fixture, fixture / 'owner.json')['value'])
    if not marker or marker.get('installation') != installation:
        result['errors']['scope'] = 'original fixture owner is unconfirmed; diagnostic traversal refused'
        return result
    result['host_kernel'] = os.uname().release
    result['mount_namespace'] = attempt('mount_namespace', lambda: os.readlink('/proc/self/ns/mnt'))
    # Record the destination ancestry as well as owned mounts. The optional
    # shared/master fields explain propagation without changing host state.
    def mounts():
        selected = []
        with Path('/proc/thread-self/mountinfo').open() as source:
            for line in source:
                target = line.split()[4]
                if (target == '/' or target == str(fixture) or str(fixture).startswith(target + '/')
                        or target.startswith(str(fixture) + '/')):
                    selected.append(line.rstrip()[:8192])
                    assert len(selected) <= 128, 'owned mount diagnostic limit exceeded'
        return selected
    result['host_mountinfo'] = attempt('host_mountinfo', mounts)
    if manager:
        result['manager'] = attempt('manager', manager.diagnostics)
        identity = (manager.owner or {}).get('process')
        if identity:
            def process():
                path = Path('/proc') / str(identity['pid'])
                observed = {'original_identity': identity, 'threads': {}}
                if not path.exists():
                    return dict(observed, present=False)
                fields = (path / 'stat').read_text().rsplit(')', 1)[1].split()
                observed.update(present=True, identity_start_matches=int(fields[19]) == identity['start_ticks'])
                if observed['identity_start_matches']:
                    tasks = sorted((path / 'task').iterdir())
                    for task in tasks[:32]:
                        observed['threads'][task.name] = {field: attempt('manager_thread_' + task.name + '_' + field,
                            lambda task=task, field=field: (task / field).read_text()[:4096])
                            for field in ['wchan', 'syscall', 'stack']}
                    observed['threads_truncated'] = len(tasks) > 32
                    observed['identity_rechecked'] = int((path / 'stat').read_text().rsplit(')', 1)[1].split()[19]) == identity['start_ticks']
                return observed
            result['manager_process'] = attempt('manager_process', process)
    records = (manager.root if manager else fixture / 'd') / 'records'
    assert records.is_relative_to(fixture), 'manager diagnostic root escapes owned fixture'
    paths = sorted(records.glob('*.json'))
    result['records_truncated'] = len(paths) > 8
    for path in paths[:8]:
        value = attempt(str(path.relative_to(fixture)), lambda path=path: diagnostic_file(fixture, path))
        item = {'journal': value}
        if value and value.get('value', {}).get('owner', {}).get('installation_id') == installation and manager:
            item['physical_observation'] = attempt('observe_' + path.name, lambda: manager.observe(value['value']))
        result['records'][path.name] = item
        log = path.with_suffix('.supervisor.log')
        item['supervisor_log'] = attempt(log.name, lambda: diagnostic_file(fixture, log, limit=32768, tail=True))
    paths = sorted((fixture / 'store').glob('??/*.json')) + sorted((fixture / 'store').glob('??/*.lock'))
    result['metadata_truncated'] = len(paths) > 64
    for path in paths[:64]:
        name = path.relative_to(fixture).as_posix()
        result['metadata'][name] = attempt(name, lambda path=path: diagnostic_file(fixture, path))
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ['binary', 'volumes-binary', 'volume-barrier-binary',
                 'control-binary', 'images-binary', 'output']:
        parser.add_argument('--' + name, type=Path, required=True)
    for name in ['image', 'builder-image', 'owner', 'source-commit']:
        parser.add_argument('--' + name, required=True)
    parser.add_argument('--original-mount-namespace', required=True)
    parser.add_argument('--legacy-volumes-binary', type=Path)
    parser.add_argument('--legacy-volumes-source')
    parser.add_argument('--previous-manager-binary', type=Path)
    parser.add_argument('--previous-manager-source')
    parser.add_argument('--bundle-archive', type=Path)
    parser.add_argument('--bundle-dir', type=Path)
    parser.add_argument('--scope', choices=('full', 'public', 'installed', 'installed-upgrade'), default='full')
    args = parser.parse_args()
    installed = args.scope in ('installed', 'installed-upgrade')
    upgrade = None
    if args.scope == 'installed-upgrade':
        assert args.previous_manager_source == 'bb9f10039c11e5a16acd9dc469c9df91e2ec3622' and args.previous_manager_binary
        upgrade = (args.previous_manager_binary.resolve(strict=True), args.previous_manager_source)
    else:
        assert args.previous_manager_binary is None and args.previous_manager_source is None
    assert os.geteuid() == 0 and re.fullmatch(r'[0-9]+-[0-9]+', args.owner)
    assert re.fullmatch(r'[0-9a-f]{40}', args.source_commit)
    volume_binary = args.volumes_binary.resolve(strict=True)
    barrier_binary = args.volume_barrier_binary.resolve(strict=True)
    control_binary = args.control_binary.resolve(strict=True)
    images_binary = args.images_binary.resolve(strict=True)
    bundle = unit_template = None
    assert (args.bundle_archive is None) == (args.bundle_dir is None)
    if args.bundle_archive:
        from kubernetes_bundle import Bundle
        assert installed, 'the release bundle is used by the installed native service'
        bundle = Bundle.verify(args.bundle_archive, args.bundle_dir, args.source_commit)
        bundle.require_paths(goldenhoop_firecracker=args.binary, goldenhoopd=control_binary,
                             goldenhoop_images=images_binary)
        unit_template = bundle.file('config/firecracker-instance.service')
    legacy_binary = legacy_sha256 = None
    if args.scope == 'full':
        assert args.legacy_volumes_source == LEGACY_VOLUME_SOURCE and args.legacy_volumes_binary
        legacy_binary = args.legacy_volumes_binary.resolve(strict=True)
        legacy_sha256 = digest(legacy_binary)
        assert legacy_sha256 != digest(volume_binary)
    assert re.fullmatch(r'mnt:\[[0-9]+\]', args.original_mount_namespace)
    current_namespace = os.readlink('/proc/self/ns/mnt')
    if installed:
        assert current_namespace == args.original_mount_namespace == os.readlink('/proc/1/ns/mnt'), (
            'prepare the owned staging mount before systemd copies the host namespace')
        boundary = 'owned bounded staging mount in the systemd host; installed kernel mount namespace for native effects'
    else:
        assert current_namespace != args.original_mount_namespace, 'fixture requires an independently held mount namespace'
        boundary = 'independently held private mount namespace; original host mounts are not changed'
    repo = Path(__file__).resolve().parents[1]
    assert run(['git', 'rev-parse', 'HEAD'], cwd=repo).decode().strip() == args.source_commit
    sources = [repo / p for p in ['Cargo.toml', 'Cargo.lock', 'images/agent/Dockerfile',
        'images/host/Dockerfile', 'spec/domain.openapi.json', 'images/microvm/upstream.json',
        'tests/firecracker_native_volume_contract.py', 'tests/firecracker_guest_contract.py',
        'tests/firecracker_manager_fixture.py', 'tests/rootfs_host_fixture.py',
        'tests/firecracker_public_volume_contract.py', 'tests/firecracker_prepared_volume_fixture.py',
        '.github/actions/ci-volumes/action.yml']]
    if installed:
        sources += [repo / name for name in ['tests/firecracker_installed_volume_manager.py',
                                             'packaging/systemd/goldenhoop-firecracker@.service']]
    if bundle:
        sources.append(repo / 'tests/kubernetes_bundle.py')
        assert digest(unit_template) == digest(repo / 'packaging/systemd/goldenhoop-firecracker@.service')
    sources += sorted(p for p in (repo / 'crates').rglob('*') if p.is_file() and '__pycache__' not in p.parts)
    inputs = {p.relative_to(repo).as_posix(): digest(p) for p in sources}
    blobs = run(['git', 'cat-file', '--batch'], cwd=repo,
                input=('\n'.join(args.source_commit + ':' + p for p in sorted(inputs)) + '\n').encode())
    offset = 0
    for path in sorted(inputs):
        end = blobs.index(b'\n', offset)
        header = blobs[offset:end].split()
        assert len(header) == 3 and header[1] == b'blob'
        size = int(header[2]); start = end + 1
        assert hashlib.sha256(blobs[start:start + size]).hexdigest() == inputs[path], path
        offset = start + size + 1
    assert offset == len(blobs)
    installation = str(uuid.uuid4())
    fixture = Path('/var/lib') / ('ghnv-' + uuid.UUID(installation).hex[:8])
    fixture.mkdir(mode=0o700)
    fixture_node = (fixture.stat().st_dev, fixture.stat().st_ino)
    marker = {'installation': installation, 'source': args.source_commit}
    (fixture / 'owner.json').write_text(json.dumps(marker))
    output = args.output.resolve()
    output.parent.mkdir(parents=True, exist_ok=True)
    assert not output.exists()
    report = dict(result='running', cleanup='pending', owner=installation,
        timestamp=datetime.datetime.now(datetime.timezone.utc).isoformat(), source_commit=args.source_commit,
        source_files_sha256=inputs, cases=[], observations={}, volumes=[], creation_intents=[],
        mount_scope=dict(original_namespace=args.original_mount_namespace, actual_namespace=current_namespace,
                         boundary=boundary),
        public_volume_capability=False, volume_snapshot_acceptance='unverified',
        gate_scope=args.scope,
        scope='Private native volume capture and cold restore, plus authenticated REST volume creation, prepared-image boot, restart and collection. Public volume snapshots and full M4-M6 remain unverified.')
    report['barrier_probe_sha256'] = digest(barrier_binary)
    if bundle:
        report['bundle'] = bundle.receipt()
        report['installed_service_template_sha256'] = digest(unit_template)
    manager = None
    handles = {}
    containers = []
    container_ids = {}
    foreign = None
    shared_fixture = None
    inventory_client = None
    inventory_host = None
    policy_path = fixture / 'volume-policy.json'
    store = fixture / 'store'
    snapshot_store = fixture / 'd/volume-snapshots'
    snapshot_jobs = {}
    restore_jobs = {}
    config = fixture / 'driver.json'
    request_path = fixture / 'request.json'
    binary = fixture / 'goldenhoop-firecracker'
    public_data = fixture / 'q'
    cfg = None
    legacy_lease = None

    def save():
        output.write_text(json.dumps(report, indent=2) + '\n')

    def capture(stage):
        try:
            report.setdefault('diagnostics', {})[stage] = diagnostics(fixture, installation, manager)
        except Exception as error:
            report.setdefault('diagnostics', {})[stage] = {'error': f'{type(error).__name__}: {error}'}
        save()

    def write(path, value):
        path.write_text(json.dumps(value)); path.chmod(0o600)
        return path

    def case(name, observation):
        report['cases'].append(name); report['observations'][name] = observation; save()

    def volume_call(action, value=None, expect=True, executable=volume_binary):
        command = [str(executable), '--root', str(store), '--installation', installation,
                   '--policy', str(policy_path)]
        if value is not None:
            command += ['--request', str(write(fixture / 'volume-request.json', value))]
        process = subprocess.run(command + [action], capture_output=True, timeout=240)
        answer = json.loads(process.stdout)
        assert process.returncode == (0 if expect else 2), (action, answer, process.stderr.decode(errors='replace'))
        return answer

    def call(value, expect=True):
        process = subprocess.run([str(binary), 'driver-call', '--config', str(config),
            '--request', str(write(request_path, value))], capture_output=True, timeout=180)
        assert process.stdout, process.stderr.decode(errors='replace')[-3000:]
        answer = json.loads(process.stdout)
        assert process.returncode == (0 if answer['ok'] else 2), answer
        assert answer['ok'] is expect, answer
        return answer['data'] if expect else answer['error']

    def record(handle):
        return json.loads((fixture / 'd/records' / (handle['sandbox_id'] + '.json')).read_bytes())

    def snapshot_call(action, handle, capture_id, expect=True):
        return call(dict(operation='volume_snapshot_' + action, handle=handle, capture=capture_id), expect=expect)

    def snapshot_path(capture_id):
        return snapshot_store / uuid.UUID(capture_id).hex[:2] / f'snapshot-{capture_id}.json'

    def snapshot_files(capture_id):
        return sorted(snapshot_path(capture_id).parent.glob(f'snapshot-{capture_id}-*.disk'))

    def native_disk(volume):
        return store / uuid.UUID(volume).hex[:2] / f'volume-{volume}.disk'

    def restore_call(request, handle=None, expect=True):
        if handle is not None:
            return call(dict(operation='volume_snapshot_restore', handle=handle, request=request), expect=expect)
        return call(dict(operation='volume_snapshot_restore_reconcile', request=request), expect=expect)

    def drive_restore(binding, action, expect=True):
        result = call(dict(operation='volume_restore_drive', binding=binding, action=action), expect=expect)
        if not expect:
            return result
        assert re.fullmatch(r'[a-f0-9]{64}', result['binding_sha256'])
        return result['outcome']

    def start_snapshot(handle):
        capture_id = str(uuid.uuid4())
        snapshot_jobs[capture_id] = handle
        accepted = snapshot_call('capture', handle, capture_id)
        assert accepted['capture'] == capture_id and accepted['phase'] == 'reserved', accepted
        assert not accepted['source_released'] and accepted['reference'] is None, accepted
        return capture_id

    def wait_snapshot(handle, capture_id, phase):
        deadline = time.monotonic() + 60
        while True:
            result = snapshot_call('inspect', handle, capture_id)
            if result['phase'] == phase and result['source_released']:
                return result
            assert time.monotonic() < deadline and result['phase'] not in ('collected', 'ready') \
                and (phase == 'failed' or result['phase'] != 'failed'), result
            time.sleep(.05)

    def collect_snapshot(handle, capture_id):
        result = snapshot_call('collect', handle, capture_id)
        assert result['phase'] == 'collected' and result['source_released'], result
        assert not result['reserved_bytes'] and result['reference'] is None, result
        assert not snapshot_files(capture_id), result
        snapshot_jobs.pop(capture_id)
        return result

    def rpc(handle, request, kind):
        answer = call({'operation': 'rpc', 'handle': handle, 'request': request})
        assert answer['status'] == 'success' and answer['data']['kind'] == kind, answer
        return answer['data'].get('value')

    def command(handle, script):
        job = str(uuid.uuid4())
        rpc(handle, {'method': 'start', 'id': job, 'command': {'argv': ['python3', '-c', script],
            'timeout_seconds': 15, 'max_output_bytes': 16384}}, 'execution')
        until = time.monotonic() + 25
        while True:
            execution = rpc(handle, {'method': 'inspect', 'id': job}, 'execution')
            if execution['state'] in ['succeeded', 'failed', 'cancelled', 'timed_out']:
                break
            assert time.monotonic() < until
            time.sleep(.05)
        events = rpc(handle, {'method': 'events', 'id': job, 'after': 0}, 'events')
        assert execution['state'] == 'succeeded' and execution['exit_code'] == 0 and execution['cleanup'] == 'complete', (execution, events)
        return b''.join(base64.b64decode(v['data']['data'], validate=True) for v in events if v['kind'] == 'stdout').decode().strip()

    def attachment(name, item, read_only, target):
        reference = json.dumps(item['reference'], sort_keys=True, separators=(',', ':')).encode()
        return dict(attachment=str(uuid.uuid4()), volume=item['request'],
                    reference_sha256=hashlib.sha256(b'goldenhoop.managed-volume.reference.v1\0' + reference).hexdigest(),
                    target=target, mount_name=name, read_only=read_only)

    def creation(slots=None, restore=None):
        now = datetime.datetime.now(datetime.timezone.utc)
        limits = dict(cpu_millis=500, memory_bytes=256 * 1024**2, pids=32)
        create = dict(profile='local-firecracker', image=cfg['image'], resources=limits,
                      ttl_seconds=300, required_capabilities=['commands', 'files', 'pause', 'network_isolation'])
        sandbox = dict(id=str(uuid.uuid4()) if restore is None else restore['target'],
            profile=create['profile'], image=create['image'], state='pending',
            desired_state='running', cleanup='pending', created_at=now.isoformat(),
            expires_at=(now + datetime.timedelta(seconds=300)).isoformat(), observed_at=None,
            resources=limits, metadata={}, reason=None)
        if slots is None:
            slots = [('data', report['volumes'][0], False), ('readonly', report['volumes'][1], True)]
        attachments = [attachment(name, item, read_only, sandbox['id']) for name, item, read_only in slots]
        if restore is not None:
            assert len(attachments) == len(restore['slots'])
            for item, reserved in zip(attachments, restore['slots']):
                assert item['volume'] == reserved['volume']
                item['attachment'] = reserved['attachment']
        return dict(operation='create_with_volumes', sandbox=sandbox, request=create, attachments=attachments)

    def remove(handle):
        call({'operation': 'remove', 'handle': handle})
        value = record(handle)
        assert value['phase'] == 'collected'
        observed = manager.observe(value)
        assert not any(observed['paths'].values()), observed
        assert all(not p['present'] or p.get('identity_start_matches') is False for p in observed['processes'].values()), observed
        for attachment in value['volume_boot']['requests']:
            path = store / uuid.UUID(attachment['attachment']).hex[:2] / ('lease-' + attachment['attachment'] + '.json')
            lease = json.loads(path.read_bytes())
            assert lease['closed'] and lease['alias'] == value['owner']['generation']
        handles.pop(handle['sandbox_id'], None)
        return observed

    def mount_id(fd):
        fields = dict(line.split(':', 1) for line in Path(f'/proc/self/fdinfo/{fd}').read_text().splitlines() if ':' in line)
        return int(fields['mnt_id'].strip())

    def close_foreign():
        nonlocal foreign
        if foreign is None:
            return
        path, expected, identity, guard = foreign
        check = os.open(path, os.O_PATH | os.O_NOFOLLOW | os.O_CLOEXEC)
        try:
            metadata = os.fstat(check)
            assert mount_id(check) == expected and (metadata.st_dev, metadata.st_ino) == identity
        finally:
            os.close(check)
        if guard is not None:
            os.close(guard)
            foreign = (path, expected, identity, None)
        libc = ctypes.CDLL(None, use_errno=True)
        assert libc.umount2(os.fsencode(path), 8) == 0, os.strerror(ctypes.get_errno())
        assert not [line for line in Path('/proc/thread-self/mountinfo').read_text().splitlines() if int(line.split()[0]) == expected]
        foreign = None

    def close_shared_fixture():
        nonlocal shared_fixture
        if shared_fixture is None:
            return
        path, expected, identity, guard = shared_fixture
        assert manager and manager.diagnostics()['process_collected'], 'shared rejection manager must be physically collected first'
        for journal in sorted((path / 'records').glob('*.json')):
            value = json.loads(journal.read_bytes())
            assert value['phase'] == 'collected', value
            observed = manager.observe(value)
            assert not any(observed['paths'].values()), observed
            assert all(not p['present'] or p.get('identity_start_matches') is False for p in observed['processes'].values()), observed
        check = os.open(path, os.O_PATH | os.O_NOFOLLOW | os.O_CLOEXEC)
        try:
            metadata = os.fstat(check)
            assert mount_id(check) == expected and (metadata.st_dev, metadata.st_ino) == identity
        finally:
            os.close(check)
        if guard is not None:
            os.close(guard)
            shared_fixture = (path, expected, identity, None)
        libc = ctypes.CDLL(None, use_errno=True)
        assert libc.umount2(os.fsencode(path), 8) == 0, os.strerror(ctypes.get_errno())
        assert not [line for line in Path('/proc/thread-self/mountinfo').read_text().splitlines() if int(line.split()[0]) == expected]
        shared_fixture = None

    def exercise():
        nonlocal cfg, manager, foreign, shared_fixture, legacy_lease, inventory_client, inventory_host
        paths = (fixture / 'd', fixture / 's', public_data) if args.scope == 'full' else (public_data,)
        report['socket_path_preflight'] = [socket_path_preflight(fixture, path) for path in paths]
        save()
        upstream = json.loads((repo / 'images/microvm/upstream.json').read_bytes())
        download(upstream['firecracker'], fixture / 'firecracker.tgz')
        with tarfile.open(fixture / 'firecracker.tgz', 'r:gz') as archive:
            for name in ['firecracker', 'jailer']:
                matches = [e for e in archive.getmembers() if e.name.split('/')[-1] == name + '-v1.18.0-x86_64']
                assert len(matches) == 1 and matches[0].isfile() and 0 < matches[0].size < 64 * 1024**2
                with archive.extractfile(matches[0]) as source, (fixture / name).open('xb') as target:
                    shutil.copyfileobj(source, target, length=65536)
                (fixture / name).chmod(0o500)
        download(upstream['kernel'], fixture / 'kernel'); (fixture / 'kernel').chmod(0o400)
        guest = json.loads(run(['docker', 'image', 'inspect', args.image]))[0]
        assert guest['Config']['Labels']['dev.goldenhoop.run'] == args.owner
        assert guest['Config']['Labels']['dev.goldenhoop.task'] == 'm4-guest'
        export = 'ghnv-' + uuid.UUID(installation).hex + '-export'
        containers.append(export)
        container_ids[export] = run(['docker', 'create', '--name', export, '--network', 'none', '--label',
             'dev.goldenhoop.owner=' + installation, '--label', 'dev.goldenhoop.task=m4-native-volume-boot-fixture', guest['Id']]).decode().strip()
        with (fixture / 'rootfs.tar').open('xb') as target:
            subprocess.run(['docker', 'export', export], stdout=target, stderr=subprocess.PIPE, check=True, timeout=60)
        contents = fixture / 'rootfs'; contents.mkdir()
        run(['tar', '-xf', str(fixture / 'rootfs.tar'), '-C', str(contents)])
        if bundle:
            paths = {'bin/goldenhoop-agent': 'usr/local/bin/goldenhoop-agent',
                     'bin/goldenhoop-init': 'sbin/goldenhoop-init',
                     'config/microvm-guest.json': 'etc/goldenhoop/guest.json'}
            observed = {asset: digest(contents / target) for asset, target in paths.items()}
            assert observed == {asset: bundle.file_hashes[asset] for asset in paths}
            report['installed_guest_assets_sha256'] = observed
        run(['mkfs.ext4', '-q', '-F', '-b', '4096', '-d', str(contents), str(fixture / 'rootfs.ext4'), '262144'], timeout=120)
        (fixture / 'rootfs.ext4').chmod(0o400)
        shutil.copyfile(args.binary.resolve(strict=True), binary); binary.chmod(0o500)
        boot = {name: artifact(fixture / path) for name, path in [
            ('firecracker', 'firecracker'), ('jailer', 'jailer'), ('kernel', 'kernel'), ('rootfs', 'rootfs.ext4')]}
        report['artifacts'] = boot; report['binary_sha256'] = digest(binary)
        if bundle:
            assert report['binary_sha256'] == bundle.file_hashes['bin/goldenhoop-firecracker']
        builder = json.loads(run(['docker', 'image', 'inspect', args.builder_image]))[0]
        assert builder['Config']['Labels']['dev.goldenhoop.owner'] == args.owner
        assert builder['Config']['Labels']['dev.goldenhoop.source'] == args.source_commit
        assert builder['Config']['Labels']['dev.goldenhoop.task'] == 'm4-native-volume-boot-builder'
        inventory_name = 'ghnv-' + uuid.UUID(installation).hex + '-inventory'
        containers.append(inventory_name)
        container_ids[inventory_name] = run(['docker', 'create', '-i', '--name', inventory_name, '--label', 'dev.goldenhoop.owner=' + installation,
            '--label', 'dev.goldenhoop.task=m4-native-volume-boot-fixture', '--runtime', 'runsc', '--network', 'none',
            '--read-only', '--cap-drop', 'ALL', '--security-opt', 'no-new-privileges', '--memory', '512m',
            '--memory-swap', '512m', '--pids-limit', '64', '--cpu-period', '100000', '--cpu-quota', '100000',
            '--entrypoint', '/bin/sh', builder['Id'],
            '-c', 'set -e; read release; test "$release" = go; cat /opt/goldenhoop/inventory.json; '
                  'printf "\\n---\\n"; exec /usr/local/bin/goldenhoop-image-builder volume-inventory']).decode().strip()
        inventory_client = subprocess.Popen(['docker', 'start', '-ai', inventory_name], stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        until = time.monotonic() + 30
        while True:
            actual = json.loads(run(['docker', 'inspect', inventory_name]))[0]
            if actual['State']['Running']:
                break
            assert inventory_client.poll() is None and time.monotonic() < until
            time.sleep(.05)
        assert actual['Id'] == container_ids[inventory_name]
        inventory_host = host_identity(actual['Id'], actual['State']['Pid'])
        host = host_observe(actual['Id'], actual['State']['Pid'])
        assert all(host[key] == inventory_host[key] for key in inventory_host)
        stdout, stderr = inventory_client.communicate(b'go\n', timeout=30)
        assert inventory_client.returncode == 0, stderr
        prepared_inventory, volume_inventory = map(json.loads, stdout.split(b'\n---\n', 1))
        run(['docker', 'rm', inventory_name]); containers.remove(inventory_name)
        until = time.monotonic() + 15
        while not host_absent(host):
            assert time.monotonic() < until; time.sleep(.05)
        policy = dict(profile='local-firecracker', max_volumes=16, max_bytes=256 * 1024**2,
            builder_image=builder['Id'], inventory=volume_inventory, runtime='runsc', allow_runc_development=False)
        cfg = dict(installation_id=installation, data_root=str(fixture / 'd'), artifacts=boot,
            supervisor=artifact(binary), image='sha256:' + boot['rootfs']['sha256'],
            max_resources=dict(cpu_millis=2000, memory_bytes=512 * 1024**2, pids=256),
            capacity=dict(cpu_millis=2000, memory_bytes=2 * 1024**3, max_vms=2), max_ttl_seconds=300,
            native_volumes=dict(path=str(store), policy=policy),
            volume_snapshots=dict(store=dict(max_captures=2, max_bytes=256 * 1024**2), copy_timeout_seconds=45))
        if args.scope == 'public' or installed:
            report['scope'] = 'Authenticated REST volume lifecycle and prepared-image boot; private capture/restore and full M4-M6 are separate gates.'
            if installed:
                report['scope'] = 'Actual installed systemd manager, public KVM volume workload, same-namespace recovery and native retirement.'
            if upgrade:
                report['scope'] = 'Actual installed supervisor version change after drain; original KVM volume backing, guest readback and collection.'
            exercise_public(builder['Id'], prepared_inventory)
            return
        write(policy_path, policy)
        report['legacy_producer'] = dict(source=LEGACY_VOLUME_SOURCE, binary_sha256=legacy_sha256)
        volume_call('initialize', executable=legacy_binary)
        assert volume_root_binding(store, installation)['format'] == 1

        def provision(name, executable):
            request = dict(installation=installation, volume=str(uuid.uuid4()), generation=str(uuid.uuid4()),
                           creation=str(uuid.uuid4()), spec=dict(profile='local-firecracker', capacity_bytes=16 * 1024**2))
            report['volumes'].append(dict(name=name, request=request)); save()
            ready = volume_call('provision', request, executable=executable)
            report['volumes'][-1]['reference'] = ready['reference']; save()

        for name in ['rw', 'ro']:
            provision(name, legacy_binary)
        first_request = report['volumes'][0]['request']
        refused = volume_call('inspect', first_request, expect=False)
        assert 'requires explicit settled-store upgrade' in refused['error'], refused
        legacy_lease = attachment('legacy', report['volumes'][0], False, str(uuid.uuid4()))
        report['legacy_attachment'] = legacy_lease
        save()
        reserved = volume_call('reserve-attachment', legacy_lease, executable=legacy_binary)
        assert not reserved['status']['closed'] and not reserved['status']['dispatched'], reserved
        before = migration_inventory(store, installation, report['volumes'])
        fenced = volume_call('upgrade', expect=False)
        assert 'all legacy attachments must be closed' in fenced['error'], fenced
        assert migration_inventory(store, installation, report['volumes']) == before
        case('original_format1_open_and_upgrade_refusals_preserve_original_backings',
             dict(current_open_refusal=refused, open_lease_upgrade_refusal=fenced, original=before))
        closed = volume_call('close-attachment', legacy_lease, executable=legacy_binary)
        assert closed['status']['closed'] and not closed['status']['dispatched'], closed
        closed_path = store / uuid.UUID(legacy_lease['attachment']).hex[:2] / ('lease-' + legacy_lease['attachment'] + '.json')
        closed_sha = digest(closed_path)
        updated = volume_call('upgrade')
        assert updated['root_format'] == 2
        after = migration_inventory(store, installation, report['volumes'])
        assert after['root']['format'] == 2 and dict(after['root'], format=1) == before['root']
        assert after['quota'] == before['quota'] and after['disks'] == before['disks']
        assert digest(closed_path) == closed_sha
        retired = volume_call('inspect', first_request, expect=False, executable=legacy_binary)
        assert retired['result'] == 'refused'
        for item in report['volumes']:
            ready = volume_call('observe-ready', item['request'])
            assert ready['reference'] == item['reference']
        assert volume_call('upgrade')['root_format'] == 2
        assert migration_inventory(store, installation, report['volumes']) == after
        case('settled_format1_upgrade_preserves_volume_identity_bytes_and_closed_history',
             dict(current=after, previous_format_refusal=retired, closed_lease_sha256=closed_sha))
        legacy_lease = None
        for slot in range(2, 8):
            provision(f'extra-{slot}', volume_binary)
        case('actual_runsc_formatted_backings_before_vm_boot', {'inventory': volume_inventory, 'original_inventory_host_absent': True})
        # A synthetic empty shared destination inside this private namespace
        # must be refused before the first alias or attachment lease exists.
        shared = fixture / 's'
        shared_cfg = copy.deepcopy(cfg); shared_cfg['data_root'] = str(shared)
        shared.mkdir(mode=0o700)
        libc = ctypes.CDLL(None, use_errno=True)
        assert libc.mount(os.fsencode(shared), os.fsencode(shared), None, 1 << 12, None) == 0, os.strerror(ctypes.get_errno())
        guard = os.open(shared, os.O_PATH | os.O_NOFOLLOW | os.O_CLOEXEC)
        metadata = os.fstat(guard)
        shared_fixture = (shared, mount_id(guard), (metadata.st_dev, metadata.st_ino), guard)
        assert libc.mount(None, os.fsencode(shared), None, 1 << 20, None) == 0, os.strerror(ctypes.get_errno())
        write(config, shared_cfg)
        manager = Manager(binary, config, shared_cfg); manager.start()
        original_leases = {str(path): digest(path) for path in store.glob('??/lease-*')}
        rejected_intent = creation(); report['creation_intents'].append(rejected_intent); save()
        rejected = call(rejected_intent, expect=False)
        assert rejected['code'] == 'backend_unavailable', rejected
        assert not list(store.glob('??/alias-*.lock'))
        assert {str(path): digest(path) for path in store.glob('??/lease-*')} == original_leases
        journals = sorted((shared / 'records').glob('*.json'))
        assert len(journals) == 1
        rejected_record = json.loads(journals[0].read_bytes())
        assert not rejected_record['ever_ready'] and rejected_record['process'] is None
        # The supervisor records the refusal before its diagnostic stderr is collected.
        assert (rejected_record['error'] or '').startswith(
            'UnsupportedCapability: native volume publication requires a private destination mount;'
        ), rejected_record
        report['shared_destination_rejection'] = dict(reply=rejected, journal=rejected_record)
        capture('shared_destination_rejected_before_lease_publication')
        assert not manager.close(), manager.stop_error
        rejected_observation = manager.observe(json.loads(journals[0].read_bytes()))
        assert not any(rejected_observation['paths'].values()), rejected_observation
        assert all(not p['present'] or p.get('identity_start_matches') is False for p in rejected_observation['processes'].values()), rejected_observation
        close_shared_fixture()
        case('shared_destination_refused_before_aliases_or_leases_and_physically_collected',
             dict(reply=rejected, observation=rejected_observation, original_shared_fixture_mount_absent=True))
        manager = None
        write(config, cfg)
        report['driver_config'] = cfg
        manager = Manager(binary, config, cfg); manager.start()
        intent = creation()
        report['creation_intents'].append(intent)
        capture('before_first_vm_create')
        first = call(intent); handles[first['sandbox_id']] = first
        original = record(first); manager.assert_parent(original)
        case('actual_jail_aliases_vmm_drives_and_pid1_inventory_before_ready', original)
        assert call(intent) == first
        changed = copy.deepcopy(intent); changed['attachments'][0]['read_only'] = True
        assert call(changed, expect=False)['code'] == 'conflict'
        assert call({'operation': 'inspect', 'handle': first})['state'] == 'running'
        case('changed_attachment_intent_preserves_original_live_vm', {'generation': original['owner']['generation']})
        nonce = uuid.uuid4().hex
        observed = command(first, "import os,json,errno\nfrom pathlib import Path\n"
            "p=Path('/workspace/volumes/data/nonce');p.write_text(" + repr(nonce) + ");os.sync()\n"
            "assert p.read_text()==" + repr(nonce) + "\n"
            "try: Path('/workspace/volumes/readonly/refused').write_text('bad')\n"
            "except OSError as e: assert e.errno==errno.EROFS\n"
            "else: raise AssertionError('readonly guest mount accepted a write')\n"
            "assert not Path('/workspace/volumes/readonly/refused').exists()\n"
            "try: os.rename('/workspace/volumes','/workspace/replaced-volumes')\n"
            "except OSError as e: assert e.errno in [errno.EBUSY,errno.EROFS,errno.EACCES,errno.EPERM]\n"
            "else: raise AssertionError('protected guest anchor renamed')\n"
            "print(json.dumps([l for l in Path('/proc/self/mountinfo').read_text().splitlines() if '/workspace/volumes' in l]))")
        case('guest_rw_roundtrip_ro_kernel_write_denial_and_anchor_rename_refusal', json.loads(observed))
        call({'operation': 'pause', 'handle': first}); call({'operation': 'resume', 'handle': first})
        assert command(first, "from pathlib import Path;print(Path('/workspace/volumes/data/nonce').read_text())") == nonce
        case('pause_resume_retains_original_volume_data', {'generation': original['owner']['generation']})
        death = manager.hard_kill(); manager.start()
        assert call(intent) == first
        assert command(first, "from pathlib import Path;print(Path('/workspace/volumes/data/nonce').read_text())") == nonce
        case('manager_sigkill_adopts_original_supervisor_and_mounts_without_republication', death)
        generation = uuid.UUID(original['owner']['generation'])
        alias = Path(cfg['data_root']) / 'vm' / generation.hex[:12] / 'j/firecracker' / str(generation) / 'root/volumes/disk-0.ext4'
        backing = store / uuid.UUID(report['volumes'][0]['request']['volume']).hex[:2] / ('volume-' + report['volumes'][0]['request']['volume'] + '.disk')
        check = os.open(alias, os.O_PATH | os.O_CLOEXEC | os.O_NOFOLLOW)
        try:
            original_mount = mount_id(check)
            metadata = os.fstat(check)
            identity = (metadata.st_dev, metadata.st_ino)
            assert identity == (backing.stat().st_dev, backing.stat().st_ino)
        finally:
            os.close(check)
        report['fixture_foreign_mount_intent'] = {'path': str(alias), 'source': str(backing), 'original_mount': original_mount}; save()
        run(['mount', '--bind', str(backing), str(alias)])
        guard = os.open(alias, os.O_PATH | os.O_CLOEXEC | os.O_NOFOLLOW)
        foreign = (alias, mount_id(guard), identity, guard)
        assert foreign[1] != original_mount
        refused = call({'operation': 'remove', 'handle': first}, expect=False)
        assert mount_id(guard) == foreign[1] and backing.stat().st_nlink == 1
        check = os.open(alias, os.O_PATH | os.O_CLOEXEC | os.O_NOFOLLOW)
        try:
            assert mount_id(check) == foreign[1]
        finally:
            os.close(check)
        case('foreign_same_inode_bind_mount_survives_product_collection_refusal',
             {'refused': refused, 'original_mount': original_mount, 'foreign_mount': foreign[1], 'backing_inode': identity})
        close_foreign()
        case('fixture_collects_only_its_original_foreign_mount_before_product_retry', {'foreign_mount_absent': True})
        case('first_vm_positive_process_cgroup_mount_and_lease_collection', remove(first))

        maximum_slots = [(f'vol{index}' + 'x' * 44, item, index % 2 == 1)
                         for index, item in enumerate(report['volumes'])]
        maximum_intent = creation(maximum_slots)
        report['creation_intents'].append(maximum_intent)
        save()
        maximum = call(maximum_intent)
        handles[maximum['sandbox_id']] = maximum
        expected_modes = {name: 'ro' if read_only else 'rw' for name, _, read_only in maximum_slots}
        observed = json.loads(command(maximum, """
import json
from pathlib import Path
prefix = '/workspace/volumes/'
mounts = {}
for line in Path('/proc/self/mountinfo').read_text().splitlines():
    fields = line.split()
    if fields[4].startswith(prefix):
        assert fields[4][len(prefix):] not in mounts
        mounts[fields[4][len(prefix):]] = fields[5].split(',')[0]
cmdline = Path('/proc/cmdline').read_text()
argument = next(word.split('=', 1)[1] for word in cmdline.split()
                if word.startswith('goldenhoop.volumes='))
print(json.dumps(dict(modes=mounts, cmdline_bytes=len(cmdline.removesuffix(chr(10)).encode()),
                      volume_argument_bytes=len(argument.encode()), wire=argument.split(',', 1)[0])))
"""))
        assert observed['modes'] == expected_modes, observed
        assert observed['cmdline_bytes'] < 2048 and observed['volume_argument_bytes'] <= 1152, observed
        assert observed['wire'] == '2', observed
        maximum_record = record(maximum)
        assert maximum_record['ever_ready']
        assert len(maximum_record['volume_boot']['guest']['devices']) == 8
        barrier_id = str(uuid.uuid4())
        vm_generation = uuid.UUID(maximum_record['owner']['generation'])
        jail = Path(cfg['data_root']) / 'vm' / vm_generation.hex[:12] / 'j/firecracker' / str(vm_generation) / 'root'
        assert jail.is_relative_to(fixture) and maximum_record['owner']['installation_id'] == installation
        manager.assert_parent(maximum_record)

        def barrier_call(action, identifier=barrier_id, expect=True):
            value = dict(jail=str(jail), process=maximum_record['process'],
                         guest=maximum_record['volume_boot']['guest'], barrier=identifier, action=action)
            process = subprocess.run([str(barrier_binary), str(write(fixture / 'barrier-request.json', value))],
                                     capture_output=True, timeout=30)
            if not expect:
                assert process.returncode == 1 and not process.stdout, (action, process.stderr)
                return process.stderr.decode(errors='replace')[-2000:]
            assert process.returncode == 0, (action, process.stderr.decode(errors='replace')[-2000:])
            return json.loads(process.stdout)

        rw = [(name, item) for name, item, read_only in maximum_slots if not read_only]
        backings = [store / uuid.UUID(item['request']['volume']).hex[:2]
                    / ('volume-' + item['request']['volume'] + '.disk') for _, item in rw]

        def backing_digests():
            return [digest(path) for path in backings]

        writer = str(uuid.uuid4())
        paths = ['/workspace/volumes/' + name + '/barrier-writer' for name, _ in rw]
        program = 'files = ' + repr(paths) + '\n' + """
import os, time
for tick in range(2000):
    for path in files:
        with open(path, 'wb') as file:
            file.write(f'{tick:016d}'.encode()); file.flush(); os.fsync(file.fileno())
    if tick == 0:
        print('barrier-writer-ready', flush=True)
    time.sleep(.025)
"""
        rpc(maximum, {'method': 'start', 'id': writer, 'command': {'argv': ['python3', '-c', program],
             'timeout_seconds': 90, 'max_output_bytes': 16384}}, 'execution')
        deadline = time.monotonic() + 15
        while True:
            events = rpc(maximum, {'method': 'events', 'id': writer, 'after': 0}, 'events')
            contents = b''.join(base64.b64decode(v['data']['data'], validate=True)
                                for v in events if v['kind'] == 'stdout')
            if b'barrier-writer-ready' in contents:
                break
            assert time.monotonic() < deadline, 'original mounted writer did not start'
            time.sleep(.05)
        first_freeze = barrier_call('quiesce')
        expected_frozen = ['not_dispatched' if slot[2] else 'frozen' for slot in maximum_slots]
        assert first_freeze['phase'] == 'quiesced' and first_freeze['workload_frozen']
        assert first_freeze['filesystems'] == expected_frozen and first_freeze['barrier'] == barrier_id
        original_digests = backing_digests()
        foreign_refused = barrier_call('thaw', str(uuid.uuid4()), expect=False)
        blocked = barrier_call('require_blocked')
        assert barrier_call('status') == first_freeze and barrier_call('quiesce') == first_freeze
        assert backing_digests() == original_digests, 'writable backing changed inside the original freeze'
        final_thaw = barrier_call('thaw')
        assert final_thaw['phase'] == 'resumed' and final_thaw['thaw_started'] and not final_thaw['workload_frozen']
        assert final_thaw['filesystems'] == ['not_dispatched' if slot[2] else 'thawed' for slot in maximum_slots]
        assert final_thaw['volumes'] == first_freeze['volumes'] and barrier_call('thaw') == final_thaw
        spent_refused = barrier_call('quiesce', expect=False)
        ready = barrier_call('require_ready')
        deadline = time.monotonic() + 10
        while True:
            final_digests = backing_digests()
            if all(after != before for before, after in zip(original_digests, final_digests)):
                break
            assert time.monotonic() < deadline, 'original task did not resume writes on all RW volumes'
            time.sleep(.05)
        assert rpc(maximum, {'method': 'inspect', 'id': writer}, 'execution')['state'] == 'running'
        rpc(maximum, {'method': 'cancel', 'id': writer}, 'execution')
        deadline = time.monotonic() + 10
        while True:
            writer_state = rpc(maximum, {'method': 'inspect', 'id': writer}, 'execution')
            if writer_state['state'] == 'cancelled' and writer_state['cleanup'] == 'complete':
                break
            assert time.monotonic() < deadline, writer_state
            time.sleep(.05)
        case('original_guest_volume_set_freezes_stable_backings_and_thaws_original_writer',
             dict(frozen=first_freeze, thawed=final_thaw, blocked=blocked, ready=ready,
                  foreign_refused=foreign_refused, spent_refused=spent_refused, writer=writer_state,
                  frozen_rw_sha256=original_digests, resumed_rw_sha256=final_digests))

        def same_original_mounts():
            native = record(maximum)
            for field in ('owner', 'process', 'supervisor', 'volume_boot'):
                assert native[field] == maximum_record[field], field
            assert native['phase'] == 'running' and not native.get('volume_snapshot_hold'), native
            alive = manager.observe(native)
            assert all(alive['processes'][key].get('identity_start_matches') for key in ('process', 'supervisor'))
            mounted = []
            for i, attachment in enumerate(native['volume_boot']['requests']):
                volume_id, lease_id = attachment['volume']['volume'], attachment['attachment']
                backing = store / uuid.UUID(volume_id).hex[:2] / f'volume-{volume_id}.disk'
                lease = store / uuid.UUID(lease_id).hex[:2] / f'lease-{lease_id}.json'
                binding = json.loads(lease.read_bytes())
                assert not binding['closed'] and binding['alias'] == str(vm_generation), binding
                fd = os.open(jail / 'volumes' / f'disk-{i}.ext4', os.O_PATH | os.O_NOFOLLOW | os.O_CLOEXEC)
                try:
                    metadata, source = os.fstat(fd), backing.stat()
                    assert (metadata.st_dev, metadata.st_ino) == (source.st_dev, source.st_ino)
                    mounted.append(dict(id=mount_id(fd), inode=source.st_ino, device=source.st_dev, lease=digest(lease)))
                finally:
                    os.close(fd)
            return mounted

        original_mounts = same_original_mounts()
        restore_nonce = str(uuid.uuid4())
        restore_marker = "from pathlib import Path\n" + f"paths = {paths!r}\nnonce = {restore_nonce!r}\n"
        assert command(maximum, restore_marker
                       + "for p in paths: Path(p).with_name('snapshot-marker').write_text(nonce)\n"
                       + "print(nonce)") == restore_nonce
        captured = start_snapshot(maximum)
        published = wait_snapshot(maximum, captured, 'ready')
        assert published['control'] == dict(freeze_dispatched=True, pause_dispatched=True,
                                           pause_observed=True, resume_started=True), published
        assert not published['source_collected'] and same_original_mounts() == original_mounts
        durable = json.loads(snapshot_path(captured).read_bytes())
        manifest = durable['publication']['manifest']
        original = manifest['intent']['source']
        assert original == dict(installation=installation, sandbox=maximum['sandbox_id'],
                                source_generation=str(vm_generation), capture=captured,
                                request_sha256=maximum_record['owner']['request_sha256']), original
        assert durable['publication']['reference'] == published['reference']
        assert manifest['frozen']['filesystems'] == expected_frozen
        assert durable['thawed']['filesystems'] == final_thaw['filesystems']
        disks = snapshot_files(captured)
        assert disks == [snapshot_path(captured).parent / f'snapshot-{captured}-{i}.disk' for i in range(8)]
        assert len(manifest['artifacts']) == len(manifest['intent']['slots']) == len(disks)
        verified_disks = []
        for i, (disk, artifact_entry, slot) in enumerate(zip(disks, manifest['artifacts'], manifest['intent']['slots'])):
            assert slot['attachment'] == maximum_record['volume_boot']['requests'][i]
            assert artifact_entry['id'] == slot['artifact']
            metadata = disk.lstat()
            disk_sha = digest(disk)
            assert stat.S_ISREG(metadata.st_mode) and (metadata.st_uid, metadata.st_gid, metadata.st_nlink) == (0, 0, 1)
            assert stat.S_IMODE(metadata.st_mode) == 0o400 and metadata.st_size == artifact_entry['size_bytes']
            assert disk_sha == artifact_entry['sha256']
            assert (metadata.st_dev, metadata.st_ino) not in [(m['device'], m['inode']) for m in original_mounts]
            if slot['attachment']['read_only']:
                volume_id = slot['attachment']['volume']['volume']
                assert digest(store / uuid.UUID(volume_id).hex[:2] / f'volume-{volume_id}.disk') == disk_sha
            verified_disks.append(dict(name=disk.name, inode=metadata.st_ino, device=metadata.st_dev,
                                       size=metadata.st_size, sha256=disk_sha))
        assert len({(v['device'], v['inode']) for v in verified_disks}) == 8
        worker_capture = dict(installation=installation, capture=captured, source=maximum,
                              attachments=maximum_record['volume_boot']['requests'])
        publication = call(dict(operation='volume_snapshot_publication', request=worker_capture))
        assert set(publication) == {'store', 'request_sha256', 'reference', 'artifacts', 'runtime'}
        assert re.fullmatch(r'[a-f0-9]{64}', publication['request_sha256'])
        assert publication['reference'] == published['reference']
        assert publication['artifacts'] == [
            dict(attachment=slot['attachment']['attachment'], **artifact)
            for slot, artifact in zip(manifest['intent']['slots'], manifest['artifacts'])
        ]
        partial = dict(worker_capture, attachments=worker_capture['attachments'][:-1])
        assert call(dict(operation='volume_snapshot_publication', request=partial), expect=False)['code'] == 'conflict'
        published_binding = call(dict(operation='volume_snapshot_bind', request=worker_capture))
        assert published_binding['request'] == worker_capture
        assert published_binding['store'] == publication['store']
        bound_publication = dict(operation='volume_snapshot_publication', request=worker_capture,
                                 expected_store=published_binding['store'])
        assert call(bound_publication) == publication
        assert call(dict(bound_publication, expected_store=str(uuid.uuid4())),
                    expect=False)['code'] == 'conflict'

        def drive_snapshot(binding, action, expect=True):
            progress = call(dict(operation='volume_snapshot_drive', binding=binding, action=action),
                            expect=expect)
            if expect:
                assert progress['store'] == binding['store']
                assert re.fullmatch(r'[a-f0-9]{64}', progress['request_sha256'])
                return progress['outcome']
            return progress

        assert call(dict(operation='volume_snapshot_close_unstarted', binding=published_binding)) is None
        unused_request = dict(worker_capture, capture=str(uuid.uuid4()))
        unused_binding = call(dict(operation='volume_snapshot_bind', request=unused_request))
        closed_unused = drive_snapshot(unused_binding, 'reconcile')['refused']
        assert closed_unused['capture'] == unused_request['capture']
        assert closed_unused['store'] == published_binding['store']
        assert call(dict(operation='volume_snapshot_close_unstarted', binding=unused_binding)) == closed_unused
        assert drive_snapshot(unused_binding, 'reconcile') == {'refused': closed_unused}
        crossed_store = dict(unused_binding, store=str(uuid.uuid4()))
        assert call(dict(operation='volume_snapshot_close_unstarted', binding=crossed_store), expect=False)['code'] == 'conflict'
        assert snapshot_call('capture', maximum, unused_request['capture'], expect=False)['code'] == 'invalid_state'
        assert not snapshot_path(unused_request['capture']).exists() and not snapshot_files(unused_request['capture'])
        case('production_snapshot_copies_exact_original_volume_set_and_releases_same_vm',
             dict(status=published, journal=durable, objects=verified_disks, original_mounts=original_mounts,
                  worker_publication=publication, unused_closed_claim=closed_unused))

        interrupted = str(uuid.uuid4())
        interrupted_binding = call(dict(operation='volume_snapshot_bind',
                                        request=dict(worker_capture, capture=interrupted)))
        wrong_owner = dict(interrupted_binding, store=str(uuid.uuid4()))
        assert drive_snapshot(wrong_owner, 'start', expect=False)['code'] == 'conflict'
        assert not snapshot_path(interrupted).exists()
        snapshot_jobs[interrupted] = maximum
        accepted = drive_snapshot(interrupted_binding, 'start')['status']
        assert accepted['capture'] == interrupted and accepted['phase'] == 'reserved', accepted
        assert not accepted['source_released'] and accepted['reference'] is None, accepted
        path = snapshot_path(interrupted)
        manager_pid = manager.owner['process']['pid']
        descriptor = os.pidfd_open(manager_pid)
        try:
            proc = Path(f'/proc/{manager_pid}/stat')

            def manager_stat():
                fields = proc.read_text().rsplit(')', 1)[1].split()
                assert int(fields[19]) == manager.owner['process']['start_ticks']
                return fields[0]

            deadline = time.monotonic() + 30
            while True:
                before_cut = json.loads(path.read_bytes())
                if before_cut['phase'] == 'capturing' and before_cut['control']['pause_observed']:
                    manager_stat()
                    signal.pidfd_send_signal(descriptor, signal.SIGSTOP)
                    stopped = time.monotonic() + 5
                    while manager_stat() not in ('T', 't'):
                        assert time.monotonic() < stopped, 'original manager did not stop'
                        time.sleep(.001)
                    break
                assert time.monotonic() < deadline and before_cut['phase'] in ('reserved', 'capturing'), before_cut
                time.sleep(.001)
            cut = json.loads(path.read_bytes())
            native = record(maximum)
            assert cut['phase'] == 'capturing' and cut['control']['pause_observed'], cut
            assert cut['publication'] is None and cut['thawed'] is None and not snapshot_files(interrupted)
            assert native['volume_snapshot_hold'] == dict(capture=interrupted, store=cut['header']['store'])
            death = manager.hard_kill()
        finally:
            try:
                signal.pidfd_send_signal(descriptor, signal.SIGCONT)
            except ProcessLookupError:
                pass
            finally:
                os.close(descriptor)
        assert json.loads(path.read_bytes()) == cut and record(maximum)['volume_snapshot_hold'] == native['volume_snapshot_hold']
        manager.start()
        blocked_resume = call(dict(operation='resume', handle=maximum), expect=False)
        blocked_collection = snapshot_call('collect', maximum, interrupted, expect=False)
        assert blocked_resume['code'] in ('backend_unavailable', 'invalid_state'), blocked_resume
        assert blocked_collection['code'] == 'invalid_state', blocked_collection
        pending = snapshot_call('inspect', maximum, interrupted)
        assert pending['phase'] == 'capturing' and not pending['source_released'] and pending['reference'] is None
        drive_snapshot(interrupted_binding, 'reconcile')
        failed = wait_snapshot(maximum, interrupted, 'failed')
        settled = json.loads(path.read_bytes())
        assert not failed['source_collected'] and failed['reference'] is None and failed['control']['resume_started']
        assert settled['publication'] is None and settled['thawed']['filesystems'] == final_thaw['filesystems']
        assert same_original_mounts() == original_mounts
        recovered = command(maximum, "from pathlib import Path\n"
                            f"for p in {paths!r}:\n"
                            "    check = Path(p).with_name('snapshot-recovered')\n"
                            "    check.write_text('same guest')\n"
                            "    assert check.read_text() == 'same guest'\n"
                            "print('same guest')")
        assert recovered == 'same guest'
        assert snapshot_call('capture', maximum, interrupted) == failed
        assert snapshot_call('inspect', maximum, captured) == published
        case('manager_death_before_snapshot_publication_requires_original_thaw_without_recopy',
             dict(original_manager=death, cut=cut, pending=pending, failed=failed, thawed=settled['thawed'],
                  blocked_resume=blocked_resume, blocked_collection=blocked_collection, guest=recovered,
                  collection=collect_snapshot(maximum, interrupted)))
        case('eight_long_named_volumes_boot_within_x86_vmm_budget_and_collect',
             dict(guest=observed, collection=remove(maximum), generation=maximum_record['owner']['generation']))
        assert snapshot_call('inspect', maximum, captured) == published
        assert [digest(disk) for disk in disks] == [v['sha256'] for v in verified_disks]
        refused = snapshot_call('collect', first, captured, expect=False)
        assert refused['code'] in ('backend_unavailable', 'conflict', 'invalid_state'), refused
        assert all(disk.is_file() for disk in disks)

        targets = [dict(installation=installation, volume=str(uuid.uuid4()), generation=str(uuid.uuid4()),
                        creation=str(uuid.uuid4()), spec=slot['attachment']['volume']['spec'])
                   for slot in manifest['intent']['slots']]
        restore_id = str(uuid.uuid4())
        restore_intent = dict(restore=restore_id, snapshot=published['reference'], volumes=targets)
        foreign_restore = restore_call(restore_intent, handle=first, expect=False)
        assert foreign_restore['code'] in ('backend_unavailable', 'conflict', 'invalid_state'), foreign_restore
        changed = dict(restore_intent, snapshot=dict(published['reference'], manifest_sha256='0' * 64))
        assert restore_call(changed, handle=maximum, expect=False)['code'] == 'invalid_state'
        assert not any(native_disk(item['volume']).exists() for item in targets)
        origin = call(dict(operation='volume_restore_bind', capture=published_binding,
                           reference=published['reference']))
        assert origin['capture'] == published_binding and origin['reference'] == published['reference']
        assert origin['destination'] == manifest['intent']['source_store']
        binding = dict(source=origin, restore=restore_id, target=str(uuid.uuid4()),
                       slots=[dict(volume=volume, attachment=str(uuid.uuid4())) for volume in targets])
        unused = dict(binding, restore=str(uuid.uuid4()), target=str(uuid.uuid4()),
                      slots=[dict(attachment=str(uuid.uuid4()), volume=dict(
                          item, volume=str(uuid.uuid4()), generation=str(uuid.uuid4()),
                          creation=str(uuid.uuid4()))) for item in targets])
        closed = drive_restore(unused, 'reconcile')
        assert closed['state'] == 'refused' and closed['receipt']['restore'] == unused['restore']
        assert closed['receipt']['store'] == origin['destination']
        assert drive_restore(unused, 'reconcile') == closed
        assert drive_restore(unused, 'start', expect=False)['code'] in ('backend_unavailable', 'invalid_state')
        assert not any(native_disk(item['volume']['volume']).exists() for item in unused['slots'])
        wrong_store = dict(binding, source=dict(origin, destination=str(uuid.uuid4())))
        assert drive_restore(wrong_store, 'start', expect=False)['code'] == 'conflict'
        restore_jobs[restore_id] = dict(binding=binding, imported=False)
        report['restore_intent'] = restore_intent; save()
        imported = drive_restore(binding, 'start')
        assert imported['state'] == 'imported'
        restored = dict(restore=restore_id, phase='ready', references=imported['references'])
        restore_jobs[restore_id]['imported'] = True
        assert len(restored['references']) == len(targets)
        assert drive_restore(binding, 'reconcile') == imported
        crossed = copy.deepcopy(binding)
        crossed['slots'][0]['attachment'] = str(uuid.uuid4())
        assert drive_restore(crossed, 'reconcile', expect=False)['code'] == 'conflict'
        assert restore_call(restore_intent, expect=False)['code'] == 'conflict'
        assert drive_restore(binding, 'start', expect=False)['code'] in ('backend_unavailable', 'invalid_state')
        restored_slots = []
        restored_objects = []
        for i, (reference, target, original_slot) in enumerate(zip(restored['references'], targets, manifest['intent']['slots'])):
            original_mode = original_slot['attachment']['read_only']
            assert reference['format'] == 2 and reference['generation'] == target['generation']
            assert reference['volume'] == target['volume'] and reference['creation'] == target['creation']
            assert reference['filesystem_uuid'] == original_slot['backing']['filesystem_uuid']
            assert reference['filesystem_uuid'] != reference['generation']
            original = reference['restored']
            assert original['read_only'] is original_mode and original['restore'] == restore_id
            assert original['snapshot'] == published['reference'] and original['slot'] == i
            assert original['source_volume'] == original_slot['backing']['volume']
            assert original['source_reference_sha256'] == original_slot['attachment']['reference_sha256']
            file = native_disk(target['volume'])
            metadata = file.lstat()
            assert stat.S_ISREG(metadata.st_mode) and stat.S_IMODE(metadata.st_mode) == 0o660
            assert (metadata.st_uid, metadata.st_gid, metadata.st_nlink) == (0, 10000, 1)
            assert (metadata.st_dev, metadata.st_ino) == (reference['backing']['device'], reference['backing']['inode'])
            assert (metadata.st_dev, metadata.st_ino) not in {
                (item['device'], item['inode']) for item in original_mounts + verified_disks}
            assert digest(file) == verified_disks[i]['sha256'] == original['artifact']['sha256']
            restored_slots.append((original_slot['attachment']['mount_name'],
                                   dict(request=target, reference=reference), original_mode))
            restored_objects.append(dict(path=str(file), inode=metadata.st_ino, device=metadata.st_dev,
                                         sha256=verified_disks[i]['sha256']))
        assert len({(v['device'], v['inode']) for v in restored_objects}) == len(targets)
        case('original_snapshot_import_publishes_the_complete_independent_native_volume_set',
             dict(status=restored, objects=restored_objects, foreign=foreign_restore,
                  bound_restore=binding, unused_id_closure=closed['receipt']))
        retained_publication = call(bound_publication)
        assert retained_publication == publication
        assert call(dict(operation='volume_snapshot_close_unstarted', binding=unused_binding)) == closed_unused
        observed_collection = drive_snapshot(published_binding, 'collect')['status']
        collection = collect_snapshot(maximum, captured)
        assert observed_collection == collection
        assert call(dict(operation='volume_snapshot_publication', request=worker_capture),
                    expect=False)['code'] == 'invalid_state'
        case('ready_snapshot_survives_original_vm_removal_until_exact_owner_collects_it',
             dict(retained=published, refused=refused, collection=collection,
                  worker_publication=retained_publication))
        report['volume_snapshot_acceptance'] = 'private_capture'

        second_intent = creation()
        report['creation_intents'].append(second_intent); save()
        second = call(second_intent); handles[second['sandbox_id']] = second
        assert second['backend_ref'] != first['backend_ref']
        assert command(second, "from pathlib import Path;print(Path('/workspace/volumes/data/nonce').read_text())") == nonce
        case('fresh_rw_guest_recovers_original_ext4_data_after_prior_vmm_collection', record(second))
        # A collection request permanently closes future volume admission even
        # while its existing live lease prevents unlink. Exercise this only
        # after the independent subsequent boot has actually read the data.
        for item in report['volumes'][:2]:
            volume_call('collect', item['request'], expect=False)
        case('native_collection_refuses_original_live_vm_leases', {'live_generation': record(second)['owner']['generation']})
        original_second = record(second)
        supervisor = original_second['supervisor']
        fd = os.pidfd_open(supervisor['pid'])
        try:
            parts = (Path('/proc') / str(supervisor['pid']) / 'stat').read_text().rsplit(')', 1)[1].split()
            assert int(parts[19]) == supervisor['start_ticks']
            signal.pidfd_send_signal(fd, signal.SIGKILL)
        finally:
            os.close(fd)
        until = time.monotonic() + 20
        while (Path('/proc') / str(supervisor['pid'])).exists():
            assert time.monotonic() < until; time.sleep(.05)
        case('original_supervisor_sigkill_then_original_vm_and_mount_collection', remove(second))
        for item in report['volumes']:
            collected = volume_call('collect', item['request'])
            assert collected['status']['phase'] == 'collected' and not collected['status']['reserved']
            item['final_collection'] = collected
        case('original_backings_collected_only_after_all_vm_aliases_and_leases_close', {'volumes': len(report['volumes'])})
        assert not snapshot_files(captured) and not any(native_disk(item['request']['volume']).exists() for item in report['volumes'])
        assert drive_restore(binding, 'reconcile') == imported
        restored_intent = creation(restored_slots, restore=binding)
        report['creation_intents'].append(restored_intent); save()
        flipped = copy.deepcopy(restored_intent)
        flipped['attachments'][1]['read_only'] = False
        assert call(flipped, expect=False)['code'] in ('backend_unavailable', 'conflict', 'invalid_state')
        assert not (fixture / 'd/records' / (flipped['sandbox']['id'] + '.json')).exists()
        restored_vm = call(restored_intent)
        handles[restored_vm['sandbox_id']] = restored_vm
        restored_native = record(restored_vm)
        assert restored_native['ever_ready'] and restored_native['owner']['generation'] != str(vm_generation)
        assert restored_native['volume_boot']['restored_references'] == restored['references']
        assert all(after['serial'] != before['serial']
                   and after['filesystem_uuid'] == before['filesystem_uuid']
                   and after['read_only'] == before['read_only']
                   for after, before in zip(restored_native['volume_boot']['guest']['devices'],
                                            maximum_record['volume_boot']['guest']['devices']))
        ro_paths = ['/workspace/volumes/' + name for name, _, ro in restored_slots if ro]
        proof = command(restored_vm, restore_marker + "import errno\n" + f"read_only = {ro_paths!r}\n"
            "for p in paths:\n"
            "    original=Path(p).with_name('snapshot-marker')\n"
            "    assert original.read_text()==nonce\n"
            "    original.write_text('independent:'+nonce)\n"
            "    assert original.read_text()=='independent:'+nonce\n"
            "for p in read_only:\n"
            "    try: (Path(p)/'snapshot-mutation').write_text(nonce)\n"
            "    except OSError as e: assert e.errno==errno.EROFS\n"
            "    else: raise AssertionError('restored RO drive allowed write')\n"
            "print(nonce)")
        assert proof == restore_nonce
        target_collection = remove(restored_vm)
        for item in targets:
            final = volume_call('collect', item)
            assert final['status']['phase'] == 'collected' and not final['status']['reserved']
            assert not native_disk(item['volume']).exists()
        restore_jobs.pop(restore_id)
        case('fresh_kvm_boot_reads_restored_data_after_original_collection_and_preserves_ro',
             dict(guest_nonce=proof, journal=restored_native, collection=target_collection,
                  restored_backings_absent=True, original_mounts_and_backings_absent=True))
        report['volume_snapshot_acceptance'] = 'private_capture_and_cold_restore'
        exercise_public(builder['Id'], prepared_inventory)

    def exercise_public(builder, inventory):
        public_volume = public_volume_suite(control_binary, binary, volume_binary, cfg, fixture,
                                            public_data, images_binary, args.image, builder, inventory,
                                            snapshot_support=not installed,
                                            installed_service=installed, supervisor_upgrade=upgrade,
                                            unit_template=unit_template)
        report['public_volume_validation'] = public_volume; save()
        assert public_volume['result'] == 'passed' and public_volume['cleanup'] == 'complete', (
            public_volume.get('error'), public_volume.get('cleanup_errors'), public_volume['cases'])
        report['public_volume_capability'] = True
        if installed:
            observed = public_volume['observations']
            assert (observed['original_installed_volume_mounts'] == observed['recovered_installed_volume_mounts']
                    and observed['manager']['retirement']['original_mounts_and_leases']['original_attachment_leases_closed'])
            report['installed_volume_namespace_retirement'] = observed['manager']['retirement']
        if upgrade:
            assert public_volume['observations']['supervisor_upgrade']['candidate_kvm_guest_read_original_volume_bytes']
        case('authenticated_gateway_worker_and_native_probe_observe_real_managed_volume_lifecycle',
             {'observed_public_cases': public_volume['cases'], 'cleanup': public_volume['cleanup']})
        report['result'] = 'passed'

    save()
    try:
        exercise()
    except Exception as error:
        report.update(result='failed', error=f'{type(error).__name__}: {error}', traceback=traceback.format_exc())
        capture('operation_failure_before_cleanup')
    finally:
        cleanup_errors = []
        if report.get('public_volume_validation', {}).get('cleanup') == 'unknown':
            cleanup_errors.append('public volume fixture ownership or collection remains unconfirmed')
        try:
            close_foreign()
        except Exception as error:
            cleanup_errors.append('owned foreign mount: ' + str(error))
        if manager:
            try:
                manager.ensure_collection_owner()
                for handle in list(handles.values()):
                    try:
                        remove(handle)
                    except Exception as error:
                        cleanup_errors.append('original remove: ' + str(error))
                for capture_id, handle in list(snapshot_jobs.items()):
                    try:
                        if snapshot_path(capture_id).exists() or snapshot_path(capture_id).with_suffix('.lock').exists():
                            collect_snapshot(handle, capture_id)
                    except Exception as error:
                        cleanup_errors.append('original volume snapshot: ' + str(error))
                for restore_id, intent in list(restore_jobs.items()):
                    try:
                        original = intent['binding']
                        state = 'imported' if intent['imported'] else drive_restore(original, 'reconcile')['state']
                        assert state in ('imported', 'refused', 'retired'), state
                        if state == 'imported':
                            for volume in [slot['volume'] for slot in original['slots']]:
                                final = volume_call('collect', volume)
                                assert final['status']['phase'] == 'collected' and not native_disk(volume['volume']).exists()
                    except Exception as error:
                        cleanup_errors.append('original volume restore: ' + str(error))
            except Exception as error:
                cleanup_errors.append('manager recovery: ' + str(error))
            try:
                assert not manager.close(), manager.stop_error
                for path in sorted((fixture / 'd/records').glob('*.json')):
                    value = json.loads(path.read_bytes())
                    assert value['phase'] == 'collected', value
                    observed = manager.observe(value)
                    assert not any(observed['paths'].values()), observed
                    assert all(not p['present'] or p.get('identity_start_matches') is False for p in observed['processes'].values()), observed
            except Exception as error:
                cleanup_errors.append('VM drain: ' + str(error))
            finally:
                capture('after_vm_drain_attempt')
                report['observations']['manager_final'] = report['diagnostics']['after_vm_drain_attempt'].get('manager')
        if shared_fixture is not None:
            try:
                close_shared_fixture()
            except Exception as error:
                cleanup_errors.append('owned shared destination fixture: ' + str(error))
        if legacy_lease is not None:
            try:
                version = volume_root_binding(store, installation)['format']
                executable = legacy_binary if version == 1 else volume_binary
                closed = volume_call('close-attachment', legacy_lease, executable=executable)
                assert closed['status']['closed'] and not closed['status']['dispatched']
            except Exception as error:
                cleanup_errors.append('original migration lease: ' + str(error))
        for item in report['volumes']:
            try:
                version = volume_root_binding(store, installation)['format']
                executable = legacy_binary if version == 1 else volume_binary
                item['final_collection'] = volume_call('collect', item['request'], executable=executable)
                assert item['final_collection']['status']['phase'] == 'collected'
            except Exception as error:
                cleanup_errors.append('backing collection: ' + str(error))
        for name in containers:
            try:
                value = json.loads(run(['docker', 'inspect', name]))[0]
                assert value['Id'] == container_ids[name]
                assert value['Config']['Labels']['dev.goldenhoop.owner'] == installation
                assert value['Config']['Labels']['dev.goldenhoop.task'] == 'm4-native-volume-boot-fixture'
                if value['State']['Running']:
                    assert name.endswith('-inventory')
                    try:
                        observed = host_identity(value['Id'], value['State']['Pid'])
                        if inventory_host is None:
                            inventory_host = observed
                        assert observed == inventory_host
                    except Exception as error:
                        # The creator-returned immutable container ID and owner
                        # labels above still authorize stopping this fixture.
                        # Missing host identity remains an unconfirmed cleanup,
                        # rather than preventing removal of the owned container.
                        cleanup_errors.append('inventory original host identity: ' + str(error))
                    run(['docker', 'kill', '--signal', 'KILL', value['Id']])
                    if inventory_client:
                        inventory_client.communicate(timeout=30)
                    until = time.monotonic() + 15
                    if inventory_host is not None:
                        while not host_absent(inventory_host):
                            assert time.monotonic() < until; time.sleep(.05)
                run(['docker', 'rm', value['Id']])
                assert not run(['docker', 'ps', '-aq', '--filter', 'name=^/' + name + '$']).strip()
            except Exception as error:
                cleanup_errors.append('fixture container: ' + str(error))
        try:
            assert not run(['docker', 'ps', '-aq', '--filter', 'label=dev.goldenhoop.installation=' + installation]).strip()
            assert not run(['docker', 'volume', 'ls', '-q', '--filter', 'label=dev.goldenhoop.installation=' + installation]).strip()
            assert not [l for l in Path('/proc/thread-self/mountinfo').read_text().splitlines()
                        if l.split()[4] == str(fixture) or l.split()[4].startswith(str(fixture) + '/')]
            assert not cleanup_errors, cleanup_errors
            assert (fixture.stat().st_dev, fixture.stat().st_ino) == fixture_node
            assert json.loads((fixture / 'owner.json').read_bytes()) == marker
            shutil.rmtree(fixture)
            assert not os.path.lexists(fixture)
            report['cleanup'] = 'complete'
            report['fixture_directory_absent'] = True
        except Exception as error:
            cleanup_errors.append('final absence: ' + str(error))
        if cleanup_errors:
            report.update(result='failed', cleanup='unknown', cleanup_errors=cleanup_errors, retained_fixture=str(fixture))
        save()
    print(json.dumps({key: report[key] for key in ['result', 'cleanup', 'cases']}), flush=True)
    return 0 if report['result'] == 'passed' and report['cleanup'] == 'complete' else 1


if __name__ == '__main__':
    raise SystemExit(main())
