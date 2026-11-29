"""Actual native template content references; no public template API claim."""
import copy
import hashlib
import json
import os
from pathlib import Path
import subprocess
import traceback
import uuid

from goldenhoop import ApiError, Client
from firecracker_guest_contract import digest, run
from firecracker_image_placement_contract import Contract as Images
from firecracker_manager_fixture import Manager
from firecracker_rootfs_prepared_contract import Contract as Rootfs
from firecracker_rootfs_producer_contract import policy
from firecracker_rootfs_public_contract import collect as collect_rootfs


class Contract(Rootfs):
    def __init__(self, control, cli, native, images, *args):
        super().__init__(control, native, images, *args)
        self.cli = cli
        self.pin_requests = []
        self.collection_errors = []
        self.report['scope'] = ('Actual durable native template-version content references on prepared rootfs '
            'snapshots, verified bytes, source/image GC, independent cold boots, full-capacity manager recovery '
            'and permanent closure. Public template catalog/version/allocation APIs, volumes and full M4-M6 remain unaccepted.')

    def case(self, name):
        self.report['cases'].append(name)
        print(json.dumps({'template_pin_case_passed':name}), flush=True)

    def native_call(self, request, expected=True):
        path = self.root/'pin-native-request.json'
        path.write_text(json.dumps(request), encoding='utf-8'); path.chmod(0o600)
        answer = subprocess.run([str(self.native),'driver-call','--config',str(self.config),
            '--request',str(path)],capture_output=True,timeout=180)
        value = json.loads(answer.stdout)
        assert answer.returncode == (0 if expected else 2) and value['ok'] is expected, value
        return value['data'] if expected else value['error']

    def remember(self, pin):
        matches = [p for p in self.pin_requests if p['version'] == pin['version']]
        assert not matches or matches == [pin]
        if not matches: self.pin_requests.append(copy.deepcopy(pin))

    def pin_call(self, operation, pin):
        if operation in ['rootfs_pin','rootfs_pin_close']: self.remember(pin)
        value = self.native_call(dict(operation=operation,pin=pin))
        assert value['pin'] == pin
        assert value['manifest']['intent']['source']['capture'] == pin['reference']['capture']
        if operation != 'rootfs_pin' or value['phase'] == 'closed': assert not value['content_verified']
        self.report['observations'].setdefault('pin_calls',[]).append(dict(operation=operation,reply=value))
        return value

    def new_pin(self, reference, ordinal):
        version = str(uuid.uuid4())
        body = dict(template=self.template,version=version,source=reference,ordinal=ordinal)
        pin = dict(reference=copy.deepcopy(reference),template=self.template,version=version,
            publication=str(uuid.uuid4()),version_sha256=hashlib.sha256(json.dumps(body,sort_keys=True,separators=(',',':')).encode()).hexdigest())
        self.report['observations'].setdefault('pin_intents',[]).append(dict(pin=pin,normalized_fixture_intent=body))
        return pin

    def pin_files(self):
        return {p.name:digest(p) for p in (self.native_root/'rootfs').glob('pin-*.json')}

    def gc_refused(self, source, snapshot):
        before = self.pin_files()
        record = self.native_root/'rootfs'/('capture-'+snapshot['id']+'.json')
        previous = digest(record)
        error = self.native_call(dict(operation='rootfs_collect',handle=self.handle(source),capture=snapshot['id']),expected=False)
        assert error['code'] == 'invalid_state', error
        assert self.pin_files() == before and digest(record) == previous
        status = self.call(dict(operation='rootfs_inspect',handle=self.handle(source),capture=snapshot['id']))
        assert status['phase'] == 'ready' and status['inspection_verified'] and status['reserved_bytes'] > 0
        disk = (self.native_root/'rootfs'/('capture-'+snapshot['id']+'.disk')).stat()
        self.report['observations'].setdefault('gc_refusals',[]).append(dict(error=error,status=status,
            original_record_sha256=previous,pin_files_sha256=before,
            physical_disk=dict(size_bytes=disk.st_size,inode=disk.st_ino,device=disk.st_dev)))

    def terminate(self, sid):
        before = self.record(sid)
        self.complete(self.client.terminate(sid,str(uuid.uuid4())))
        current = self.client.sandbox(sid); observed = self.manager.observe(before)
        assert current['state'] == 'terminated' and current['cleanup'] == 'complete'
        assert self.record(sid)['phase'] == 'collected' and not any(observed['paths'].values()), observed
        assert all(not p['present'] or p.get('identity_start_matches') is False for p in observed['processes'].values())
        self.report['observations'].setdefault('terminations',[]).append(dict(record=before,observation=observed))

    def restart_targets(self, targets, profiles, phases):
        assert len(targets) == 2 and len(phases) == len(self.pin_requests)
        original = {t['id']:self.record(t['id']) for t in targets}
        inventory = set((self.native_root/'records').glob('*.json'))
        pins = self.pin_files()
        self.stop('worker',hard=True); death = self.manager.hard_kill()
        self.manager.start(); self.start('worker')
        owner = self.manager.owner; previous = death['owner']
        assert death['exit_status'] == -9 and death['actual_process_absent']
        assert owner['epoch'] != previous['epoch'] and owner['process'] != previous['process']
        assert owner['config_sha256'] == previous['config_sha256'] and owner['installation_id'] == previous['installation_id']
        assert owner['recovery']['previous_epoch'] == previous['epoch'] and owner['recovery']['previous_process'] == previous['process']
        assert inventory == set((self.native_root/'records').glob('*.json')) and pins == self.pin_files()
        assert self.client.profiles() == profiles
        recovery = dict(death=death,owner=owner,original_records=original,pin_files_sha256=pins,generations=[],pins=[],
            native_inventory_before=sorted(p.name for p in inventory),
            native_inventory_after=sorted(p.name for p in (self.native_root/'records').glob('*.json')))
        self.report['observations'].setdefault('recoveries',[]).append(recovery)
        for target in targets:
            sid = target['id']; current = self.record(sid); observed = self.manager.observe(current)
            for field in ['owner','process','supervisor','selected_image','restore','rootfs_boot']:
                assert current.get(field) == original[sid].get(field), field
            assert current['phase'] == 'running' and all(observed['paths'].values())
            assert all(p['present'] and p['identity_start_matches'] for p in observed['processes'].values())
            assert observed['processes']['process']['parent_pid'] == current['supervisor']['pid']
            self.check_guest(sid,'A')
            recovery['generations'].append(dict(record=current,observation=observed))
        for pin,phase in zip(self.pin_requests,phases):
            status = self.pin_call('rootfs_pin_inspect',pin)
            assert status['phase'] == phase
            recovery['pins'].append(status)

    def exercise(self):
        ready = self.start('api'); self.endpoint = 'http://'+ready['address']
        self.client = Client(self.endpoint,self.token)
        self.staging.mkdir(mode=0o700)
        run(['mount','-t','tmpfs','-o','size=512m,mode=0700,nr_inodes=128','goldenhoop-'+self.owner,str(self.staging)])
        mounts = [line.split() for line in Path('/proc/self/mountinfo').read_text().splitlines() if line.split()[4] == str(self.staging)]
        assert len(mounts) == 1; self.mount_id = mounts[0][0]; self.initial_free = os.statvfs(self.staging).f_bfree
        preparation = self.prepare(self.source_image('A')); info,image = self.info(preparation)
        cfg = self.cfg = dict(installation_id=ready['installation_id'],data_root=str(self.native_root),artifacts=self.boot,
            supervisor=dict(path=str(self.native),sha256=digest(self.native),size=self.native.stat().st_size),
            image='sha256:'+self.boot['rootfs']['sha256'],
            prepared_images=dict(inventory=self.inventory,max_disk_bytes=256*1024**2,
                disk_budget_bytes=max(2*self.boot['rootfs']['size'],6*256*1024**2),staging_root=str(self.staging),staging_bytes=512*1024**2),
            rootfs=policy(self.builder,self.builder_owner,self.boot['rootfs']['size'],inspector_parent=True),
            max_resources=dict(cpu_millis=2000,memory_bytes=512*1024**2,pids=256),
            capacity=dict(cpu_millis=4000,memory_bytes=6*1024**3,max_vms=2),max_ttl_seconds=600)
        cfg['rootfs']['store']['max_captures'] = 8
        self.config.write_text(json.dumps(cfg),encoding='utf-8'); self.config.chmod(0o600)
        self.manager = Manager(self.native,self.config,cfg); self.manager.start(); self.start('worker')
        profiles = self.client.profiles()
        assert len(profiles) == 1 and profiles[0]['availability'] == 'available'
        assert set(profiles[0]['capabilities']) == {'commands','files','pause','network_isolation','artifacts','rootfs_snapshot','template_startup'}
        probes = [json.loads(p.read_bytes()) for p in (self.native_root/'rootfs-probes').glob('*.json')]
        assert len(probes) == 1 and probes[0]['checked'] and probes[0]['collected'] and probes[0].get('error') is None
        source = self.create(image); self.check_guest(source,'A')
        collected = self.image_call(['collect-image','--id',preparation['id']])
        assert collected['phase'] == 'collected' and collected['provider_cleanup'] == 'complete'
        original = preparation['disk']; prefix = self.blobs/'goldenhoop'/original['installation_id']/'large'/original['id']/original['generation']
        assert not (prefix/'manifest').exists() and not list(prefix.glob('chunk-*'))
        self.report['observations'].update(profiles=profiles,capability_probe=probes[0],preparation=preparation,
            selected_image=info,source=self.record(source),image_gc=collected,original_image_chunks_absent=True,rootfs_policy=cfg['rootfs'])
        self.case('actual_rootfs_probe_and_prepared_source_operate_after_original_image_job_and_chunk_collection')
        self.client.write_file(source,'template-version',b'version-one')
        first = self.capture(source,info)
        self.client.write_file(source,'template-version',b'version-two')
        second = self.capture(source,info)
        captures = self.report['observations']['captures']
        references = [v['status']['reference'] for v in captures]
        assert references[0] != references[1] and captures[0]['native']['manifest']['disk'] != captures[1]['native']['manifest']['disk']
        before = json.loads(os.getxattr(self.native_root/'rootfs','user.goldenhoop.rootfs.store.v1'))
        assert before.get('content_pins') is None
        self.report['observations']['binding_before_pins'] = before
        self.case('two_actual_ready_captures_keep_distinct_immutable_content_and_original_prepared_boot_identity')
        self.template = str(uuid.uuid4())
        first_pin,second_pin,preclosed = [self.new_pin(references[0],i) for i in [1,2,3]]
        for pin in [first_pin,second_pin]:
            status = self.pin_call('rootfs_pin',pin)
            assert status['phase'] == 'held' and status['content_verified']
            assert status['manifest'] == captures[0]['native']['manifest']
        self.pin_call('rootfs_pin_close',preclosed)
        closed = self.pin_call('rootfs_pin',preclosed)
        assert closed['phase'] == 'closed' and not closed['content_verified']
        after = json.loads(os.getxattr(self.native_root/'rootfs','user.goldenhoop.rootfs.store.v1'))
        assert after['content_pins'] == 1
        legacy = copy.deepcopy(after); del legacy['content_pins']; assert legacy == before
        self.report['observations']['binding_with_pins'] = after
        self.case('two_verified_version_holds_and_a_predispatch_closed_key_upgrade_the_durable_store_without_reusing_identity')
        original_pins = self.pin_files(); inventory = set((self.native_root/'records').glob('*.json'))
        refusals = []
        for field in ['template','publication','version_sha256','reference','installation']:
            changed = copy.deepcopy(first_pin)
            if field in ['template','publication']: changed[field] = str(uuid.uuid4())
            elif field == 'version_sha256': changed[field] = 'f'*64
            elif field == 'reference': changed['reference'] = references[1]
            else: changed['reference']['installation'] = str(uuid.uuid4())
            error = self.native_call(dict(operation='rootfs_pin',pin=changed),expected=False)
            assert error['code'] == 'conflict', error
            refusals.append(dict(field=field,error=error,original_pin_files_sha256=original_pins,
                pin_files_sha256=self.pin_files(),native_inventory_before=sorted(p.name for p in inventory),
                native_inventory_after=sorted(p.name for p in (self.native_root/'records').glob('*.json'))))
            assert original_pins == self.pin_files() and inventory == set((self.native_root/'records').glob('*.json'))
        self.report['observations']['immutable_pin_refusals'] = refusals
        self.case('transposed_ready_content_template_publication_digest_and_installation_are_refused_before_reference_or_VM_changes')
        self.gc_refused(source,first)
        self.delete_content(second,source)
        self.gc_refused(source,first)
        self.terminate(source)
        self.report['observations']['source_collected_before_targets'] = True
        self.case('held_versions_block_only_their_original_content_while_unrelated_capture_and_original_source_are_collected')
        targets = [self.restore(first,image,pids) for pids in [48,64]]
        disks = []
        for target in targets:
            sid = target['id']; self.check_guest(sid,'A')
            assert self.client.read_file(sid,'template-version') == b'version-one'
            self.client.write_file(sid,'template-independent',sid.encode())
            metadata = Path(target['record']['artifacts']['rootfs']['path']).stat()
            disks.append(dict(sandbox=sid,device=metadata.st_dev,inode=metadata.st_ino))
        assert len({(d['device'],d['inode']) for d in disks}) == 2
        original_disk = (self.native_root/'rootfs'/('capture-'+first['id']+'.disk')).stat()
        assert (original_disk.st_dev,original_disk.st_ino) not in {(d['device'],d['inode']) for d in disks}
        for target in targets: assert self.client.read_file(target['id'],'template-independent') == target['id'].encode()
        self.report['observations']['target_disks'] = disks
        self.report['observations']['source_snapshot_disk'] = dict(device=original_disk.st_dev,inode=original_disk.st_ino,size_bytes=original_disk.st_size)
        self.gc_refused(source,first)
        self.case('two_fresh_resource_requests_materialize_independent_disks_from_the_pinned_version_without_original_VM_or_image')
        self.restart_targets(targets,profiles,['held','held','closed'])
        for pin in [first_pin,second_pin]:
            status = self.pin_call('rootfs_pin',pin)
            assert status['phase'] == 'held' and status['content_verified']
        self.gc_refused(source,first)
        self.case('manager_and_worker_SIGKILL_at_two_VM_capacity_preserve_original_guests_and_held_logical_version_references')
        assert self.pin_call('rootfs_pin_close',first_pin)['phase'] == 'closed'
        self.gc_refused(source,first)
        assert self.pin_call('rootfs_pin_close',second_pin)['phase'] == 'closed'
        self.delete_content(first,source)
        for target in targets:
            assert self.client.read_file(target['id'],'template-version') == b'version-one'
            assert self.client.read_file(target['id'],'template-independent') == target['id'].encode()
            self.check_guest(target['id'],'A')
        self.case('retiring_one_version_keeps_content_held_until_the_second_closes_and_physical_GC_preserves_both_independent_guests')
        for pin in [first_pin,second_pin,preclosed]:
            status = self.pin_call('rootfs_pin',pin)
            assert status['phase'] == 'closed' and not status['content_verified']
        unused = self.new_pin(references[0],4); before = self.pin_files()
        error = self.native_call(dict(operation='rootfs_pin',pin=unused),expected=False)
        assert error['code'] == 'invalid_state' and before == self.pin_files(), error
        assert self.pin_call('rootfs_pin_close',unused)['phase'] == 'closed'
        assert self.pin_call('rootfs_pin',unused)['phase'] == 'closed'
        retry = self.root/'template-pin-cli-retry.json'; retry.write_text(json.dumps(targets[0]['request']),encoding='utf-8'); retry.chmod(0o600)
        environment = dict(os.environ,GOLDENHOOP_ENDPOINT=self.endpoint,GOLDENHOOP_API_TOKEN=self.token,
            DOCKER_HOST='unix:///var/empty/goldenhoop-no-docker.sock')
        response = subprocess.run([str(self.cli),'snapshots','restore',first['id'],'--request',str(retry),
            '--idempotency-key',targets[0]['key'],'--no-wait'],env=environment,capture_output=True,check=True,timeout=45)
        cli = json.loads(response.stdout)
        assert cli['sandbox']['id'] == targets[0]['id'] and cli['operation']['id'] == targets[0]['reply']['operation']['id']
        try: self.client.restore_snapshot(first['id'],targets[0]['request'],str(uuid.uuid4()))
        except ApiError as failure: assert failure.code == 'invalid_state', failure
        else: raise AssertionError('collected rootfs source admitted a new allocation')
        self.report['observations'].update(post_gc_new_pin_refusal=error,post_gc_cli_retry=cli)
        self.case('closed_and_never_dispatched_version_keys_remain_spent_after_GC_while_exact_SDK_and_Rust_CLI_target_retry_survives')
        self.restart_targets(targets,profiles,['closed']*4)
        self.case('a_second_full_capacity_recovery_retains_all_permanent_pin_closures_and_both_original_independent_guests_after_content_GC')
        for target in targets: self.terminate(target['id'])
        self.free_staging(); self.report['result'] = 'passed'

    def free_staging(self):
        assert not self.collection_errors, 'preserve original diagnostics while pin/content collection is unconfirmed'
        return super().free_staging()

    def cleanup(self):
        if self.manager:
            try:
                self.stop('worker'); self.manager.ensure_collection_owner()
                for pin in self.pin_requests:
                    assert self.pin_call('rootfs_pin_close',pin)['phase'] == 'closed'
                self.report['observations']['pins_after_final_collection'] = [self.pin_call('rootfs_pin_inspect',p) for p in self.pin_requests]
                error = self.manager.close(); assert not error, error
                self.report['observations']['rootfs_final_collection'] = collect_rootfs(self.cfg,self.manager,self.native,self.config,self.fixture)
            except Exception as error: self.collection_errors.append(str(error))
        Images.cleanup(self)
        if self.collection_errors:
            self.report.update(result='failed',cleanup='unknown'); self.report.setdefault('cleanup_errors',[]).extend(self.collection_errors)
        elif self.report['result'] == 'passed' and self.report['cleanup'] == 'complete':
            collection = self.report['observations']['rootfs_final_collection']
            assert len(collection['generations']) == 6 and len(collection['references']['references']) == 3
            assert len(collection['content']['disks']) == 3
            assert len(self.report['observations']['pins_after_final_collection']) == 4
            assert all(p['phase'] == 'closed' and not p['content_verified'] for p in self.report['observations']['pins_after_final_collection'])
            self.case('all_original_native_generations_logical_version_holds_content_references_and_provider_objects_are_positively_collected')


def suite(control,cli,native,images,boot,fixture,source_base,builder,builder_owner):
    contract = Contract(control,cli,native,images,boot,fixture,source_base,builder,builder_owner)
    try:
        contract.initialize(); contract.exercise()
    except Exception as error:
        contract.report.update(result='failed',error=str(error),traceback=traceback.format_exc())
    finally:
        try: contract.cleanup()
        except Exception as error:
            contract.report.update(result='failed',cleanup='unknown',cleanup_error=str(error),cleanup_traceback=traceback.format_exc())
    return contract.report
