"""Actual public catalog -> Rust worker -> native pin/close, without allocation."""
from contextlib import closing
import copy
import datetime
import hashlib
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
from goldenhoop import ApiError, Client, CreateTemplate
from firecracker_guest_contract import digest, run
from firecracker_image_placement_contract import Contract as Images
from firecracker_manager_fixture import Manager
from firecracker_rootfs_prepared_contract import Contract as Rootfs
from firecracker_rootfs_producer_contract import policy
from firecracker_rootfs_public_contract import collect as collect_rootfs


class Contract(Rootfs):
    def __init__(self, control, cli, native, images, *args):
        super().__init__(control, native, images, *args)
        self.cli, self.catalogs, self.versions = cli, [], {}
        self.worker_paused = False
        self.report['scope'] = ('Actual public catalog/version management, bound native machine preflight, '
            'original pin publication/current CAS/cancellation/retirement after image and source VM GC. '
            'No template instance allocation, startup, volumes, combined M4 or M5-M6 acceptance.')

    def case(self, name):
        self.report['cases'].append(name)
        print(json.dumps({'template_catalog_case_passed': name}), flush=True)

    def rows(self):
        with closing(sqlite3.connect(f'file:{self.database.as_posix()}?mode=ro', uri=True)) as connection:
            connection.row_factory = sqlite3.Row
            return [dict(row) for row in connection.execute('SELECT * FROM template_versions ORDER BY id')]

    def remember(self, value):
        public = value['version']
        matches = [row for row in self.rows() if row['id'] == public['id']]
        assert len(matches) == 1
        row = matches[0]
        original = row['pin_request']
        assert hashlib.sha256(b'goldenhoop.runtime-rootfs-pin.v1\0' + original.encode()).hexdigest() == row['pin_request_sha256']
        request = json.loads(original)
        assert request['defaults'] == public['definition']['defaults']
        assert request['template'] == public['template_id'] and request['version'] == public['id']
        assert request['snapshot_id'] == public['snapshot_id'] and request['publication'] == public['publication_operation']
        assert request['version_sha256'] == public['version_sha256']
        assert request['reference']['installation'] == self.cfg['installation_id']
        native = {name: copy.deepcopy(request[name]) for name in ['reference', 'template', 'version', 'publication', 'version_sha256']}
        previous = self.versions.setdefault(public['id'], dict(request=request, native=native, fingerprint=row['pin_request_sha256']))
        assert previous == dict(request=request, native=native, fingerprint=row['pin_request_sha256'])
        self.report['observations']['frozen_intents'] = copy.deepcopy(self.versions)
        return public

    def native_pin(self, version, operation='rootfs_pin_inspect'):
        pin = self.versions[version]['native']
        value = self.call(dict(operation=operation, pin=pin))
        assert value['pin'] == pin
        if operation != 'rootfs_pin' or value['phase'] == 'closed':
            assert not value['content_verified']
        self.report['observations'].setdefault('native_pin_observations', []).append(dict(operation=operation, reply=value))
        return value

    def wait_version(self, template, version, state):
        until = time.monotonic() + 160
        while True:
            value = self.client.template_version(template, version)
            if value['state'] == state:
                self.report['observations'].setdefault('public_versions', []).append(value)
                return value
            assert time.monotonic() < until, value
            assert value['state'] != 'closed' or state == 'closed', value
            time.sleep(.05)

    def publish(self, template, snapshot, defaults, expected, key):
        request = dict(snapshot_id=snapshot['id'], definition=dict(defaults=copy.deepcopy(defaults)), expected_current=expected)
        value = self.client.publish_template_version(template, request, key)
        self.remember(value)
        return request, value

    def pause_worker(self):
        worker = self.processes['worker']
        assert worker.poll() is None
        # Stopping the worker in a write transaction would also freeze the
        # API's next publication. Fence writers before signaling, and release
        # the fence only after the entire worker thread group is stopped.
        with closing(sqlite3.connect(f'file:{self.database.as_posix()}?mode=rw',
                                     uri=True, timeout=10, isolation_level=None)) as fence:
            fence.execute('BEGIN IMMEDIATE')
            try:
                worker.send_signal(signal.SIGSTOP)
                self.worker_paused = True
                until = time.monotonic() + 5
                task_dir = Path('/proc', str(worker.pid), 'task')
                while True:
                    assert worker.poll() is None and time.monotonic() < until
                    try:
                        threads = list(task_dir.glob('*/status'))
                        if threads and all('\nState:\tT' in path.read_text() for path in threads):
                            break
                    except FileNotFoundError:
                        # A transient worker thread exited during enumeration.
                        pass
                    time.sleep(.01)
            except BaseException:
                if self.worker_paused and worker.poll() is None:
                    self.resume_worker()
                raise
            finally:
                fence.rollback()

    def resume_worker(self):
        if self.worker_paused:
            worker = self.processes['worker']
            assert worker.poll() is None
            worker.send_signal(signal.SIGCONT)
            self.worker_paused = False

    def closed(self, template, version):
        value = self.wait_version(template, version, 'closed')
        rows = [row for row in self.rows() if row['id'] == version]
        assert len(rows) == 1 and not rows[0]['source_reserved']
        receipt = json.loads(rows[0]['close_receipt'])
        assert receipt['request_sha256'] == self.versions[version]['fingerprint']
        native = self.native_pin(version)
        assert native['phase'] == 'closed' and not native['content_verified']
        return value

    def terminate_source(self, source):
        before = self.record(source)
        self.complete(self.client.terminate(source, str(uuid.uuid4())))
        current = self.client.sandbox(source)
        observed = self.manager.observe(before)
        assert current['state'] == 'terminated' and current['cleanup'] == 'complete'
        assert self.record(source)['phase'] == 'collected' and not any(observed['paths'].values())
        assert all(not p['present'] or p.get('identity_start_matches') is False for p in observed['processes'].values())
        self.report['observations']['source_collection'] = dict(record=before, observation=observed)

    def after_catalog_recovery(self):
        """Extension point for the separately scoped public allocation gate."""

    def after_catalog_source_collection(self):
        """Run additional target checks after all original content is collected."""

    def assert_final_collection(self, collection):
        assert collection['result'] == 'passed'
        assert len(collection['generations']) == 5 and len(collection['references']['references']) == 1
        assert len(collection['content']['disks']) == 3
        assert len(self.report['observations']['pins_after_final_collection']) == 5
        assert all(value['phase'] == 'closed' and not value['content_verified'] for value in self.report['observations']['pins_after_final_collection'])

    def exercise(self):
        ready = self.start('api')
        self.endpoint = 'http://' + ready['address']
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
            rootfs=policy(self.builder, self.builder_owner, self.boot['rootfs']['size'], inspector_parent=True),
            max_resources=dict(cpu_millis=2000, memory_bytes=512*1024**2, pids=256),
            capacity=dict(cpu_millis=4000, memory_bytes=6*1024**3, max_vms=2), max_ttl_seconds=600)
        cfg['rootfs']['store']['max_captures'] = 8
        self.config.write_text(json.dumps(cfg), encoding='utf-8')
        self.config.chmod(0o600)
        self.manager = Manager(self.native, self.config, cfg)
        self.manager.start()
        self.start('worker')
        profiles = self.client.profiles()
        assert len(profiles) == 1 and profiles[0]['availability'] == 'available'
        assert set(profiles[0]['capabilities']) == {'commands', 'files', 'pause', 'network_isolation', 'artifacts', 'rootfs_snapshot', 'template_startup'}
        source = self.create(image)
        self.check_guest(source, 'A')
        collected = self.image_call(['collect-image', '--id', preparation['id']])
        assert collected['phase'] == 'collected' and collected['provider_cleanup'] == 'complete'
        original = preparation['disk']
        prefix = self.blobs/'goldenhoop'/original['installation_id']/'large'/original['id']/original['generation']
        assert not (prefix/'manifest').exists() and not list(prefix.glob('chunk-*'))
        self.client.write_file(source, 'catalog-version', b'version-one')
        first = self.capture(source, info)
        self.client.write_file(source, 'catalog-version', b'version-two')
        second = self.capture(source, info)
        captures = self.report['observations']['captures']
        assert captures[0]['native']['manifest']['disk'] != captures[1]['native']['manifest']['disk']
        self.initial_inventory = sorted(p.name for p in (self.native_root/'records').glob('*.json'))
        self.report['observations'].update(profiles=profiles, preparation=preparation, image_gc=collected,
            image_chunks_absent=True, initial_native_inventory=self.initial_inventory, original_source=source)
        self.case('actual_prepared_source_and_distinct_captures_survive_original_image_job_and_chunk_collection')

        catalog = self.client.create_template(CreateTemplate('actual-catalog'), 'catalog-create')
        template = catalog['template']['id']
        self.catalogs.append(template)
        defaults = self.spec(image)
        defaults['resources']['pids'] = 64
        invalid = copy.deepcopy(defaults)
        invalid['resources']['pids'] = 1
        _, bad = self.publish(template, first, invalid, None, 'native-minimum-pids')
        bad_version = bad['version']['id']
        failed = self.closed(template, bad_version)
        operation = self.client.operation(bad['operation']['id'])
        assert operation['state'] == 'failed' and operation['error']['code'] == 'invalid_request'
        bad_row = next(row for row in self.rows() if row['id'] == bad_version)
        assert not bad_row['dispatched'] and failed['retire_operation']
        before = sorted(self.versions)
        unsupported = copy.deepcopy(defaults)
        unsupported['required_capabilities'].append('volume_snapshot')
        try:
            self.client.publish_template_version(template, dict(snapshot_id=first['id'],
                definition=dict(defaults=unsupported, startup=dict(argv=['python3', '-c', 'print("unsupported volume")'])),
                expected_current=None), 'unsupported-startup')
        except ApiError as error:
            assert error.code == 'unsupported_capability', error
        else:
            raise AssertionError('unsupported volume capability acquired template authority')
        assert sorted(row['id'] for row in self.rows()) == before
        self.report['observations']['native_preflight_rejection'] = dict(version=failed, operation=operation, row=bad_row)
        self.case('native_machine_defaults_fail_before_pin_dispatch_and_original_closed_ack_releases_source_without_startup_fallback')

        grants = []
        for permissions, resources in [(['read', 'write', 'templates'], dict(sandboxes=[source])), (['read', 'write'], 'all')]:
            issued = self.client.issue_api_key(dict(permissions=permissions, resources=resources,
                expires_at=(datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(minutes=20)).isoformat()))
            grants.append(issued['key'])
            with Client(self.endpoint, issued['token']) as scoped:
                assert scoped.sandbox(source)['id'] == source
                for method in [lambda: scoped.list_templates(), lambda: scoped.template(template),
                               lambda: scoped.operation(catalog['operation']['id']),
                               lambda: scoped.retire_template(template, str(uuid.uuid4()))]:
                    try:
                        method()
                    except ApiError as error:
                        assert error.status == 403 and error.code == 'forbidden', error
                    else:
                        raise AssertionError('source or ungranted global authority managed a catalog')
        self.report['observations']['management_grants'] = grants
        self.case('source_scoped_and_ungranted_global_keys_cannot_read_manage_or_observe_template_operations')

        request, published = self.publish(template, first, defaults, None, 'original-publication')
        base_version = published['version']['id']
        base = self.wait_version(template, base_version, 'ready')
        self.complete(published['operation'])
        assert self.native_pin(base_version)['phase'] == 'held'
        assert self.client.publish_template_version(template, request, 'original-publication')['version']['id'] == base_version
        response = httpx.post(self.endpoint + f'/v1/templates/{template}/versions',
            headers={'authorization': 'Bearer ' + self.token, 'idempotency-key': 'original-publication'},
            json=request, timeout=30, trust_env=False)
        response.raise_for_status()
        assert response.json()['version']['id'] == base_version
        changed = copy.deepcopy(request)
        changed['snapshot_id'] = second['id']
        try:
            self.client.publish_template_version(template, changed, 'original-publication')
        except ApiError as error:
            assert error.code == 'conflict', error
        else:
            raise AssertionError('an exact publication key rebound to another source')
        retry = self.root/'catalog-cli-request.json'
        retry.write_text(json.dumps(request), encoding='utf-8')
        retry.chmod(0o600)
        environment = dict(os.environ, GOLDENHOOP_ENDPOINT=self.endpoint, GOLDENHOOP_API_TOKEN=self.token,
            DOCKER_HOST='unix:///var/empty/goldenhoop-no-docker.sock')
        answer = subprocess.run([str(self.cli), 'templates', 'publish', template, '--request', str(retry),
            '--idempotency-key', 'original-publication', '--no-wait'], env=environment, capture_output=True, timeout=45, check=True)
        cli = json.loads(answer.stdout)
        assert cli['version']['id'] == base_version and cli['operation']['id'] == published['operation']['id']
        self.report['observations']['original_publication'] = dict(request=request, accepted=published, ready=base,
            REST_retry=response.json(), CLI_retry=cli)
        self.case('REST_Python_and_Rust_CLI_replay_one_frozen_public_version_and_original_native_hold_without_new_VM')

        self.pause_worker()
        try:
            other = copy.deepcopy(defaults)
            other['resources']['pids'] = 80
            requests = [self.publish(template, first, spec, base_version, key)
                for spec, key in [(defaults, 'race-one'), (other, 'race-two')]]
            candidates = [value['version']['id'] for _, value in requests]
            for row in self.rows():
                if row['id'] in candidates:
                    assert row['phase'] == 'pending' and not row['dispatched'] and row['source_reserved']
        finally:
            self.resume_worker()
        until = time.monotonic() + 160
        while True:
            values = [self.client.template_version(template, version) for version in candidates]
            states = sorted(value['state'] for value in values)
            if states == ['closed', 'ready']:
                break
            assert states not in [['ready', 'ready'], ['closed', 'closed']] and time.monotonic() < until, values
            time.sleep(.05)
        winner, loser = (next(value for value in values if value['state'] == state) for state in ['ready', 'closed'])
        assert self.client.template(template)['current_version'] == winner['id']
        assert self.client.operation(winner['publication_operation'])['state'] == 'succeeded'
        failed = self.client.operation(loser['publication_operation'])
        assert failed['state'] == 'failed' and failed['error']['code'] == 'conflict'
        self.closed(template, loser['id'])
        assert self.native_pin(winner['id'])['phase'] == 'held'
        assert self.client.publish_template_version(template, request, 'original-publication')['version']['id'] == base_version
        assert self.client.template(template)['current_version'] == winner['id']
        self.report['observations']['current_CAS'] = dict(candidates=values, winner=winner, loser=loser, failed_operation=failed)
        self.case('competing_expected_current_publications_select_one_and_close_original_loser_without_old_replay_rewinding_current')

        self.pause_worker()
        try:
            _, cancel = self.publish(template, first, defaults, winner['id'], 'cancel-before-dispatch')
            cancelled = cancel['version']['id']
            assert not (self.native_root/'rootfs'/('pin-' + cancelled + '.json')).exists()
            closing = self.client.retire_template_version(template, cancelled, 'preemptive-close')
            row = next(row for row in self.rows() if row['id'] == cancelled)
            assert row['phase'] == 'retiring' and row['source_reserved'] and not row['dispatched']
            assert closing['state'] == 'running'
        finally:
            self.resume_worker()
        self.closed(template, cancelled)
        assert self.client.operation(cancel['operation']['id'])['state'] == 'cancelled'
        assert self.native_pin(cancelled, 'rootfs_pin')['phase'] == 'closed'
        self.report['observations']['predispatch_cancellation'] = dict(reserved_row=row, accepted=cancel, retirement=closing)
        self.case('predispatch_cancellation_retains_source_until_permanent_native_closure_and_never_reopens_the_cancelled_key')

        self.delete_content(second, source)
        self.terminate_source(source)
        pins = {path.name: digest(path) for path in (self.native_root/'rootfs').glob('pin-*.json')}
        original_records = {name: json.loads((self.native_root/'records'/name).read_bytes()) for name in self.initial_inventory}
        original_probes = {path.name: digest(path) for path in (self.native_root/'rootfs-probes').glob('*.json')}
        assert len(original_probes) == 1
        self.stop('worker', hard=True)
        death = self.manager.hard_kill()
        self.manager.start()
        # Manager recovery itself must preserve every original generation. A
        # restarted worker then explicitly runs the actual basic profile probe;
        # unlike full-capacity recovery, this fixture has room for that probe.
        manager_inventory = sorted(p.name for p in (self.native_root/'records').glob('*.json'))
        assert manager_inventory == self.initial_inventory
        assert {path.name: digest(path) for path in (self.native_root/'rootfs').glob('pin-*.json')} == pins
        self.start('worker')
        owner = self.manager.owner
        assert death['exit_status'] == -9 and death['actual_process_absent']
        assert owner['epoch'] != death['owner']['epoch'] and owner['process'] != death['owner']['process']
        assert owner['config_sha256'] == death['owner']['config_sha256'] and owner['installation_id'] == death['owner']['installation_id']
        assert owner['recovery']['previous_epoch'] == death['owner']['epoch']
        assert self.client.profiles() == profiles
        self.recovered_inventory = sorted(p.name for p in (self.native_root/'records').glob('*.json'))
        assert set(self.initial_inventory).issubset(self.recovered_inventory)
        added = set(self.recovered_inventory).difference(self.initial_inventory)
        assert len(added) == 1, self.recovered_inventory
        probe_record = json.loads((self.native_root/'records'/added.pop()).read_bytes())
        context = probe_record.get('profile_probe_context_sha256')
        assert isinstance(context, str) and len(context) == 64
        assert any(record.get('profile_probe_context_sha256') == context for record in original_records.values())
        assert probe_record['phase'] == 'collected' and probe_record['ever_ready']
        assert probe_record['owner']['installation_id'] == cfg['installation_id']
        assert probe_record['artifacts'] == cfg['artifacts']
        assert probe_record['resources'] == dict(cpu_millis=1000, memory_bytes=256*1024**2, pids=32)
        assert not any(probe_record.get(field) for field in ['selected_image', 'rootfs_boot', 'restore', 'capture_hold', 'rootfs_hold'])
        probe_absence = self.manager.observe(probe_record)
        assert not any(probe_absence['paths'].values()) and probe_absence['processes']
        assert all(not p['present'] or p.get('identity_start_matches') is False for p in probe_absence['processes'].values())
        for name, previous in original_records.items():
            current = json.loads((self.native_root/'records'/name).read_bytes())
            for field in ['owner', 'selected_image', 'rootfs_boot', 'restore', 'profile_probe_context_sha256', 'resources']:
                assert current.get(field) == previous.get(field), (name, field)
        assert {path.name: digest(path) for path in (self.native_root/'rootfs-probes').glob('*.json')} == original_probes
        assert {path.name: digest(path) for path in (self.native_root/'rootfs').glob('pin-*.json')} == pins
        assert self.client.template(template)['current_version'] == winner['id']
        for version in [base_version, winner['id']]:
            assert self.client.template_version(template, version)['state'] == 'ready'
            assert self.native_pin(version)['phase'] == 'held'
        self.report['observations']['manager_worker_recovery'] = dict(death=death, owner=owner, original_pin_files=pins,
            original_native_inventory=self.initial_inventory, manager_native_inventory=manager_inventory,
            after_native_inventory=self.recovered_inventory, original_records=original_records,
            recovered_records={name: json.loads((self.native_root/'records'/name).read_bytes()) for name in self.initial_inventory},
            collected_worker_profile_probe=dict(record=probe_record, observation=probe_absence),
            original_rootfs_probe_files=original_probes)
        self.case('worker_and_manager_SIGKILL_preserve_original_catalog_holds_after_source_and_image_GC_and_collect_the_exact_worker_profile_probe')
        self.after_catalog_recovery()

        self.complete(self.client.retire_template_version(template, base_version, 'retire-old-version'))
        self.closed(template, base_version)
        assert self.client.template(template)['current_version'] == winner['id']
        try:
            self.client.delete_snapshot(first['id'], 'held-source-must-remain')
        except ApiError as error:
            assert error.code == 'invalid_state', error
        else:
            raise AssertionError('source content was collected while a published version still held it')
        self.complete(self.client.retire_template(template, 'retire-catalog'))
        assert self.client.template(template)['state'] == 'retired'
        for version in self.versions:
            self.closed(template, version)
        assert len(self.versions) == 5
        assert all(row['phase'] == 'closed' and not row['source_reserved'] for row in self.rows())
        self.delete_content(first, source)
        for version in self.versions:
            status = self.native_pin(version, 'rootfs_pin')
            assert status['phase'] == 'closed' and not status['content_verified']
        assert sorted(p.name for p in (self.native_root/'records').glob('*.json')) == self.recovered_inventory
        assert not list((self.native_root/'rootfs').glob('capture-*.disk'))
        self.report['observations']['final_catalog'] = self.client.template(template)
        self.report['observations']['final_rows'] = self.rows()
        self.case('retiring_old_version_preserves_current_and_source_until_all_original_native_holds_close_then_GC_keeps_keys_spent')
        self.after_catalog_source_collection()
        self.report['result'] = 'passed'

    def cleanup(self):
        errors = []
        if self.manager:
            try:
                worker = self.processes.get('worker')
                if self.worker_paused and worker and worker.poll() is None:
                    self.resume_worker()
                else:
                    self.worker_paused = False
                self.manager.ensure_collection_owner()
                if self.client and self.catalogs:
                    if not worker or worker.poll() is not None:
                        self.start('worker')
                    for template in self.catalogs:
                        self.complete(self.client.retire_template(template, 'final-catalog-collection'))
                        for value in self.client.list_template_versions(template, limit=100)['items']:
                            self.closed(template, value['id'])
                    assert all(not row['source_reserved'] and row['phase'] == 'closed' for row in self.rows())
            except Exception as error:
                errors.append('catalog closure: ' + str(error))
            try:
                # Preserve logical acknowledgement state before any privileged
                # failure-path physical collection or owned fixture deletion.
                self.report['observations']['rows_before_final_physical_collection'] = self.rows()
            except Exception as error:
                errors.append('catalog state evidence: ' + str(error))
            try:
                self.stop('worker')
                # Close exact original native keys on failure as well. This
                # physical collection never substitutes for failed catalog ACK.
                for version in self.versions:
                    assert self.native_pin(version, 'rootfs_pin_close')['phase'] == 'closed'
                self.report['observations']['pins_after_final_collection'] = [self.native_pin(version) for version in self.versions]
                error = self.manager.close()
                assert not error, error
                self.report['observations']['rootfs_final_collection'] = collect_rootfs(self.cfg, self.manager, self.native, self.config, self.fixture)
            except Exception as error:
                errors.append('native collection: ' + str(error))
        Images.cleanup(self)
        if errors:
            self.report.update(result='failed', cleanup='unknown')
            self.report.setdefault('cleanup_errors', []).extend(errors)
        elif self.report['result'] == 'passed' and self.report['cleanup'] == 'complete':
            collection = self.report['observations']['rootfs_final_collection']
            self.assert_final_collection(collection)
            self.case('all_catalog_versions_native_keys_generations_content_and_provider_objects_have_positive_final_collection')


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
