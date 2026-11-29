"""Actual public allocation, lost copy replies and independent guest recovery."""
import asyncio
from contextlib import closing
import datetime
import hashlib
import json
import os
from pathlib import Path
import re
import signal
import sqlite3
import subprocess
import time
import traceback

from goldenhoop import AllocateTemplateVersion, ApiError, AsyncClient, Client, Command
from firecracker_guest_contract import digest
from firecracker_template_catalog_contract import Contract as Catalog


def absent(value):
    assert value['paths'] and not any(value['paths'].values()), value
    assert value['processes'] and all(not p['present'] or p.get('identity_start_matches') is False for p in value['processes'].values()), value


class Contract(Catalog):
    def __init__(self, *args):
        super().__init__(*args)
        self.allocation_requests, self.targets = [], {}
        self.stopped_vmm = None
        self.report['scope'] = ('Actual explicit-version REST/Python/Rust CLI allocation, original native holds, '
            'unacknowledged independent-copy retirement barriers, lost worker replies and full-capacity recovery '
            'after image/source VM/content GC. No startup, volumes or complete M4-M6 acceptance.')

    def allocation_rows(self):
        with closing(sqlite3.connect(f'file:{self.database.as_posix()}?mode=ro', uri=True)) as connection:
            connection.row_factory = sqlite3.Row
            return [dict(row) for row in connection.execute('SELECT a.*,r.request_payload,r.operation_id,r.dispatched,r.materialized,r.active,r.collected,r.runtime_handle,r.materialization FROM template_allocations a JOIN rootfs_snapshot_restorations r ON r.target_id=a.target_id ORDER BY a.target_id')]

    def remember_targets(self):
        rows = {row['target_id']: row for row in self.allocation_rows()}
        with closing(sqlite3.connect(f'file:{self.database.as_posix()}?mode=ro', uri=True)) as connection:
            for intent in self.allocation_requests:
                found = connection.execute('SELECT resource_id,fingerprint FROM idempotency WHERE scope=? AND client_key=?',
                    ('templates:' + intent['template'] + ':allocate', intent['key'])).fetchone()
                if found is None:
                    continue
                expected = hashlib.sha256(json.dumps([intent['template'], intent['version']], separators=(',', ':')).encode()).hexdigest()
                assert found[1] == expected
                row = rows[found[0]]
                request = json.loads(row['request_payload'])
                version = self.versions[intent['version']]
                fingerprint = hashlib.sha256(b'goldenhoop.runtime-rootfs-restoration.v1\0' + row['request_payload'].encode()).hexdigest()
                assert row['version_id'] == intent['version'] and row['version_sha256'] == version['request']['version_sha256']
                assert row['pin_request_sha256'] == version['fingerprint'] and row['request_sha256'] == fingerprint
                assert request['target']['id'] == row['target_id'] and request['restoration'] == row['operation_id']
                assert request['request'] == version['request']['defaults']
                for field in ['snapshot_id', 'source', 'manifest', 'reference']:
                    assert request[field] == version['request'][field], field
                original = self.targets.setdefault(row['target_id'], dict(intent=intent, request=request, fingerprint=fingerprint))
                assert original == dict(intent=intent, request=request, fingerprint=fingerprint)
                if row['target_id'] not in self.sandboxes:
                    self.sandboxes.append(row['target_id'])
        self.report['observations']['allocation_intents'] = self.targets
        return rows

    def wait_native_targets(self):
        until = time.monotonic() + 100
        while True:
            records = {}
            for target in self.targets:
                path = self.native_root/'records'/(target + '.json')
                if path.exists():
                    records[target] = json.loads(path.read_bytes())
            if len(records) == len(self.targets):
                return records
            assert time.monotonic() < until, records
            time.sleep(.002)

    def running_targets(self):
        until = time.monotonic() + 160
        while True:
            values = {target: self.client.template_allocation(target) for target in self.targets}
            if all(value['sandbox']['state'] == 'running' and value['operation']['state'] == 'succeeded' for value in values.values()):
                return values
            assert time.monotonic() < until and all(value['operation']['state'] not in ['failed', 'cancelled'] for value in values.values()), values
            time.sleep(.05)

    def stop_original_vmm(self, target):
        until = time.monotonic() + 100
        while True:
            record = self.record(target)
            if record.get('process'):
                break
            assert time.monotonic() < until, record
            time.sleep(.002)
        assert record['owner']['installation_id'] == self.cfg['installation_id']
        assert record['process']['boot_id'] == Path('/proc/sys/kernel/random/boot_id').read_text().strip()
        observed = self.manager.observe(record)['processes']['process']
        assert observed['present'] and observed['identity_start_matches']
        os.kill(record['process']['pid'], signal.SIGSTOP)
        self.stopped_vmm = record
        until = time.monotonic() + 2
        while True:
            observed = self.manager.observe(record)['processes']['process']
            assert observed['present'] and observed['identity_start_matches']
            if observed['state'] == 'T':
                break
            assert time.monotonic() < until, observed
            time.sleep(.002)
        return dict(record=record, observation=observed)

    def resume_original_vmm(self):
        if self.stopped_vmm:
            record = self.stopped_vmm
            observed = self.manager.observe(record)['processes']['process']
            if observed['present'] and observed.get('identity_start_matches'):
                assert record['process']['boot_id'] == Path('/proc/sys/kernel/random/boot_id').read_text().strip()
                os.kill(record['process']['pid'], signal.SIGCONT)
            self.stopped_vmm = None

    def after_catalog_recovery(self):
        observed = self.report['observations']
        base, winner = observed['original_publication']['ready'], observed['current_CAS']['winner']
        template = base['template_id']
        issued = self.client.issue_api_key(dict(permissions=['read', 'write', 'template_use'], resources='all',
            expires_at=(datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(minutes=20)).isoformat()))
        self.use_token = issued['token']
        observed['allocation_use_grant'] = issued['key']
        self.allocation_requests = [dict(template=template, version=value['id'], key='allocate-' + suffix)
            for value, suffix in [(base, 'old-version'), (winner, 'current-version')]]

        async def allocate(intent):
            async with AsyncClient(self.endpoint, self.use_token) as client:
                return await client.allocate_template_version(intent['template'],
                    AllocateTemplateVersion(intent['version']), intent['key'])

        # Native content verification has one bounded worker and nonblocking
        # source/quota reservations. Finish each admission once, stopping the
        # first original VMM before its acknowledgement, before admitting the
        # other version. This preserves two live original copies and the live
        # retirement barrier without assuming simultaneous verifier capacity.
        accepted, stopped, base_target = [], None, None
        outcomes = observed['public_allocation_outcomes'] = []
        for index, intent in enumerate(self.allocation_requests):
            started = time.monotonic()
            try:
                reply = asyncio.run(allocate(intent))
            except Exception as error:
                outcomes.append(dict(intent=intent, error=str(error),
                    code=error.code if isinstance(error, ApiError) else None,
                    duration_seconds=round(time.monotonic() - started, 3)))
                raise
            outcomes.append(dict(intent=intent, reply=reply, duration_seconds=round(time.monotonic() - started, 3)))
            accepted.append(reply)
            self.remember_targets()
            if index == 0:
                assert len(self.targets) == 1 and reply['version_id'] == base['id']
                base_target = reply['sandbox']['id']
                self.wait_native_targets()
                stopped = self.stop_original_vmm(base_target)
                assert not self.remember_targets()[base_target]['materialized']
        observed['public_allocations_accepted'] = accepted
        assert len(self.targets) == 2
        self.wait_native_targets()
        assert base_target is not None and stopped is not None
        rows = self.remember_targets()
        assert not rows[base_target]['materialized'], 'actual unacknowledged original-version copy window was not observed'
        retirement = self.client.retire_template_version(template, base['id'], 'retire-during-copy')
        assert retirement['state'] == 'running'
        version_row = next(row for row in self.rows() if row['id'] == base['id'])
        assert version_row['phase'] == 'retiring' and version_row['source_reserved']
        assert self.native_pin(base['id'])['phase'] == 'held'
        try:
            self.client.delete_snapshot(base['snapshot_id'], 'pending-target-source-gc')
        except ApiError as error:
            assert error.code == 'invalid_state', error
        else:
            raise AssertionError('unacknowledged original target copies allowed source collection')
        # Let the live worker reconcile the retirement while the owned guest
        # cannot complete boot. No test writes product state or supplies receipts.
        until = time.monotonic() + .5
        while time.monotonic() < until:
            assert self.client.operation(retirement['id'])['state'] == 'running'
            assert self.native_pin(base['id'])['phase'] == 'held'
            assert not self.remember_targets()[base_target]['materialized']
            time.sleep(.02)
        rows = self.remember_targets()
        observed['unacknowledged_copy_retirement'] = dict(rows=list(rows.values()), version_row=version_row,
            retirement=retirement, stopped_original_vmm=stopped)
        self.case('explicit_old_and_current_versions_bind_two_original_targets_and_unacknowledged_copies_block_retirement_and_source_GC')
        worker = self.processes['worker']
        self.stop('worker', hard=True)
        assert worker.returncode == -signal.SIGKILL and not Path('/proc', str(worker.pid)).exists()
        self.resume_original_vmm()
        # The manager completes effects after the original worker is reaped, so
        # the original native replies cannot have reached its SQLite state.
        until = time.monotonic() + 100
        while True:
            native = {target: self.record(target) for target in self.targets}
            if all(value['phase'] == 'running' for value in native.values()):
                break
            assert time.monotonic() < until, native
            time.sleep(.02)
        rows = self.remember_targets()
        assert not rows[base_target]['materialized']
        observed['unacknowledged_copy_retirement'].update(native_records=native,
            rows_after_worker_death=list(rows.values()))
        inventory = sorted(p.name for p in (self.native_root/'records').glob('*.json'))
        assert len(inventory) == 7
        self.recovered_inventory = inventory  # Do not mutate the earlier recovery report's five-entry list.
        self.start('worker')
        assert self.client.profiles() == observed['profiles']
        assert sorted(p.name for p in (self.native_root/'records').glob('*.json')) == inventory
        ready = self.running_targets()
        rows = self.remember_targets()
        assert all(row['materialized'] and row['active'] for row in rows.values())
        for target, value in ready.items():
            assert value['version_id'] == self.targets[target]['intent']['version']
            assert value['operation']['id'] == self.targets[target]['request']['restoration']
            copy = json.loads(rows[target]['materialization'])
            assert copy['request_sha256'] == self.targets[target]['fingerprint'] and copy['target']['sandbox_id'] == target
            assert self.record(target)['owner'] == native[target]['owner']
        self.complete(retirement)
        self.closed(template, base['id'])
        disks = []
        for target, record in native.items():
            metadata = Path(record['artifacts']['rootfs']['path']).stat()
            disks.append(dict(sandbox=target, device=metadata.st_dev, inode=metadata.st_ino))
        original = (self.native_root/'rootfs'/('capture-' + base['snapshot_id'] + '.disk')).stat()
        assert len({(d['device'], d['inode']) for d in disks}) == 2
        assert (original.st_dev, original.st_ino) not in {(d['device'], d['inode']) for d in disks}
        observed.update(allocation_copy_recovery=dict(killed_worker=dict(pid=worker.pid, exit_status=worker.returncode,
            actual_process_absent=True), inventory=inventory, ready=ready, rows=list(rows.values())),
            allocation_target_disks=disks, allocation_source_disk=dict(device=original.st_dev, inode=original.st_ino))
        self.case('worker_SIGKILL_loses_an_original_copy_reply_and_recovers_same_targets_receipts_and_generations_at_full_capacity')

    def after_catalog_source_collection(self):
        observed = self.report['observations']
        original = {target: self.record(target) for target in self.targets}
        for target, intent in self.targets.items():
            value = self.client.template_allocation(target)
            assert value['sandbox']['resources'] == intent['request']['request']['resources']
            assert self.client.read_file(target, 'catalog-version') == b'version-one'
            self.client.write_file(target, 'allocation-independent', target.encode())
        for target in self.targets:
            assert self.client.read_file(target, 'allocation-independent') == target.encode()
        pins = {p.name: digest(p) for p in (self.native_root/'rootfs').glob('pin-*.json')}
        self.stop('worker', hard=True)
        death = self.manager.hard_kill()
        self.manager.start()
        self.start('worker')
        assert self.client.profiles() == observed['profiles']
        assert sorted(p.name for p in (self.native_root/'records').glob('*.json')) == self.recovered_inventory
        assert {p.name: digest(p) for p in (self.native_root/'rootfs').glob('pin-*.json')} == pins
        recovered = self.running_targets()
        for target in self.targets:
            current = self.record(target)
            for field in ['owner', 'process', 'supervisor', 'rootfs_boot', 'restore', 'selected_image']:
                assert current.get(field) == original[target].get(field), field
            physical = self.manager.observe(current)
            assert all(physical['paths'].values()) and all(p['present'] and p['identity_start_matches'] for p in physical['processes'].values())
            assert physical['processes']['process']['parent_pid'] == current['supervisor']['pid']
            assert self.client.read_file(target, 'allocation-independent') == target.encode()
            issued = self.client.issue_api_key(dict(permissions=['read', 'write', 'execute'], resources=dict(sandboxes=[target]),
                expires_at=(datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(minutes=20)).isoformat()))
            with Client(self.endpoint, issued['token']) as scoped:
                assert scoped.template_allocation(target)['sandbox']['id'] == target
                output = scoped.run(target, Command(['python3', '-c', 'import os;print(os.getuid())'], timeout_seconds=20, max_output_bytes=256))
                assert output.execution['state'] == 'succeeded' and output.execution['exit_code'] == 0
                assert output.execution['cleanup'] == 'complete' and output.stdout.strip() == b'1000'
        with Client(self.endpoint, self.use_token) as use:
            for target, value in self.targets.items():
                intent = value['intent']
                reply = use.allocate_template_version(intent['template'], AllocateTemplateVersion(intent['version']), intent['key'])
                assert reply['sandbox']['id'] == target and reply['operation']['id'] == value['request']['restoration']
        intent = next(iter(self.targets.values()))['intent']
        environment = dict(os.environ, GOLDENHOOP_ENDPOINT=self.endpoint, GOLDENHOOP_API_TOKEN=self.use_token,
            DOCKER_HOST='unix:///var/empty/goldenhoop-no-docker.sock')
        output = subprocess.run([str(self.cli), 'templates', 'allocate', intent['template'], '--version', intent['version'],
            '--idempotency-key', intent['key'], '--no-wait'], env=environment, capture_output=True, timeout=45, check=True)
        cli = json.loads(output.stdout)
        assert cli['sandbox']['id'] in self.targets and self.targets[cli['sandbox']['id']]['intent'] == intent
        observed['allocation_post_gc_recovery'] = dict(death=death, owner=self.manager.owner,
            original_records=original, ready=recovered, original_pin_files=pins, CLI_retry=cli)
        self.case('both_independent_public_targets_and_scoped_commands_survive_all_pins_and_source_GC_and_full_capacity_manager_recovery_with_exact_CLI_retry')
        self.collect_targets()

    def collect_targets(self):
        self.remember_targets()
        collected = []
        for target in self.targets:
            path = self.native_root/'records'/(target + '.json')
            before = self.record(target) if path.exists() else None
            self.complete(self.client.terminate(target, 'collect-allocation-target-' + target))
            value = self.client.sandbox(target)
            assert value['state'] == 'terminated' and value['cleanup'] == 'complete'
            if before is not None:
                physical = self.manager.observe(before)
                absent(physical)
            else:
                assert not path.exists()
                row = next(row for row in self.allocation_rows() if row['target_id'] == target)
                assert row['collected']
                physical = dict(native_record_absent=True, original_target_closure_acknowledged=True)
            collected.append(dict(target=target, record=before, observation=physical))
        self.report['observations']['allocation_targets_collected'] = collected

    def assert_final_collection(self, collection):
        assert collection['result'] == 'passed'
        assert len(collection['generations']) == 7 and len(collection['references']['references']) == 3
        assert len(collection['content']['disks']) == 3
        assert len(self.report['observations']['pins_after_final_collection']) == 5
        assert all(p['phase'] == 'closed' and not p['content_verified'] for p in self.report['observations']['pins_after_final_collection'])
        rows = self.report['observations']['allocation_rows_before_physical_collection']
        assert len(rows) == 2 and all(row['collected'] for row in rows)
        self.report['observations']['allocation_final_rows'] = rows
        self.case('all_original_public_allocation_targets_native_references_content_pins_generations_and_provider_objects_have_positive_collection')

    def cleanup(self):
        error = None
        try:
            self.resume_original_vmm()
            if self.manager and self.client and self.allocation_requests:
                worker = self.processes.get('worker')
                if self.worker_paused and worker and worker.poll() is None:
                    self.resume_worker()
                else:
                    self.worker_paused = False
                self.manager.ensure_collection_owner()
                if not worker or worker.poll() is not None:
                    self.start('worker')
                if self.report['result'] != 'passed':
                    # Close admission before the last read-only resolution of
                    # known keys. An in-flight verification cannot create a late
                    # target after this retirement transaction has committed.
                    for template in self.catalogs:
                        self.client.retire_template(template, 'failed-allocation-admission-close-' + template)
                # Resolve only already-admitted original keys from read-only
                # storage; cleanup never retries POST to create a new target.
                self.remember_targets()
                self.report['observations']['allocation_rows_before_collection'] = self.allocation_rows()
                self.collect_targets()
                self.report['observations']['allocation_rows_before_physical_collection'] = self.allocation_rows()
        except Exception as failure:
            error = str(failure)
            self.report.update(result='failed', cleanup='unknown')
        try:
            self.retain_service_diagnostics()
        except Exception as failure:
            self.report['observations']['host_diagnostic_capture_error'] = str(failure)
        super().cleanup()
        if error is not None:
            self.report.update(result='failed', cleanup='unknown')
            self.report.setdefault('cleanup_errors', []).append('original allocation collection: ' + error)

    def retain_service_diagnostics(self):
        diagnostics = {}
        for service in ['api', 'worker']:
            path = self.root/(service + '.log')
            if not path.exists():
                continue
            events = []
            with path.open('rb') as source:
                size = source.seek(0, os.SEEK_END)
                source.seek(max(0, size - 65536))
                tail = source.read(65536).decode(errors='replace')
            for line in tail.splitlines()[-128:]:
                try:
                    value = json.loads(line)
                except ValueError:
                    continue
                if not isinstance(value, dict) or not isinstance(value.get('event'), str):
                    continue
                value = {key: value[key] for key in ['event', 'stage', 'message', 'error', 'installation_id'] if key in value}
                text = json.dumps(value)
                for token in [self.token, getattr(self, 'use_token', '')]:
                    if token:
                        text = text.replace(token, '[redacted]')
                text = re.sub(r'[0-9a-fA-F]{64,}', '[redacted-opaque-value]', text)
                events.append(json.loads(text))
            diagnostics[service] = events
        self.report['observations']['host_service_diagnostics'] = diagnostics


def suite(control, cli, native, images, boot, fixture, source_base, builder, builder_owner):
    contract = Contract(control, cli, native, images, boot, fixture, source_base, builder, builder_owner)
    try:
        contract.initialize()
        contract.exercise()
    except Exception as error:
        contract.report.update(result='failed', error=str(error), traceback=traceback.format_exc())
    finally:
        try:
            contract.cleanup()
        except Exception as error:
            contract.report.update(result='failed', cleanup='unknown', cleanup_error=str(error), cleanup_traceback=traceback.format_exc())
    return contract.report
