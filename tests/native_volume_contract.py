"""Actual private native backing provider plus runsc formatter.

No KVM drive, alias dispatch, guest mount or volume snapshot result is claimed.
The fixture observes actual files and original API boundaries, never edits a
product record or supplies a replacement formatting attempt after a fault.
"""
import argparse
import copy
import datetime
import hashlib
import json
import os
import queue
from pathlib import Path
import re
import shutil
import signal
import stat
import struct
import subprocess
import sys
import threading
import time
import traceback
import uuid

import image_fault_proxy as proxy
from rootfs_host_fixture import absent as host_absent, observe as host_observe


parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--binary', type=Path, required=True)
parser.add_argument('--image', required=True)
parser.add_argument('--image-owner', required=True)
parser.add_argument('--source-commit', required=True)
parser.add_argument('--output', type=Path, required=True)
parser.add_argument('--prepare-mounts', action='store_true', help='Require real opaque detached mount preparation; no named alias or VMM result')
args = parser.parse_args()
assert sys.platform == 'linux' and os.geteuid() == 0
assert re.fullmatch(r'sha256:[0-9a-f]{64}', args.image)
assert re.fullmatch(r'[0-9a-f]{40}', args.source_commit)
root = Path(__file__).resolve().parents[1]
binary = args.binary.resolve()
destination = args.output.resolve()
assert binary.is_file() and destination.suffix == '.json' and not destination.exists()
assert subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=root).decode().strip() == args.source_commit
paths = [root / p for p in ['Cargo.toml', 'Cargo.lock', 'images/agent/Dockerfile', 'images/host/Dockerfile',
    'spec/domain.openapi.json', 'tests/native_volume_contract.py', 'tests/image_fault_proxy.py',
    'tests/rootfs_host_fixture.py', '.github/workflows/native-volume-aliases.yml' if args.prepare_mounts else '.github/workflows/native-volumes.yml']]
paths += sorted(p for p in (root / 'crates').rglob('*') if p.is_file() and '__pycache__' not in p.parts)
inputs = {p.relative_to(root).as_posix(): hashlib.sha256(p.read_bytes()).hexdigest() for p in paths}
objects = subprocess.check_output(['git', 'cat-file', '--batch'], cwd=root,
    input=('\n'.join(args.source_commit + ':' + p for p in sorted(inputs)) + '\n').encode())
offset = 0
for path in sorted(inputs):
    end = objects.index(b'\n', offset); header = objects[offset:end].split()
    assert len(header) == 3 and header[1] == b'blob'
    size = int(header[2]); start = end + 1
    assert hashlib.sha256(objects[start:start + size]).hexdigest() == inputs[path], path
    offset = start + size + 1
assert offset == len(objects)

owner = str(uuid.uuid4())
directory = Path('/var/lib') / ('goldenhoop-native-volume-' + uuid.UUID(owner).hex)
assert not directory.exists()
directory.mkdir(mode=0o700)
directory_identity = (directory.stat().st_dev, directory.stat().st_ino)
(directory / 'owner.json').write_text(json.dumps({'owner': owner, 'source': args.source_commit}))
(directory / 'owner.json').chmod(0o600)
destination.parent.mkdir(parents=True, exist_ok=True)
destination.touch(exist_ok=False)
report = dict(timestamp=datetime.datetime.now(datetime.timezone.utc).isoformat(), result='running', cleanup='pending',
    runtime='runsc', owner=owner, source_commit=args.source_commit, source_files_sha256=inputs,
    image=args.image, binary_sha256=hashlib.sha256(binary.read_bytes()).hexdigest(), cases=[], observations={},
    volumes=[], fixture_resources=[], public_volume_capability=False,
    kvm_drive_mount_acceptance='unverified', volume_snapshot_acceptance='unverified',
    detached_mount_preparation_required=args.prepare_mounts, named_alias_dispatch=False,
    scope=('Actual opaque detached mount protections and holder SIGKILL recovery, plus native owned files, quota, undispatched leases, runsc formatting and positive original collection'
           if args.prepare_mounts else 'Actual native owned files, quota, undispatched persistent leases, runsc formatting, original producer SIGKILL/lost create ACK and positive original collection only'))
processes = []
held_files = []
leases = []
reader_threads = []
server = server_thread = inventory_client = inventory_host = None
inventory_container = 'ghnv-' + uuid.UUID(owner).hex + '-inventory'
store = directory / 'store'
policy_path = directory / 'policy.json'
environment = dict(os.environ)


def save():
    destination.write_bytes((json.dumps(report, indent=2) + '\n').encode())


def docker(*parts, check=True):
    value = subprocess.run(['docker', *parts], capture_output=True, timeout=60)
    if check and value.returncode:
        raise RuntimeError(value.stderr.decode(errors='replace')[-3000:])
    return value


def inspect(kind, name):
    value = docker(kind, 'inspect', name, check=False)
    if value.returncode:
        assert re.search(rb'no such (?:object|image|container|volume)', value.stderr, re.I), value.stderr
        return None
    return json.loads(value.stdout)[0]


def write(path, value):
    assert not path.exists()
    path.write_bytes(json.dumps(value).encode()); path.chmod(0o600)
    return path


def command(action, path=None, policy=None):
    result = [str(binary), '--root', str(store), '--installation', owner, '--policy', str(policy or policy_path)]
    if path is not None:
        result += ['--request', str(path)]
    return result + [action]


def call(action, path=None, *, expected=0, policy=None):
    result = subprocess.run(command(action, path, policy), env=environment, capture_output=True, timeout=900)
    assert result.returncode == expected, (action, result.returncode, result.stdout, result.stderr)
    value = json.loads(result.stdout)
    assert (value['result'] == 'refused') == (expected != 0), value
    return value


def volume(label):
    request = dict(installation=owner, volume=str(uuid.uuid4()), generation=str(uuid.uuid4()), creation=str(uuid.uuid4()),
        spec=dict(profile='local-firecracker', capacity_bytes=4 * 1024**2))
    item = dict(label=label, request=request, request_path=str(write(directory / (label + '.json'), request)))
    report['volumes'].append(item); save()
    return item


def shard(item):
    return store / uuid.UUID(item['request']['volume']).hex[:2]


def backing(item):
    return shard(item) / ('volume-' + item['request']['volume'] + '.disk')


def journal(item):
    return json.loads((shard(item) / ('volume-' + item['request']['volume'] + '.json')).read_bytes())


def observe_file(item, reference):
    path = backing(item); m = path.stat()
    assert m.st_uid == 0 and m.st_gid == 10000 and stat.S_IMODE(m.st_mode) == 0o660 and m.st_nlink == 1
    assert m.st_size == item['request']['spec']['capacity_bytes'] == reference['capacity_bytes']
    assert m.st_dev == reference['backing']['device'] and m.st_ino == reference['backing']['inode']
    raw_receipt = json.loads(os.getxattr(path, 'user.goldenhoop.volume.backing.v1'))
    assert raw_receipt['identity'] == reference['backing'] and raw_receipt['store'] == reference['store']
    assert raw_receipt['volume'] == item['request']['volume'] and raw_receipt['disk'] == reference['disk']
    with path.open('rb') as file:
        file.seek(1024); block = file.read(1024)
    assert struct.unpack_from('<H', block, 0x38)[0] == 0xef53
    assert str(uuid.UUID(bytes=block[0x68:0x78])) == item['request']['generation'] == reference['filesystem_uuid']
    return dict(device=m.st_dev, inode=m.st_ino, size=m.st_size, mode=stat.S_IMODE(m.st_mode), receipt=raw_receipt,
        sha256=hashlib.sha256(path.read_bytes()).hexdigest())


def resource(item, part):
    return 'ghvf-' + uuid.UUID(owner).hex + '-' + uuid.UUID(item['request']['generation']).hex + '-' + part


def original_labels(actual, item, part):
    labels = actual['Labels'] if part in {'input', 'output'} else actual['Config']['Labels']
    request = item['request']
    expected = {'dev.goldenhoop.installation': owner, 'dev.goldenhoop.volume': request['volume'],
        'dev.goldenhoop.creation': request['creation'], 'dev.goldenhoop.generation': request['generation'],
        'dev.goldenhoop.role': 'volume-format', 'dev.goldenhoop.part': part}
    assert all(labels.get(k) == v for k, v in expected.items()), labels


def require_formatter_absent(item):
    state = journal(item)['formatter']
    if state is not None:
        assert state['phase'] == 'collected' and state['pending'] is None
        assert not state['input_created'] and not state['output_created']
        for part in ('seeder', 'formatter'):
            if state[part + '_id'] is not None:
                assert inspect('container', state[part + '_id']) is None
        if state['host'] is not None:
            assert host_absent(state['host']), state['host']
    for part in ('seeder', 'formatter'):
        assert inspect('container', resource(item, part)) is None
    for part in ('input', 'output'):
        assert inspect('volume', resource(item, part)) is None
    item['physical_formatter_absent'] = True; save()


def case(name, observation):
    assert name not in report['cases']
    report['cases'].append(name); report['observations'][name] = observation; save()
    print(json.dumps({'passed': name}), flush=True)


def no_mutation_since(before):
    later = proxy.STATE.snapshot()['requests'][len(before['requests']):]
    assert all(v['method'] not in {'POST', 'PUT', 'PATCH'} for v in later), later
    return later


def wait_until(predicate, process, seconds=120):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if predicate():
            return
        assert process.poll() is None, (process.returncode, process.communicate())
        time.sleep(.03)
    raise TimeoutError('Original native/provider boundary was not observed; no replacement attempt is allowed')


def kill_original(process):
    assert process.poll() is None
    fd = os.pidfd_open(process.pid)
    try:
        signal.pidfd_send_signal(fd, signal.SIGKILL)
    finally:
        os.close(fd)
    stdout, stderr = process.communicate(timeout=30)
    assert process.returncode == -9 and not Path('/proc/' + str(process.pid)).exists()
    return dict(pid=process.pid, status=process.returncode, original_process_absent=True,
        stdout=stdout.decode(errors='replace'), stderr=stderr.decode(errors='replace'))


def lease(label, item, reference, read_only=False, target=None, mount='data'):
    canonical = json.dumps(reference, sort_keys=True, separators=(',', ':')).encode()
    request = dict(attachment=str(uuid.uuid4()), volume=item['request'],
        reference_sha256=hashlib.sha256(b'goldenhoop.managed-volume.reference.v1\0' + canonical).hexdigest(),
        target=target or str(uuid.uuid4()), mount_name=mount, read_only=read_only)
    path = write(directory / (label + '.json'), request)
    leases.append(path)
    return path


save()
try:
    image = inspect('image', args.image)
    assert image['Id'] == args.image and image['Config']['Labels']['dev.goldenhoop.owner'] == args.image_owner
    assert image['Config']['Labels']['dev.goldenhoop.source'] == args.source_commit
    assert image['Config']['Labels']['dev.goldenhoop.image-builder'] == 'offline-ext4-v1'
    report['fixture_resources'].append(dict(kind='container', name=inventory_container, status='create_started')); save()
    docker('create', '--interactive', '--name', inventory_container, '--label', 'dev.goldenhoop.owner=' + owner,
        '--label', 'dev.goldenhoop.task=m4-native-volume-fixture', '--runtime', 'runsc', '--network', 'none', '--read-only',
        '--cap-drop', 'ALL', '--security-opt', 'no-new-privileges', '--memory', '512m', '--memory-swap', '512m',
        '--pids-limit', '64', '--cpu-period', '100000', '--cpu-quota', '100000', '--entrypoint', '/bin/sh', args.image,
        '-c', 'read release; test "$release" = go; exec /usr/local/bin/goldenhoop-image-builder volume-inventory')
    inventory_client = subprocess.Popen(['docker', 'start', '--attach', '--interactive', inventory_container],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    wait_until(lambda: inspect('container', inventory_container)['State']['Running'], inventory_client, 30)
    actual = inspect('container', inventory_container)
    inventory_host = host_observe(actual['Id'], actual['State']['Pid'])
    stdout, stderr = inventory_client.communicate(input=b'go\n', timeout=30)
    assert inventory_client.returncode == 0, (stdout, stderr)
    inventory = json.loads(stdout)
    actual = inspect('container', inventory_container)
    assert actual['Image'] == args.image and actual['State']['Pid'] == 0 and actual['State']['ExitCode'] == 0
    docker('rm', inventory_container)
    end = time.monotonic() + 15
    while not host_absent(inventory_host):
        assert time.monotonic() < end; time.sleep(.03)
    assert inspect('container', inventory_container) is None
    report['fixture_resources'][0].update(status='confirmed_absent', host_observation=inventory_host,
        original_process_and_cgroup_absent=True)
    policy = dict(profile='local-firecracker', max_volumes=2, max_bytes=8 * 1024**2, builder_image=args.image,
        inventory=inventory, runtime='runsc', allow_runc_development=False)
    write(policy_path, policy)
    proxy.BACKEND_SOCKET = '/var/run/docker.sock'; proxy.STATE = proxy.State()
    server = proxy.Server(str(directory / 'docker.sock'), proxy.Handler)
    server_thread = threading.Thread(target=server.serve_forever, daemon=True); server_thread.start()
    environment['DOCKER_HOST'] = 'unix://' + str(directory / 'docker.sock')
    call('initialize')

    first = volume('first'); ready = call('provision', first['request_path'])
    reference = ready['reference']; initial = observe_file(first, reference); require_formatter_absent(first)
    assert journal(first)['manifest']['disk']['sha256'] == initial['sha256']
    before = proxy.STATE.snapshot(); repeated = call('provision', first['request_path'])
    assert repeated['reference'] == reference; no_mutation_since(before)
    case('actual_runsc_format_publishes_original_native_inode_after_physical_formatter_collection',
        dict(ready=ready, file=initial, exact_retry=repeated))

    # Exercise mutable raw backing identity without claiming a guest write or
    # mounting/repairing the filesystem on this host.
    with backing(first).open('r+b') as file:
        file.seek(-4096, os.SEEK_END); file.write(b'fixture mutable backing data'); file.flush(); os.fsync(file.fileno())
    changed = observe_file(first, reference); assert changed['sha256'] != initial['sha256'] and changed['inode'] == initial['inode']
    before = proxy.STATE.snapshot(); reopened = call('observe-ready', first['request_path']); no_mutation_since(before)
    assert reopened['reference'] == reference
    case('new_provider_process_reopens_original_mutable_backing_without_reformat_or_initial_content_hash',
        dict(initial=initial, changed=changed, reopened=reopened))

    retired = copy.deepcopy(policy); retired['profile'] = 'retired-profile'; retired['inventory']['debugfs']['sha256'] = '0' * 64
    retired_path = write(directory / 'retired-policy.json', retired)
    before = proxy.STATE.snapshot(); old = call('observe-ready', first['request_path'], policy=retired_path); no_mutation_since(before)
    assert old['reference'] == reference
    case('existing_ready_backing_remains_observable_without_current_builder_or_retired_profile', old)

    second = volume('second'); second_ready = call('provision', second['request_path']); require_formatter_absent(second)
    exhausted = volume('exhausted'); before = proxy.STATE.snapshot()
    refused = call('provision', exhausted['request_path'], expected=2); no_mutation_since(before)
    assert not backing(exhausted).exists() and not (shard(exhausted) / ('volume-' + exhausted['request']['volume'] + '.lock')).exists()
    held = backing(second).open('rb'); held_files.append(held)
    removed = call('collect', second['request_path']); assert os.fstat(held.fileno()).st_nlink == 0 and not backing(second).exists()
    reused = call('provision', exhausted['request_path']); require_formatter_absent(exhausted)
    case('quota_is_retained_until_original_backing_unlink_then_reused_without_losing_history',
        dict(refused=refused, collected=removed, old_links=os.fstat(held.fileno()).st_nlink, reused=reused))

    if args.prepare_mounts:
        def named_fixture_mounts():
            prefix=str(directory)
            return [line for line in Path('/proc/thread-self/mountinfo').read_text().splitlines()
                    if line.split()[4] == prefix or line.split()[4].startswith(prefix + '/')]
        before_data=hashlib.sha256(backing(first).read_bytes()).hexdigest()
        assert not named_fixture_mounts()
        prepared_reader=lease('prepared-reader', first, reference, True)
        call('reserve-attachment', prepared_reader)
        process=subprocess.Popen(command('prepare-attachment', prepared_reader)+['--hold'],env=environment,
            stdout=subprocess.PIPE,stderr=subprocess.PIPE)
        processes.append(process)
        first_line=queue.Queue(maxsize=1)
        reader_thread=threading.Thread(target=lambda:first_line.put(process.stdout.readline()),daemon=True)
        reader_threads.append(reader_thread)
        reader_thread.start()
        line=first_line.get(timeout=120);reader_thread.join(timeout=5);assert not reader_thread.is_alive()
        prepared=json.loads(line)
        assert prepared['result']=='prepared' and prepared['pid']==process.pid and process.poll() is None,prepared
        observed=prepared['observation']
        assert observed['read_only'] and observed['no_suid'] and observed['no_device'] and observed['no_exec']
        assert observed['detached_mount_unique_id'] != observed['source_mount_unique_id']
        assert not observed['alias_dispatched'] and not observed['descriptor_exported'] and not named_fixture_mounts()
        blocked=call('close-attachment', prepared_reader, expected=2)
        assert 'busy' in blocked['error']
        death=kill_original(process)
        closed=call('close-attachment', prepared_reader)
        assert closed['status']['closed'] and not named_fixture_mounts()
        assert hashlib.sha256(backing(first).read_bytes()).hexdigest()==before_data
        case('original_read_only_detached_mount_holds_lease_and_SIGKILL_releases_without_named_exposure',
             dict(prepared=prepared,blocked_closure=blocked,death=death,closed=closed,named_fixture_mounts=[]))
        prepared_writer=lease('prepared-writer',first,reference)
        call('reserve-attachment',prepared_writer)
        prepared=call('prepare-attachment',prepared_writer)
        observed=prepared['observation']
        assert not observed['read_only'] and observed['no_suid'] and observed['no_device'] and observed['no_exec']
        assert not observed['alias_dispatched'] and not observed['descriptor_exported'] and not named_fixture_mounts()
        assert hashlib.sha256(backing(first).read_bytes()).hexdigest()==before_data
        closed=call('close-attachment',prepared_writer);assert closed['status']['closed']
        case('writable_detached_mount_checks_kernel_access_without_exporting_descriptor_or_changing_data',
             dict(prepared=prepared,closed=closed,named_fixture_mounts=[],data_sha256=before_data))

    writer = lease('writer', first, reference)
    early_lease = lease('closed-before-reservation', first, reference, True)
    call('close-attachment', early_lease)
    assert call('reserve-attachment', early_lease)['status']['closed']
    reserved = call('reserve-attachment', writer); assert not reserved['status']['dispatched'] and not reserved['guest_mount_observed']
    ro1 = lease('reader-one', first, reference, True); ro2 = lease('reader-two', first, reference, True)
    call('reserve-attachment', ro1, expected=2)
    call('close-attachment', writer); assert call('reserve-attachment', writer)['status']['closed']
    one = call('reserve-attachment', ro1); two = call('reserve-attachment', ro2)
    call('reserve-attachment', lease('second-writer', first, reference), expected=2)
    target = json.loads(ro1.read_bytes())['target']
    call('reserve-attachment', lease('target-alias', first, reference, True, target, 'alias'), expected=2)
    conflict = lease('cross-volume', exhausted, reused['reference'], True, target)
    call('reserve-attachment', conflict, expected=2)
    closed_first = call('collect', first['request_path'], expected=2)
    assert backing(first).exists() and journal(first)['closed'] and journal(first)['reserved']
    call('reserve-attachment', lease('late-reader', first, reference, True), expected=2)
    call('observe-ready', first['request_path'], expected=2)
    for path in (ro1, ro2):
        call('close-attachment', path)
    held = backing(first).open('rb'); held_files.append(held)
    collected = call('collect', first['request_path']); assert os.fstat(held.fileno()).st_nlink == 0
    case('durable_undispatched_writer_reader_and_alias_exclusion_block_collection_until_explicit_closure',
        dict(writer=reserved, readers=[one, two], blocked_collection=closed_first, collected=collected))

    before = proxy.STATE.snapshot(); repeated_collection = call('collect', first['request_path'])
    call('provision', first['request_path'], expected=2); no_mutation_since(before)
    foreign = backing(first)
    with foreign.open('xb') as file:
        file.write(b'owned fixture foreign reappearance')
    foreign.chmod(0o600); foreign_inode = foreign.stat().st_ino
    call('collect', first['request_path'], expected=2)
    assert foreign.stat().st_ino == foreign_inode and foreign.read_bytes() == b'owned fixture foreign reappearance'
    foreign.unlink()  # Only this separately tracked fixture-created replacement.
    call('collect', first['request_path'])
    case('collected_tombstone_refuses_reformat_and_preserves_reappeared_foreign_backing', repeated_collection)

    early = volume('early-closed'); before = proxy.STATE.snapshot(); early_result = call('collect', early['request_path'])
    call('provision', early['request_path'], expected=2); no_mutation_since(before)
    assert not backing(early).exists()
    case('collection_before_creation_permanently_closes_the_original_request_without_formatter_effects', early_result)
    call('collect', exhausted['request_path'])

    late = volume('late-create'); proxy.STATE.arm({'mode': 'create_after'})
    process = subprocess.Popen(command('provision', late['request_path']), env=environment, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    processes.append(process); late['producer_pid'] = process.pid; save()
    wait_until(lambda: (proxy.STATE.snapshot()['fault'] or {}).get('hit', False), process)
    boundary = proxy.STATE.snapshot()['fault']; original = journal(late)
    assert boundary['backend_completed'] and boundary['status'] == 201
    assert original['producer']['process']['pid'] == process.pid
    assert original['formatter']['pending'] == 'create_seeder' and original['formatter']['seeder_id'] is None
    created = inspect('container', boundary['container_id']); original_labels(created, late, 'seeder')
    original_inode = backing(late).stat().st_ino
    death = kill_original(process); proxy.STATE.release()
    end = time.monotonic() + 30
    while any(not v.get('handler_finished') for v in proxy.STATE.snapshot()['requests']):
        assert time.monotonic() < end; time.sleep(.03)
    before = proxy.STATE.snapshot(); recovered = call('reconcile', late['request_path']); later = no_mutation_since(before)
    require_formatter_absent(late)
    assert journal(late)['formatter']['seeder_id'] == boundary['container_id']
    assert recovered['status']['phase'] == 'failed' and recovered['status']['reserved']
    assert backing(late).stat().st_ino == original_inode
    before = proxy.STATE.snapshot(); call('provision', late['request_path'], expected=2); no_mutation_since(before)
    result = call('collect', late['request_path']); assert not backing(late).exists()
    case('SIGKILL_original_native_producer_lost_real_create_ACK_recovers_original_formatter_and_backing_without_replay',
        dict(boundary=boundary, original=original, death=death, recovered=recovered, requests=later, collected=result))

    changed = volume('changed-inode'); result = call('provision', changed['request_path']); require_formatter_absent(changed)
    path = backing(changed); saved = path.with_suffix('.fixture-original')
    path.rename(saved); shutil.copyfile(saved, path); path.chmod(0o660); os.chown(path, 0, 10000)
    foreign_inode = path.stat().st_ino
    assert foreign_inode != saved.stat().st_ino and hashlib.sha256(path.read_bytes()).digest() == hashlib.sha256(saved.read_bytes()).digest()
    before = proxy.STATE.snapshot(); refused = call('observe-ready', changed['request_path'], expected=2)
    call('collect', changed['request_path'], expected=2); no_mutation_since(before)
    assert path.stat().st_ino == foreign_inode and journal(changed)['reserved']
    path.unlink(); saved.rename(path); call('collect', changed['request_path'])
    case('same_bytes_different_inode_is_preserved_and_keeps_original_capacity_reserved', refused)

    bad = volume('changed-tools'); invalid_policy = copy.deepcopy(policy); invalid_policy['inventory']['debugfs']['sha256'] = '0' * 64
    bad_path = write(directory / 'changed-tools-policy.json', invalid_policy)
    refused = call('provision', bad['request_path'], expected=2, policy=bad_path); require_formatter_absent(bad)
    assert journal(bad)['reserved'] and journal(bad)['reference'] is None and backing(bad).stat().st_size == 0
    call('collect', bad['request_path'])
    case('changed_tool_inventory_never_publishes_native_ready_and_retains_capacity_until_collection', refused)
    report['result'] = 'passed'
except BaseException as error:
    report.update(result='failed', error=str(error), traceback=traceback.format_exc())
finally:
    errors = []
    if inventory_client is not None:
        try:
            if inventory_client.poll() is None:
                inventory_client.kill()
            inventory_client.communicate(timeout=15)
        except BaseException as error:
            errors.append('inventory client: ' + str(error))
    for process in processes:
        try:
            if process.poll() is None:
                kill_original(process)
            else:
                process.communicate(timeout=10)
        except BaseException as error:
            errors.append('producer: ' + str(error))
    for reader_thread in reader_threads:
        reader_thread.join(timeout=5)
        if reader_thread.is_alive():
            errors.append('original preparation stdout reader still alive')
    try:
        fault = proxy.STATE.snapshot()['fault']
        if fault and not fault['released']:
            proxy.STATE.release()
        if server is not None:
            server.shutdown(); server.server_close(); server_thread.join(timeout=5)
            assert not server_thread.is_alive()
        end = time.monotonic() + 30
        while any(not v.get('handler_finished') for v in proxy.STATE.snapshot()['requests']):
            assert time.monotonic() < end; time.sleep(.03)
        report['proxy'] = proxy.STATE.snapshot()
    except BaseException as error:
        errors.append('original proxy requests: ' + str(error))
    environment.pop('DOCKER_HOST', None)
    for path in leases:
        try:
            outcome = subprocess.run(command('close-attachment', path), env=environment, capture_output=True, timeout=90)
            assert outcome.returncode == 0, outcome.stderr
        except BaseException as error:
            errors.append('fixture lease closure: ' + str(error))
    for item in report['volumes']:
        try:
            for part in ('seeder', 'formatter'):
                actual = inspect('container', resource(item, part))
                if actual is not None:
                    original_labels(actual, item, part); docker('rm', '--force', actual['Id'])
                assert inspect('container', resource(item, part)) is None
            for part in ('input', 'output'):
                actual = inspect('volume', resource(item, part))
                if actual is not None:
                    original_labels(actual, item, part); docker('volume', 'rm', resource(item, part))
                assert inspect('volume', resource(item, part)) is None
            record_path = shard(item) / ('volume-' + item['request']['volume'] + '.json')
            if record_path.exists():
                observed = journal(item)
                if observed['formatter'] is not None and observed['formatter']['host'] is not None:
                    assert host_absent(observed['formatter']['host'])
                # This is the original product collector after physical fixture
                # response settlement, never a product record edit.
                outcome = subprocess.run(command('collect', item['request_path']), env=environment, capture_output=True, timeout=90)
                item['final_product_collection'] = dict(exit_code=outcome.returncode, stdout=outcome.stdout.decode(errors='replace'), stderr=outcome.stderr.decode(errors='replace'))
                item['final_journal'] = journal(item)
                if report['result'] == 'passed':
                    assert outcome.returncode == 0, outcome.stderr
                    assert item['final_journal']['phase'] == 'collected' and not item['final_journal']['reserved']
                    assert not backing(item).exists()
            item['fixture_provider_resources_absent'] = True
        except BaseException as error:
            errors.append(item['label'] + ': ' + str(error))
    try:
        actual = inspect('container', inventory_container)
        if actual:
            assert actual['Config']['Labels']['dev.goldenhoop.owner'] == owner
            assert actual['Config']['Labels']['dev.goldenhoop.task'] == 'm4-native-volume-fixture'
            docker('rm', '--force', actual['Id'])
        assert inspect('container', inventory_container) is None
        if inventory_host is not None:
            assert host_absent(inventory_host)
        report['fixture_resources'][0]['status'] = 'confirmed_absent'
        assert not docker('ps', '-aq', '--filter', 'label=dev.goldenhoop.installation=' + owner).stdout.strip()
        assert not docker('volume', 'ls', '-q', '--filter', 'label=dev.goldenhoop.installation=' + owner).stdout.strip()
        assert not docker('ps', '-aq', '--filter', 'label=dev.goldenhoop.owner=' + owner).stdout.strip()
    except BaseException as error:
        errors.append('fixture inventory/provider absence: ' + str(error))
    for file in held_files:
        try:
            file.close()
        except BaseException as error:
            errors.append('fixture held file: ' + str(error))
    try:
        assert directory.is_dir() and (directory.stat().st_dev, directory.stat().st_ino) == directory_identity
        assert json.loads((directory / 'owner.json').read_bytes()) == {'owner': owner, 'source': args.source_commit}
        assert directory.parent == Path('/var/lib') and directory.name == 'goldenhoop-native-volume-' + uuid.UUID(owner).hex
        # The directory was created by this fixture and holds only its private
        # provider, requests and replacements. Required product evidence is saved
        # above; a failed product collection remains failed in that evidence.
        if not errors:
            shutil.rmtree(directory); assert not directory.exists()
    except BaseException as error:
        errors.append('original private fixture directory: ' + str(error))
    report.update(cleanup_errors=errors, cleanup='complete' if not errors else 'unconfirmed',
        fixture_directory_absent=not directory.exists(), completed_at=datetime.datetime.now(datetime.timezone.utc).isoformat())
    if errors:
        report['result'] = 'failed'
    save()
if report['result'] != 'passed':
    raise SystemExit(report.get('error', '') + '\n' + '\n'.join(report['cleanup_errors']))
print(json.dumps({'result': 'passed', 'groups': len(report['cases']), 'cleanup': report['cleanup']}))
