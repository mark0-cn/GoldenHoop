"""Actual public startup lifecycle and captured-RAM continuation on jailed KVM."""
from contextlib import closing
import copy
import datetime
import json
import os
from pathlib import Path
import signal
import sqlite3
import subprocess
import time
import traceback
import uuid

import httpx
from goldenhoop import AllocateTemplateVersion, Client, Command, CreateTemplate
from firecracker_guest_contract import digest, run
from firecracker_image_placement_contract import Contract as Images
from firecracker_manager_fixture import Manager
from firecracker_memory_prepared_contract import Contract as Memory
from firecracker_rootfs_prepared_contract import Contract as Rootfs
from firecracker_rootfs_producer_contract import policy
from firecracker_rootfs_public_contract import collect as collect_rootfs
from firecracker_template_allocation_contract import Contract as Allocation, absent
from firecracker_template_catalog_contract import Contract as Catalog


RESIDENT = ("import os,time,sys\nfrom pathlib import Path\n"
    "token=os.urandom(32).hex()\n"
    "with Path('/workspace/memory-once').open('a') as f:f.write('once');f.flush();os.fsync(f.fileno())\n"
    "print(token,flush=True)\np=Path('/workspace/memory-counter');q=p.with_suffix('.next');n=0\n"
    "while not Path('/workspace/memory-release').exists():\n"
    " n+=1\n with q.open('w') as f:f.write(str(n));f.flush();os.fsync(f.fileno())\n"
    " os.replace(q,p);time.sleep(.05)\n"
    "print('resumed:'+token,flush=True)\n"
    "if Path('/workspace/memory-fail').exists():sys.exit(17)\nprint('done',flush=True)\n")


def continued_execution(restoration, source, target, execution_id):
    """Select the original retained task through SnapshotRestored's public map."""
    assert restoration['sandbox']['id'] == target, restoration
    matches = [binding for binding in restoration['executions'] if binding['source_execution_id'] == source]
    assert len(matches) == 1, restoration
    execution = matches[0]['execution']
    assert execution['id'] == execution_id and execution_id != source, execution
    assert execution['sandbox_id'] == target, execution
    return execution


class Contract(Rootfs):
    rows, remember, native_pin = Catalog.rows, Catalog.remember, Catalog.native_pin
    wait_version, closed = Catalog.wait_version, Catalog.closed
    output, running = Memory.output, Memory.running
    native_call, terminate = Memory.native_call, Memory.terminate
    memory_capture, memory_restore, memory_delete = Memory.memory_capture, Memory.memory_restore, Memory.memory_delete
    stop_original_vmm, resume_original_vmm = Allocation.stop_original_vmm, Allocation.resume_original_vmm

    def __init__(self, control, cli, native, images, *args):
        super().__init__(control, native, images, *args)
        self.cli, self.catalogs, self.versions, self.allocations = cli, [], {}, []
        self.stopped_vmm = None
        self.report['scope'] = ('Actual public immutable startup versions, independent allocation/tasks, '
            'finite/nonzero/cancel/timeout/paused expiry, unacknowledged original execution and worker/manager '
            'SIGKILL, image/source/content GC, and original startup RAM continuation. Volumes and combined M4-M6 remain unaccepted.')

    def case(self, name):
        self.report['cases'].append(name)
        print(json.dumps({'template_startup_case_passed': name}), flush=True)

    def startup_rows(self):
        with closing(sqlite3.connect(f'file:{self.database.as_posix()}?mode=ro', uri=True)) as connection:
            connection.row_factory = sqlite3.Row
            return [dict(row) for row in connection.execute('SELECT * FROM sandbox_startups ORDER BY target_id')]

    def publish_startup(self, name, program, timeout=60, ttl=600):
        defaults = copy.deepcopy(self.defaults)
        defaults['ttl_seconds'] = ttl
        request = dict(snapshot_id=self.snapshot['id'], definition=dict(defaults=defaults,
            startup=dict(argv=['python3', '-c', program], timeout_seconds=timeout, max_output_bytes=2048)),
            expected_current=self.current)
        value = self.client.publish_template_version(self.template, request, 'publish-' + name)
        version = self.remember(value)
        ready = self.wait_version(self.template, version['id'], 'ready')
        self.complete(value['operation'])
        assert ready['definition']['startup']['argv'] == request['definition']['startup']['argv']
        assert self.native_pin(version['id'])['phase'] == 'held'
        self.current = version['id']
        self.report['observations'].setdefault('startup_versions', {})[name] = ready
        return ready

    def allocate(self, name, version):
        key = 'startup-' + name
        reply = self.client.allocate_template_version(self.template, AllocateTemplateVersion(version['id']), key)
        sid, eid = reply['sandbox']['id'], reply['startup']['id']
        self.sandboxes.append(sid)
        assert reply['startup']['sandbox_id'] == sid and reply['version_id'] == version['id']
        result = dict(name=name, version=version['id'], key=key, id=sid, execution=eid, reply=reply)
        self.allocations.append(result)
        self.report['observations']['allocations'] = self.allocations
        return result

    def ready_allocation(self, target):
        try:
            self.complete(target['reply']['operation'])
        except Exception:
            # Preserve private host-side causes before cleanup changes desired
            # state. Public API errors deliberately redact these diagnostics.
            with closing(sqlite3.connect(f'file:{self.database.as_posix()}?mode=ro', uri=True)) as connection:
                connection.row_factory = sqlite3.Row
                rows = connection.execute('SELECT r.*,s.payload AS sandbox_payload FROM rootfs_snapshot_restorations r JOIN sandboxes s ON s.id=r.target_id WHERE r.target_id=?', (target['id'],)).fetchall()
                self.report['observations'].setdefault('failed_allocation_state', []).extend(dict(row) for row in rows)
            raise
        current = self.client.template_allocation(target['id'])
        assert current['sandbox']['state'] == 'running'
        assert current['startup']['id'] == target['execution']
        assert current['startup']['sandbox_id'] == target['id']
        assert current['startup']['state'] in ['running', 'succeeded']
        rows = [row for row in self.startup_rows() if row['target_id'] == target['id']]
        assert len(rows) == 1 and rows[0]['dispatched'] and rows[0]['acknowledged']
        assert rows[0]['execution_id'] == target['execution'] and rows[0]['version_id'] == target['version']
        target.update(ready=current, row=rows[0], record=self.record(target['id']))
        return current

    def collected(self, target, execution_state=None):
        until = time.monotonic() + 100
        while True:
            sandbox = self.client.sandbox(target['id'])
            execution = self.client.execution(target['execution'])
            if sandbox['state'] in ['failed', 'terminated'] and sandbox['cleanup'] == 'complete':
                break
            assert time.monotonic() < until, (sandbox, execution)
            time.sleep(.05)
        if execution_state:
            assert execution['state'] == execution_state and execution['cleanup'] == 'complete', execution
        record = self.record(target['id'])
        observation = self.manager.observe(record)
        assert record['phase'] == 'collected'
        absent(observation)
        target['collection'] = dict(sandbox=sandbox, execution=execution, record=record, observation=observation)
        retry = self.client.allocate_template_version(self.template, AllocateTemplateVersion(target['version']), target['key'])
        assert retry['sandbox']['id'] == target['id'] and retry['startup']['id'] == target['execution']
        assert retry['operation']['id'] == target['reply']['operation']['id']
        return execution

    def unacknowledged_original(self, target):
        # Freeze the original VMM after durable Start intent, allow the live
        # worker to pass dispatch guards/send RPC, then hold the real SQLite
        # writer lock before thaw. No INSERT/UPDATE/DELETE supplies test state.
        until = time.monotonic() + 100
        while True:
            row = next(row for row in self.startup_rows() if row['target_id'] == target['id'])
            if row['dispatched']:
                assert not row['acknowledged'], 'original unacknowledged window was not observed'
                break
            assert time.monotonic() < until, row
            time.sleep(.002)
        stopped = self.stop_original_vmm(target['id'])
        time.sleep(.2)
        connection = sqlite3.connect(self.database, timeout=2, isolation_level=None)
        connection.row_factory = sqlite3.Row
        try:
            connection.execute('BEGIN IMMEDIATE')
            before = dict(connection.execute('SELECT * FROM sandbox_startups WHERE target_id=?', (target['id'],)).fetchone())
            assert before['dispatched'] and not before['acknowledged']
            self.resume_original_vmm()
            handle = self.handle(target['id'])
            assert handle['sandbox_id'] == target['id'], handle
            actual = self.call(dict(operation='rpc', handle=handle,
                request=dict(method='inspect', id=target['execution'])))
            target['unacknowledged_attempt'] = dict(runtime_handle=handle, before=before, actual_reply=actual)
            assert actual['status'] == 'success' and actual['data']['kind'] == 'execution', actual
            execution = actual['data']['value']
            # This is the raw guest reply. The agent has no host sandbox UUID;
            # Worker::normalize binds that public identity after recovery.
            assert execution['id'] == target['execution'], execution
            assert execution['sandbox_id'] == str(uuid.UUID(int=0)), execution
            assert execution['state'] == 'running' and execution['started_at'], execution
            worker = self.processes['worker']
            self.stop('worker', hard=True)
            assert worker.returncode == -signal.SIGKILL
            after = dict(connection.execute('SELECT * FROM sandbox_startups WHERE target_id=?', (target['id'],)).fetchone())
            assert after == before and not Path('/proc', str(worker.pid)).exists()
            target['unacknowledged_effect'] = dict(stopped_vmm=stopped, before=before, after=after,
                runtime_handle=handle, actual_execution=execution, worker_pid=worker.pid, worker_exit=worker.returncode,
                worker_process_absent=True, injected_SQL_writes=0)
        finally:
            connection.rollback(); connection.close()
            self.resume_original_vmm()
        original = self.record(target['id'])
        self.start('worker')
        current = self.ready_allocation(target)
        assert current['startup']['started_at'] == execution['started_at']
        for field in ['owner', 'process', 'supervisor']:
            assert self.record(target['id'])[field] == original[field]
        assert self.client.read_file(target['id'], 'memory-once') == b'once'
        self.case('worker_SIGKILL_after_actual_Start_before_durable_ack_recovers_original_execution_and_one_side_effect')

    def exercise(self):
        ready = self.start('api'); self.endpoint = 'http://' + ready['address']
        self.client = Client(self.endpoint, self.token)
        self.staging.mkdir(mode=0o700)
        run(['mount', '-t', 'tmpfs', '-o', 'size=512m,mode=0700,nr_inodes=128', 'goldenhoop-' + self.owner, str(self.staging)])
        mounts = [line.split() for line in Path('/proc/self/mountinfo').read_text().splitlines() if line.split()[4] == str(self.staging)]
        assert len(mounts) == 1
        self.mount_id, self.initial_free = mounts[0][0], os.statvfs(self.staging).f_bfree
        preparation = self.prepare(self.source_image('A'))
        info, image = self.info(preparation)
        cfg = self.cfg = dict(installation_id=ready['installation_id'], data_root=str(self.native_root), artifacts=self.boot,
            supervisor=dict(path=str(self.native), sha256=digest(self.native), size=self.native.stat().st_size),
            image='sha256:' + self.boot['rootfs']['sha256'],
            prepared_images=dict(inventory=self.inventory, max_disk_bytes=256*1024**2,
                disk_budget_bytes=max(2*self.boot['rootfs']['size'], 6*256*1024**2), staging_root=str(self.staging), staging_bytes=512*1024**2),
            checkpoints=dict(max_bytes=8*1024**3, max_checkpoints=4),
            rootfs=policy(self.builder, self.builder_owner, self.boot['rootfs']['size'], inspector_parent=True),
            max_resources=dict(cpu_millis=2000, memory_bytes=512*1024**2, pids=256),
            capacity=dict(cpu_millis=4000, memory_bytes=6*1024**3, max_vms=2), max_ttl_seconds=600)
        cfg['rootfs']['store']['max_captures'] = 8
        self.config.write_text(json.dumps(cfg), encoding='utf-8'); self.config.chmod(0o600)
        self.manager = Manager(self.native, self.config, cfg); self.manager.start(); self.start('worker')
        profiles = self.client.profiles()
        assert len(profiles) == 1 and profiles[0]['availability'] == 'available'
        assert set(profiles[0]['capabilities']) == {'commands', 'files', 'pause', 'network_isolation', 'artifacts',
            'memory_snapshot', 'rootfs_snapshot', 'template_startup'}, profiles
        proofs = {kind: [json.loads(p.read_bytes()) for p in (self.native_root/(kind + '-probes')).glob('*.json')]
            for kind in ['memory', 'rootfs']}
        assert all(len(values) == 1 and values[0]['checked'] and values[0]['collected'] for values in proofs.values())
        assert proofs['rootfs'][0]['format'] == 2 and proofs['rootfs'][0]['startup']['checked']
        assert proofs['rootfs'][0]['startup']['error'] is None
        self.source = self.create(image)
        self.check_guest(self.source, 'A')
        image_gc = self.image_call(['collect-image', '--id', preparation['id']])
        assert image_gc['phase'] == 'collected' and image_gc['provider_cleanup'] == 'complete'
        ref = preparation['disk']; prefix = self.blobs/'goldenhoop'/ref['installation_id']/'large'/ref['id']/ref['generation']
        assert not (prefix/'manifest').exists() and not list(prefix.glob('chunk-*'))
        self.snapshot = self.capture(self.source, info)
        self.defaults = self.spec(image)
        self.defaults['resources']['pids'] = 64
        self.defaults['required_capabilities'] += ['artifacts', 'rootfs_snapshot', 'memory_snapshot', 'template_startup']
        created = self.client.create_template(CreateTemplate('actual-startup'), 'startup-catalog')
        self.template = created['template']['id']; self.catalogs.append(self.template); self.current = None
        self.report['observations'].update(profiles=profiles, capability_probes=proofs, source=self.source,
            preparation=preparation, selected_image=info, image_gc=image_gc, image_chunks_absent=True,
            rootfs_policy=cfg['rootfs'], defaults=self.defaults, catalog=created)
        self.case('actual_configured_probes_and_prepared_capture_bind_public_startup_authority_after_original_image_GC')

        finite = self.allocate('finite', self.publish_startup('finite', "print('finite-startup',flush=True)"))
        self.ready_allocation(finite)
        done = self.client.wait_execution(finite['execution'], timeout=30)
        assert done['state'] == 'succeeded' and done['exit_code'] == 0 and done['cleanup'] == 'complete'
        assert self.output(finite['execution']) == b'finite-startup\n'
        self.check_guest(finite['id'], 'A'); self.terminate(finite['id'])
        self.case('finite_exit0_startup_is_observed_with_original_SSE_and_keeps_target_available_for_ordinary_work')

        failed = self.allocate('nonzero', self.publish_startup('nonzero', 'import sys;sys.exit(7)'))
        failure = self.collected(failed, 'failed'); assert failure['exit_code'] == 7
        timed = self.allocate('timeout', self.publish_startup('timeout', 'import time;time.sleep(30)', timeout=1))
        self.collected(timed, 'timed_out')
        self.case('nonzero_and_timeout_startup_preserve_terminal_execution_and_collect_only_their_original_targets')

        cancelled = self.allocate('cancel', self.publish_startup('cancel', RESIDENT, timeout=480))
        self.ready_allocation(cancelled); self.client.cancel(cancelled['execution'])
        self.collected(cancelled, 'cancelled')
        self.case('public_startup_cancellation_closes_ordinary_admission_and_physically_collects_the_original_VM')

        expiring = self.allocate('expiry', self.publish_startup('expiry', RESIDENT, timeout=480, ttl=45))
        self.ready_allocation(expiring)
        self.complete(self.client.pause(expiring['id'], 'pause-startup-expiry'))
        paused = self.record(expiring['id']); assert paused['phase'] == 'paused'
        self.stop('worker', hard=True); death = self.manager.hard_kill()
        until = datetime.datetime.fromisoformat(expiring['ready']['sandbox']['expires_at'].replace('Z', '+00:00'))
        deadline = time.monotonic() + max(0, (until - datetime.datetime.now(datetime.timezone.utc)).total_seconds()) + 15
        while True:
            observed = self.manager.observe(paused)
            if not any(observed['paths'].values()) and all(not p['present'] or p.get('identity_start_matches') is False for p in observed['processes'].values()):
                break
            assert time.monotonic() < deadline, observed
            time.sleep(.1)
        self.manager.start(); self.start('worker'); self.collected(expiring)
        self.report['observations']['paused_expiry'] = dict(death=death, record=paused, physical_absence_before_restart=observed)
        self.case('paused_startup_expires_at_original_absolute_deadline_with_worker_and_manager_dead_and_positive_collection')

        main = self.allocate('resident', self.publish_startup('resident', RESIDENT, timeout=480))
        self.unacknowledged_original(main)
        token = self.output(main['execution'], first_line=True).decode().strip()
        assert len(token) == 64 and len(bytes.fromhex(token)) == 32
        ordinary = self.client.run(main['id'], Command(['python3', '-c',
            "import os;from pathlib import Path;assert os.getuid()==1000;assert Path('/workspace/memory-once').read_bytes()==b'once';print('parallel-ordinary')"],
            timeout_seconds=20, max_output_bytes=256))
        assert ordinary.stdout == b'parallel-ordinary\n' and ordinary.execution['cleanup'] == 'complete'
        scoped = self.client.start(main['id'], Command(['python3', '-c',
            "import os,time\nif os.fork()==0:\n os.setsid();print('scoped-ready',flush=True);time.sleep(120)\nelse:time.sleep(120)"],
            timeout_seconds=150, max_output_bytes=256), 'ordinary-scoped-cancel')
        assert self.output(scoped['id'], first_line=True) == b'scoped-ready\n'
        self.client.cancel(scoped['id'])
        scoped_done = self.client.wait_execution(scoped['id'], timeout=30)
        assert scoped_done['state'] == 'cancelled' and scoped_done['cleanup'] == 'complete'
        assert self.running(main['execution'])['started_at'] == main['ready']['startup']['started_at']
        grants = []
        for permissions, sid, method in [(['read', 'execute'], self.source, 'GET'), (['read'], main['id'], 'POST')]:
            issued = self.client.issue_api_key(dict(permissions=permissions, resources=dict(sandboxes=[sid]),
                expires_at=(datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(minutes=10)).isoformat()))
            route = '/v1/executions/' + main['execution'] + ('/cancel' if method == 'POST' else '')
            response = httpx.request(method, self.endpoint + route, headers={'authorization': 'Bearer ' + issued['token']}, timeout=20)
            assert response.status_code == 403 and response.json()['code'] == 'forbidden'
            grants.append(dict(key=issued['key'], status=response.status_code, method=method))
        environment = dict(os.environ, GOLDENHOOP_ENDPOINT=self.endpoint, GOLDENHOOP_API_TOKEN=self.token)
        cli = subprocess.run([str(self.cli), 'templates', 'allocate', self.template, '--version', main['version'],
            '--idempotency-key', main['key']], env=environment, capture_output=True, timeout=45)
        assert cli.returncode == 0, cli.stderr.decode(errors='replace')
        cli_value = json.loads(cli.stdout)
        assert cli_value['sandbox']['id'] == main['id'] and cli_value['startup']['id'] == main['execution']
        self.report['observations']['parallel_and_auth'] = dict(ordinary=ordinary.execution,
            scoped_cancel=scoped_done, grants=grants, CLI_retry=cli_value)
        self.case('resident_survives_same_UID_ordinary_work_and_scoped_setsid_cancellation_with_original_SDK_CLI_SSE_and_target_authority')

        self.terminate(self.source)
        twin = self.allocate('resident-twin', self.report['observations']['startup_versions']['resident'])
        self.ready_allocation(twin)
        twin_token = self.output(twin['execution'], first_line=True).decode().strip()
        assert len(twin_token) == 64 and twin_token != token
        assert self.client.read_file(twin['id'], 'memory-once') == b'once'
        self.complete(self.client.retire_template(self.template, 'retire-startup-catalog'))
        for version in self.versions: self.closed(self.template, version)
        self.delete_content(self.snapshot, self.source)
        assert not list((self.native_root/'rootfs').glob('capture-*.disk'))
        assert self.client.read_file(main['id'], 'memory-once') == b'once'
        retry = self.client.allocate_template_version(self.template, AllocateTemplateVersion(main['version']), main['key'])
        assert retry['sandbox']['id'] == main['id'] and retry['startup']['id'] == main['execution']
        self.case('two_independent_residents_and_exact_retry_survive_all_six_version_pins_source_VM_and_original_capture_content_collection')

        original = {sid: self.record(sid) for sid in [main['id'], twin['id']]}
        inventory = sorted(p.name for p in (self.native_root/'records').glob('*.json'))
        self.stop('worker', hard=True); death = self.manager.hard_kill(); self.manager.start(); self.start('worker')
        assert self.client.profiles() == profiles and sorted(p.name for p in (self.native_root/'records').glob('*.json')) == inventory
        generations = []
        for sid, previous in original.items():
            current = self.record(sid)
            for field in ['owner', 'process', 'supervisor']:
                assert current[field] == previous[field]
            observation = self.manager.observe(current)
            assert all(observation['paths'].values()) and all(p['present'] and p['identity_start_matches'] for p in observation['processes'].values())
            generations.append(dict(before=previous, after=current, observation=observation))
        assert self.client.read_file(main['id'], 'memory-once') == b'once'
        assert self.running(main['execution'])['started_at'] == main['ready']['startup']['started_at']
        assert self.client.read_file(twin['id'], 'memory-once') == b'once'
        assert self.running(twin['execution'])['started_at'] == twin['ready']['startup']['started_at']
        self.report['observations']['full_capacity_recovery'] = dict(death=death, inventory=inventory, generations=generations)
        self.case('manager_and_worker_SIGKILL_at_full_capacity_preserve_both_original_startups_after_source_image_and_capture_GC')
        self.client.cancel(twin['execution']); self.collected(twin, 'cancelled')
        assert not list((self.native_root/'rootfs').glob('capture-*.disk'))

        ram = dict(source=main['id'], execution=self.running(main['execution']), token=token)
        captured = self.memory_capture(ram, info)
        restored = self.memory_restore(captured, self.defaults)
        continuation = self.client.snapshot_restoration(restored['id'])
        restored.setdefault('public_continuations', []).append(continuation)
        startup = continued_execution(continuation, main['execution'], restored['id'], restored['execution'])
        assert startup['state'] == 'running' and startup['started_at'] == ram['execution']['started_at'], startup
        row = next(row for row in self.startup_rows() if row['target_id'] == restored['id'])
        assert row['source_execution_id'] == main['execution'] and row['dispatched'] and row['acknowledged']
        assert self.client.read_file(restored['id'], 'memory-once') == b'once'
        self.report['observations']['startup_continuation'] = dict(restoration=continuation, row=row, capture=captured)
        self.case('captured_startup_RAM_continues_under_fresh_public_execution_with_original_agent_lineage_and_start_time_without_replay')
        previous = self.record(restored['id'])
        counter = int(self.client.read_file(restored['id'], 'memory-counter'))
        self.stop('worker', hard=True); death = self.manager.hard_kill(); self.manager.start(); self.start('worker')
        recovered = self.record(restored['id'])
        for field in ['owner', 'process', 'supervisor', 'restore']:
            assert recovered[field] == previous[field]
        continuation = self.client.snapshot_restoration(restored['id'])
        restored['public_continuations'].append(continuation)
        startup = continued_execution(continuation, main['execution'], restored['id'], restored['execution'])
        assert startup['state'] == 'running' and startup['started_at'] == ram['execution']['started_at'], startup
        until = time.monotonic() + 15
        while int(self.client.read_file(restored['id'], 'memory-counter')) <= counter:
            assert time.monotonic() < until
            time.sleep(.05)
        assert self.client.read_file(restored['id'], 'memory-once') == b'once'
        self.report['observations']['continued_recovery'] = dict(death=death, before=previous,
            after=recovered, restoration=continuation, counter_before=counter,
            observation=self.manager.observe(recovered))
        self.case('continued_startup_survives_manager_and_worker_SIGKILL_with_original_RAM_task_generation_cursor_and_one_side_effect')
        self.client.write_file(restored['id'], 'memory-fail', b'fail')
        self.client.write_file(restored['id'], 'memory-release', b'release')
        retained = dict(id=restored['id'], execution=restored['execution'])
        until = time.monotonic() + 100
        while True:
            sandbox = self.client.sandbox(retained['id'])
            done = self.client.execution(retained['execution'])
            if sandbox['cleanup'] == 'complete' and sandbox['state'] == 'failed': break
            assert time.monotonic() < until, (sandbox, done)
            time.sleep(.05)
        assert done['state'] == 'failed' and done['exit_code'] == 17 and done['cleanup'] == 'complete'
        assert self.output(retained['execution']) == ('resumed:' + token + '\n').encode()
        absent(self.manager.observe(self.record(retained['id'])))
        self.memory_delete(captured)
        self.report['observations']['continued_failure'] = dict(sandbox=sandbox, execution=done)
        self.case('post_continuation_startup_failure_keeps_terminal_result_and_collects_original_VM_before_backing_GC')
        self.report['result'] = 'passed'

    def cleanup(self):
        errors = []
        try: self.resume_original_vmm()
        except Exception as error: errors.append('original stopped VMM: ' + str(error))
        if self.manager:
            try:
                self.manager.ensure_collection_owner()
                worker = self.processes.get('worker')
                if self.catalogs:
                    if not worker or worker.poll() is not None: self.start('worker')
                    for template in self.catalogs:
                        self.complete(self.client.retire_template(template, 'final-startup-catalog-collection'))
                        for version in self.versions: self.closed(template, version)
                self.report['observations']['final_startup_rows'] = self.startup_rows()
                self.report['observations']['final_version_rows'] = self.rows()
            except Exception as error: errors.append('public catalog closure: ' + str(error))
            try:
                self.stop('worker')
                pins = [self.native_pin(version, 'rootfs_pin_close') for version in self.versions]
                assert all(pin['phase'] == 'closed' and not pin['content_verified'] for pin in pins)
                self.report['observations']['final_pins'] = pins
                error = self.manager.close(); assert not error, error
                self.report['observations']['rootfs_final_collection'] = collect_rootfs(self.cfg, self.manager, self.native, self.config, self.fixture)
                checkpoints = []
                for path in sorted((self.native_root/'checkpoints').glob('capture-*.json')):
                    identity = json.loads(path.read_bytes())['intent']['source']['capture']
                    config = self.fixture/('collect-startup-memory-' + str(uuid.UUID(identity)) + '.json')
                    config.write_text(json.dumps(dict(root=str(self.native_root/'checkpoints'), installation=self.cfg['installation_id'],
                        capture=identity, policy=self.cfg['checkpoints'])), encoding='utf-8'); config.chmod(0o400)
                    value = json.loads(run([str(self.native), 'checkpoint-collect', '--config', str(config)], timeout=60))
                    assert value['objects_absent'] and value['reserved_bytes'] == 0
                    checkpoints.append(value)
                self.report['observations']['checkpoints_after_final_collection'] = checkpoints
            except Exception as error: errors.append('native/reference/memory collection: ' + str(error))
        Images.cleanup(self)
        if errors:
            self.report.update(result='failed', cleanup='unknown'); self.report.setdefault('cleanup_errors', []).extend(errors)
        elif self.report['result'] == 'passed' and self.report['cleanup'] == 'complete':
            observed = self.report['observations']; collection = observed['rootfs_final_collection']
            assert collection['result'] == collection['content']['result'] == collection['references']['result'] == 'passed'
            assert len(self.allocations) == 7 and len(self.versions) == len(observed['final_pins']) == 6
            assert len(observed['final_startup_rows']) == 8
            assert all(row['phase'] == 'closed' and not row['source_reserved'] for row in observed['final_version_rows'])
            assert len(collection['references']['references']) == 8
            assert len(observed['checkpoints_after_final_collection']) == 2
            self.case('all_original_startup_generations_six_pins_eight_references_memory_and_disk_backings_and_provider_objects_have_positive_collection')


def suite(control, cli, native, images, boot, fixture, source_base, builder, builder_owner):
    contract = Contract(control, cli, native, images, boot, fixture, source_base, builder, builder_owner)
    try:
        contract.initialize(); contract.exercise()
    except Exception as error:
        contract.report.update(result='failed', error=str(error), traceback=traceback.format_exc())
    finally:
        try: contract.cleanup()
        except Exception as error:
            contract.report.update(result='failed', cleanup='unknown', cleanup_error=str(error), cleanup_traceback=traceback.format_exc())
    return contract.report
