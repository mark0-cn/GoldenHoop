"""Actual same-UID commands with separately owned guest cgroups and recovery."""
import json
from pathlib import Path
import time
import traceback
import uuid

from goldenhoop import ApiError, Command


HEADER = '''import json, os, subprocess, time
from pathlib import Path
PARENT = Path('/sys/fs/cgroup/goldenhoop/workloads')
def process(pid):
    try:
        fields = Path('/proc', str(pid), 'stat').read_text().rsplit(')', 1)[1].split()
        return {'pid': pid, 'start_ticks': int(fields[19]), 'state': fields[0]}
    except (FileNotFoundError, ProcessLookupError):
        return None
def metadata():
    lines = Path('/proc/self/cgroup').read_text().splitlines()
    assert len(lines) == 1 and lines[0].startswith('0::/goldenhoop/workloads/task-'), lines
    group = Path('/sys/fs/cgroup' + lines[0].split('::', 1)[1])
    item = group.stat()
    assert item.st_uid == 0 and item.st_mode & 0o022 == 0
    assert os.getuid() == 1000 and os.getgid() == 1000
    return dict(process(os.getpid()), uid=os.getuid(), ppid=os.getppid(),
        group=str(group), device=item.st_dev, inode=item.st_ino,
        boot_id=Path('/proc/sys/kernel/random/boot_id').read_text().strip())
def save(name, value):
    temporary = name + '.part'
    descriptor = os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(descriptor, 'w') as output:
        json.dump(value, output)
    assert not Path(name).exists()
    os.rename(temporary, name)
def original_present(item):
    current = process(item['pid'])
    return current is not None and current['start_ticks'] == item['start_ticks']
'''


class Tasks:
    def __init__(self, client, sid, report, manager, start, stop, record, worker_log):
        self.client, self.sid, self.report = client, sid, report
        self.manager, self.start, self.stop, self.record = manager, start, stop, record
        self.worker_log = worker_log
        self.jobs = []
        self.observed = report['observations']['guest_task_ownership'] = {}

    def case(self, name):
        self.report['cases'].append(name)
        print(json.dumps({'guest_task_case_passed': name}), flush=True)

    def snapshot_dispatch(self, trace, offset):
        try:
            with self.worker_log.open('rb') as log:
                log.seek(offset)
                data = log.read(65537)
        except OSError as error:
            trace['worker_log_error'] = type(error).__name__
            return
        trace['worker_log_truncated'] = len(data) > 65536
        phases = trace['worker_phases'] = {}
        for line in data[:65536].splitlines():
            try:
                event = json.loads(line)
            except ValueError:
                continue
            if (not isinstance(event, dict) or event.get('event') != 'execution_dispatch'
                    or event.get('sandbox_id') != self.sid or event.get('execution_id') != trace['execution_id']):
                continue
            phase = event.get('phase')
            if phase not in ('worker_selected', 'start_requested', 'guest_start_acknowledged', 'running_persisted'):
                continue
            timestamp = event.get('timestamp')
            if not isinstance(timestamp, str):
                continue
            sample = phases.setdefault(phase, dict(first=timestamp, count=0))
            sample.update(last=timestamp, count=sample['count'] + 1)

    def submit(self, program, seconds=20, key=None):
        command = Command(['python3', '-c', program], timeout_seconds=seconds, max_output_bytes=4096)
        key = key or str(uuid.uuid4())
        value = self.client.start(self.sid, command, key)
        self.jobs.append(value['id'])
        return dict(id=value['id'], command=command, key=key, timeout_seconds=seconds)

    def read_json(self, path, job=None):
        until = time.monotonic() + 20
        while True:
            if job:
                current = self.client.execution(job['id'])
                states = job['trace']['api_observations']
                elapsed = round((time.monotonic() - job['submitted']) * 1000)
                if not states or states[-1]['state'] != current['state']:
                    states.append(dict(state=current['state'], started_at=current['started_at'],
                        first_ms=elapsed))
                states[-1]['last_ms'] = elapsed
                assert current['state'] in ['pending', 'running'], (path, job['timeout_seconds'], current)
                if current['state'] == 'pending':
                    # A guest file read takes the worker's sandbox lock.
                    # Wait for public confirmation before polling the marker.
                    assert time.monotonic() < until, (path, current)
                    time.sleep(.05)
                    continue
            try:
                return json.loads(self.client.read_file(self.sid, path))
            except ApiError as error:
                assert error.code == 'not_found', error
            assert time.monotonic() < until, path
            time.sleep(.03)

    def run_json(self, body):
        output = 'task-result-' + uuid.uuid4().hex
        job = self.submit(HEADER + '\n' + body + '\nsave(' + repr(output) + ', result)')
        finished = self.client.wait_execution(job['id'], timeout=25)
        assert finished['state'] == 'succeeded' and finished['exit_code'] == 0 and finished['cleanup'] == 'complete', finished
        return self.read_json(output)

    def long_task(self, role, seconds=180):
        nonce = uuid.uuid4().hex
        root_path, child_path, release = [f'task-{nonce}-{suffix}' for suffix in ['root', 'child', 'release']]
        child = HEADER + f"\nsave({child_path!r}, metadata())\nwhile True: time.sleep(.03)\n"
        program = HEADER + f'''
child = subprocess.Popen(['python3', '-c', {child!r}], start_new_session=True,
    stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
while not Path({child_path!r}).exists():
    assert child.poll() is None
    time.sleep(.01)
save({root_path!r}, metadata())
while not Path({release!r}).exists(): time.sleep(.03)
print({nonce!r}, end='')
'''
        # Read only events emitted during this attempt, before cancellation in exercise().
        offset = self.worker_log.stat().st_size
        submitted = time.monotonic()
        job = self.submit(program, seconds=seconds)
        trace = dict(role=role, sandbox_id=self.sid, execution_id=job['id'], api_observations=[])
        job.update(submitted=submitted, trace=trace)
        self.observed.setdefault('dispatch_observations', []).append(trace)
        try:
            root = self.read_json(root_path, job)
            trace['root_marker_ms'] = round((time.monotonic() - submitted) * 1000)
            descendant = self.read_json(child_path, job)
            trace['child_marker_ms'] = round((time.monotonic() - submitted) * 1000)
        finally:
            trace['elapsed_ms'] = round((time.monotonic() - submitted) * 1000)
            self.snapshot_dispatch(trace, offset)
            if 'child_marker_ms' not in trace:
                print(json.dumps({'guest_task_dispatch_at_failure': trace}), flush=True)
        assert root['group'] == descendant['group']
        assert Path(root['group']).name == 'task-' + job['id'].replace('-', '')
        assert root['uid'] == descendant['uid'] == 1000
        value = dict(role=role, id=job['id'], command=job['command'], key=job['key'],
            timeout_seconds=job['timeout_seconds'],
            root=root, descendant=descendant, root_path=root_path, child_path=child_path, release=release)
        # The report contains immutable command metadata and actual identities,
        # not a Command object or any control/transport token.
        self.observed.setdefault('original_tasks', []).append({k: v for k, v in value.items() if k != 'command'})
        return value

    def inspect(self, live, gone=()):
        live = [{k: value[k] for k in ['id', 'root', 'descendant']} for value in live]
        gone = [{k: value[k] for k in ['id', 'root', 'descendant']} for value in gone]
        return self.run_json(f'''
live, gone = {live!r}, {gone!r}
result = dict(observer=metadata(), live=[], gone=[], groups=sorted(p.name for p in PARENT.iterdir() if p.is_dir()))
for task in live:
    assert result['observer']['boot_id'] == task['root']['boot_id']
    assert result['observer']['ppid'] == task['root']['ppid']
    for name in ['root', 'descendant']:
        assert original_present(task[name]), task
        item = Path(task[name]['group']).stat()
        assert (item.st_dev, item.st_ino) == (task[name]['device'], task[name]['inode'])
    result['live'].append(task)
for task in gone:
    assert not Path(task['root']['group']).exists(), task
    assert not original_present(task['root']) and not original_present(task['descendant']), task
    result['gone'].append(task)
''')

    def exercise(self):
        error = None
        try:
            long = self.long_task('independent-resident')
            protection = self.run_json(f'''
item = metadata()
assert Path({long['root_path']!r}).stat().st_mode & 0o777 == 0o600
assert json.loads(Path({long['root_path']!r}).read_text()) == {long['root']!r}
denied = []
for path in [Path(item['group'])/'cgroup.procs', PARENT/'cgroup.procs',
        Path(item['group'])/'cgroup.kill', Path(item['group'])/'cgroup.freeze']:
    try:
        descriptor = os.open(path, os.O_WRONLY | os.O_CLOEXEC)
    except PermissionError:
        denied.append(str(path))
    else:
        os.close(descriptor)
        raise AssertionError('workload acquired task migration or collection authority')
links = []
for name in os.listdir('/proc/self/fd'):
    try: value = os.readlink('/proc/self/fd/' + name)
    except FileNotFoundError: continue
    assert not value.startswith('/sys/fs/cgroup'), value
    links.append(value)
result = dict(metadata=item, denied=denied, descriptors=links,
    aggregate_pids_max=int(Path('/sys/fs/cgroup/goldenhoop/pids.max').read_text()))
''')
            assert protection['aggregate_pids_max'] == self.client.sandbox(self.sid)['resources']['pids']
            self.observed['protection'] = protection
            self.case('root_owned_task_membership_precedes_UID1000_exec_with_CLOEXEC_no_migration_authority_and_shared_0600_file_access')

            cancelled = self.long_task('cancelled-independent')
            self.observed['simultaneously_live'] = self.inspect([long, cancelled])
            self.client.cancel(cancelled['id'])
            value = self.client.wait_execution(cancelled['id'], timeout=25)
            assert value['state'] == 'cancelled' and value['cleanup'] == 'complete', value
            # Budget both guest process startups and the original identity
            # readback over the worker before expecting the command deadline.
            timed = self.long_task('timed-out-independent', seconds=12)
            timed_result = self.client.wait_execution(timed['id'], timeout=25)
            assert timed_result['state'] == 'timed_out' and timed_result['cleanup'] == 'complete', timed_result
            self.observed['cancel_and_timeout'] = dict(cancelled=value, timed_out=timed_result,
                observation=self.inspect([long], [cancelled, timed]))
            self.case('one_long_same_UID_task_survives_concurrent_command_exit_timeout_and_scoped_setsid_descendant_cancellation')

            self.client.wait_operation(self.client.pause(self.sid, str(uuid.uuid4()))['id'], timeout=45)
            assert self.client.sandbox(self.sid)['state'] == 'paused'
            self.client.wait_operation(self.client.resume(self.sid, str(uuid.uuid4()))['id'], timeout=45)
            original = self.record(self.sid)
            self.stop('worker', kill=True)
            death = self.manager.hard_kill()
            self.manager.start()
            self.start('worker')
            recovered = self.record(self.sid)
            for name in ['owner', 'process', 'supervisor', 'resources']:
                assert recovered.get(name) == original.get(name), name
            physical = self.manager.observe(recovered)
            assert all(physical['paths'].values())
            assert all(value['present'] and value['identity_start_matches'] for value in physical['processes'].values())
            assert physical['processes']['process']['parent_pid'] == recovered['supervisor']['pid']
            retry = self.client.start(self.sid, long['command'], long['key'])
            assert retry['id'] == long['id'] and self.client.execution(long['id'])['state'] == 'running'
            self.observed['pause_and_manager_recovery'] = dict(death=death, owner=self.manager.owner,
                original=original, recovered=recovered, physical=physical, task_observation=self.inspect([long], [cancelled, timed]))
            self.case('original_task_group_and_guest_processes_survive_pause_worker_and_manager_SIGKILL_without_execution_replay')

            self.client.write_file(self.sid, long['release'], b'release')
            completed = self.client.wait_execution(long['id'], timeout=25)
            assert completed['state'] == 'succeeded' and completed['exit_code'] == 0 and completed['cleanup'] == 'complete', completed
            final = self.inspect([], [long, cancelled, timed])
            assert final['groups'] == [Path(final['observer']['group']).name], final
            self.observed['original_task_collection'] = dict(completed=completed, final=final)
            self.case('every_original_task_group_and_root_and_setsid_descendant_PID_start_identity_has_positive_collection')
        except Exception as failure:
            error = failure
            self.observed.update(error=str(failure), traceback=traceback.format_exc())
            raise
        finally:
            errors, receipts = [], []
            for identity in self.jobs:
                try:
                    current = self.client.execution(identity)
                    if current['state'] in ['pending', 'running']:
                        self.client.cancel(identity)
                    current = self.client.wait_execution(identity, timeout=25)
                    assert current['cleanup'] == 'complete', current
                    receipts.append(current)
                except Exception as failure:
                    errors.append(dict(execution=identity, error=str(failure)))
            self.observed['execution_collection'] = dict(result='unknown' if errors else 'complete', errors=errors,
                original_executions=self.jobs, receipts=receipts)
            if errors and error is None:
                raise AssertionError('original task execution collection remains unconfirmed')


def exercise(client, sid, report, manager, start, stop, record, worker_log):
    Tasks(client, sid, report, manager, start, stop, record, worker_log).exercise()
