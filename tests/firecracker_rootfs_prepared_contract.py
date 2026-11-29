"""Actual prepared-origin rootfs lifecycle; Rust owns every product effect."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import time
import traceback
import uuid

from goldenhoop import ApiError, Client, Command
from firecracker_guest_contract import digest, run
from firecracker_image_placement_contract import Contract as Images
from firecracker_manager_fixture import Manager
from firecracker_rootfs_producer_contract import policy
from firecracker_rootfs_public_contract import collect as collect_rootfs

GUEST_CONFIG = b'{"control_port":52,"pids":256}\n'


class Contract(Images):
    def __init__(self, *args):
        super().__init__(*args)
        self.cfg = None
        self.report['scope'] = ('Actual prepared-origin rootfs capture after original image GC, independent '
            'fresh boots, recapture, content GC and same-generation recovery; prepared memory '
            'continuation, templates, volumes and full M4-M6 remain unaccepted')

    def complete(self, operation):
        result = self.client.wait_operation(operation['id'], timeout=160)
        assert result['state'] == 'succeeded', result
        return result

    def call(self, request):
        path = self.root/'rootfs-native-request.json'
        path.write_text(json.dumps(request), encoding='utf-8'); path.chmod(0o600)
        answer = subprocess.run([str(self.native), 'driver-call', '--config', str(self.config),
            '--request', str(path)], capture_output=True, timeout=180)
        value = json.loads(answer.stdout)
        assert answer.returncode == 0 and value['ok'], value
        return value['data']

    def handle(self, sid):
        owner = self.record(sid)['owner']
        return dict(sandbox_id=sid, profile='local-firecracker',
            backend_ref='fc1:'+owner['installation_id']+':'+owner['generation'])

    def check_origin(self, native_manifest, info):
        assert native_manifest['barrier']['format'] == 2
        assert native_manifest['barrier']['task_ownership'] == dict(
            protocol=1, rooted_cgroup2=True, max_parallel_commands=4)
        origin = native_manifest['intent']['origin']
        ref = info['reference']
        assert origin == dict(kind='prepared', image=ref['id'], generation=ref['generation'],
            manifest_sha256=ref['manifest_sha256'], disk=info['manifest']['disk']), origin
        assert native_manifest['intent']['boot']['guest_config'] == dict(
            sha256=hashlib.sha256(GUEST_CONFIG).hexdigest(), size_bytes=len(GUEST_CONFIG))
        assert native_manifest['intent']['boot']['workload_pids'] == 256
        assert native_manifest['intent']['boot']['guest_config'] != self.cfg['rootfs']['guest_config']

    def capture(self, sid, info):
        admitted = self.client.create_snapshot(sid, {'kind':'rootfs'}, str(uuid.uuid4()))
        self.complete(admitted['operation'])
        snapshot = self.client.snapshot(admitted['snapshot']['id'])
        assert snapshot['state'] == 'ready' and snapshot['kind'] == 'rootfs', snapshot
        assert snapshot['manifest']['image_digest'] == self.client.sandbox(sid)['image']
        meta = json.loads((self.native_root/'rootfs'/('capture-'+snapshot['id']+'.json')).read_bytes())
        self.check_origin(meta['manifest'], info)
        assert meta['inspection_job']['phase'] == 'collected' and meta['inspection_job']['result']['passed']
        status = self.call(dict(operation='rootfs_inspect', handle=self.handle(sid), capture=snapshot['id']))
        assert status['phase'] == 'ready' and status['source_released'] and status['inspection_verified']
        self.report['observations'].setdefault('captures', []).append(dict(
            source=sid, snapshot=snapshot, native=meta, status=status))
        return snapshot

    def restore(self, snapshot, image, pids):
        target = self.spec(image); target['resources']['pids'] = pids
        request = {'target':target}; key = str(uuid.uuid4())
        reply = self.client.restore_snapshot(snapshot['id'], request, key)
        sid = reply['sandbox']['id']; self.sandboxes.append(sid)
        assert reply['executions'] == [], reply
        self.complete(reply['operation'])
        actual = self.client.sandbox(sid)
        assert actual['state'] == 'running' and actual['image'] == image and actual['resources'] == target['resources']
        record = self.record(sid)
        assert record['phase'] == 'running' and record['resources']['pids'] == pids
        assert record['rootfs_boot']['manifest']['intent']['boot']['workload_pids'] == 256
        task_mode = self.call(dict(operation='rpc', handle=self.handle(sid), request=dict(method='task_ownership')))
        assert task_mode == dict(status='success', data=dict(kind='task_ownership',
            value=dict(protocol=1, rooted_cgroup2=True, max_parallel_commands=4))), task_mode
        result = dict(id=sid, request=request, key=key, reply=reply, record=record, snapshot=snapshot['id'], task_ownership=task_mode)
        self.report['observations'].setdefault('targets', []).append(result)
        return result

    def delete_content(self, snapshot, source):
        self.complete(self.client.delete_snapshot(snapshot['id'], str(uuid.uuid4())))
        value = self.client.snapshot(snapshot['id'])
        assert value['state'] == 'collected' and value['cleanup'] == 'complete', value
        # inspect projects metadata; idempotent collect re-observes physical absence.
        status = self.call(dict(operation='rootfs_collect', handle=self.handle(source), capture=snapshot['id']))
        assert status['phase'] == 'collected' and status['disk_absent'] and status['reserved_bytes'] == 0
        self.report['observations'].setdefault('content_gc', []).append(status)

    def exercise(self):
        ready = self.start('api')
        self.client = Client('http://'+ready['address'], self.token)
        self.staging.mkdir(mode=0o700)
        run(['mount','-t','tmpfs','-o','size=512m,mode=0700,nr_inodes=128',
             'goldenhoop-'+self.owner,str(self.staging)])
        mounts = [line.split() for line in Path('/proc/self/mountinfo').read_text().splitlines()
                  if line.split()[4] == str(self.staging)]
        assert len(mounts) == 1; self.mount_id = mounts[0][0]
        self.initial_free = os.statvfs(self.staging).f_bfree
        preparations = [self.prepare(self.source_image(marker)) for marker in ['A','B']]
        selected = [self.info(value) for value in preparations]
        cfg = self.cfg = dict(installation_id=ready['installation_id'], data_root=str(self.native_root),
            artifacts=self.boot, supervisor=dict(path=str(self.native), sha256=digest(self.native), size=self.native.stat().st_size),
            image='sha256:'+self.boot['rootfs']['sha256'],
            prepared_images=dict(inventory=self.inventory, max_disk_bytes=256*1024**2,
                disk_budget_bytes=max(2*self.boot['rootfs']['size'], 6*256*1024**2),
                staging_root=str(self.staging), staging_bytes=512*1024**2),
            rootfs=policy(self.builder, self.builder_owner, self.boot['rootfs']['size'], inspector_parent=True),
            max_resources=dict(cpu_millis=2000, memory_bytes=512*1024**2, pids=256),
            capacity=dict(cpu_millis=4000, memory_bytes=6*1024**3, max_vms=4), max_ttl_seconds=600)
        cfg['rootfs']['store']['max_captures'] = 8
        self.config.write_text(json.dumps(cfg), encoding='utf-8'); self.config.chmod(0o600)
        self.manager = Manager(self.native, self.config, cfg); self.manager.start(); self.start('worker')
        profiles = self.client.profiles()
        assert len(profiles) == 1 and profiles[0]['availability'] == 'available'
        assert set(profiles[0]['capabilities']) == {'commands','files','pause','network_isolation','artifacts','rootfs_snapshot','template_startup'}
        probes = [json.loads(p.read_bytes()) for p in (self.native_root/'rootfs-probes').glob('*.json')]
        assert len(probes) == 1 and probes[0]['checked'] and probes[0]['collected']
        task_probe = probes[0]['startup']
        assert probes[0]['format'] == 2 and task_probe['checked'] and task_probe['error'] is None
        assert len(task_probe['boot_sha256']) == 64
        assert len({probes[0]['target_execution'], task_probe['resident'], task_probe['cancelled'], task_probe['ordinary']}) == 4
        self.report['observations'].update(profiles=profiles, capability_probe=probes[0],
            preparations=preparations, selected_images=[v[0] for v in selected], builder_image_id=self.builder,
            rootfs_policy=cfg['rootfs'], installation_id=cfg['installation_id'])
        sources = [self.create(image) for info, image in selected]
        for sid, marker in zip(sources, ['A','B']): self.check_guest(sid, marker)
        records = [self.record(sid) for sid in sources]
        assert records[0]['selected_image'] != records[1]['selected_image']
        assert records[0]['owner']['generation'] != records[1]['owner']['generation']
        self.report['observations']['sources'] = records
        self.report['cases'].append('two_actual_runsc_prepared_images_have_distinct_pinned_origins_and_source_VM_generations')
        collected = []
        for preparation in preparations:
            result = self.image_call(['collect-image','--id',preparation['id']])
            assert result['phase'] == 'collected' and result['provider_cleanup'] == 'complete'
            reference = preparation['disk']
            prefix = self.blobs/'goldenhoop'/reference['installation_id']/'large'/reference['id']/reference['generation']
            assert not (prefix/'manifest').exists() and not list(prefix.glob('chunk-*'))
            collected.append(dict(preparation=preparation['id'], result=result, original_chunks_absent=True))
        self.create(selected[0][1], expected={'invalid_request'})
        for sid, marker in zip(sources, ['A','B']): self.check_guest(sid, marker)
        self.report['observations']['image_gc'] = collected
        self.report['cases'].append('original_image_jobs_and_chunks_are_collected_new_consumers_refused_and_both_source_VMs_still_operate')
        executions = []
        for sid in sources:
            script = ("import os,time;from pathlib import Path;p=Path('/workspace/origin-counter');q=p.with_suffix('.next')\n"
                      "for n in range(100000):\n"
                      " with q.open('w') as f:f.write(str(n));f.flush();os.fsync(f.fileno())\n"
                      " os.replace(q,p);time.sleep(.05)\n")
            execution = self.client.start(sid, Command(['python3','-c',script], timeout_seconds=480, max_output_bytes=128), str(uuid.uuid4()))
            executions.append(execution['id'])
            until = time.monotonic()+20
            while True:
                try:
                    if int(self.client.read_file(sid,'origin-counter')) >= 2: break
                except ApiError as error: assert error.code == 'not_found', error
                assert time.monotonic() < until; time.sleep(.05)
        captures = [self.capture(sid, info) for sid, (info, image) in zip(sources, selected)]
        counters = [int(self.client.read_file(sid,'origin-counter')) for sid in sources]
        time.sleep(.2)
        assert all(int(self.client.read_file(sid,'origin-counter')) > n for sid,n in zip(sources,counters))
        self.report['observations']['source_executions'] = executions
        self.report['cases'].append('rootfs_capture_after_original_image_GC_pins_prepared_origin_and_exact_builder_guest_config_while_source_writers_continue')
        wrong = {'target':self.spec(selected[1][1])}
        before = set((self.native_root/'records').glob('*.json'))
        references = set((self.native_root/'rootfs').glob('boot-*.json'))
        try: self.client.restore_snapshot(captures[0]['id'], wrong, str(uuid.uuid4()))
        except ApiError as error:
            assert error.status == 409 and error.code == 'conflict', error
            self.report['observations']['cross_image_refusal'] = dict(status=error.status, code=error.code, native_inventory_unchanged=True)
        else: raise AssertionError('cross-image restoration was admitted')
        assert before == set((self.native_root/'records').glob('*.json'))
        assert references == set((self.native_root/'rootfs').glob('boot-*.json'))
        self.report['cases'].append('cross_image_rootfs_restore_is_refused_before_any_native_allocation_or_boot_reference')
        targets = [self.restore(snapshot,image,pids) for snapshot,(info,image),pids in zip(captures,selected,[48,64])]
        for target, (info,image), marker in zip(targets,selected,['A','B']):
            sid = target['id']; self.check_origin(target['record']['rootfs_boot']['manifest'],info)
            frozen = self.client.read_file(sid,'origin-counter'); time.sleep(.2)
            assert self.client.read_file(sid,'origin-counter') == frozen
            target['frozen_counter'] = frozen.decode()
            self.check_guest(sid,marker)
            self.client.write_file(sid,'independent-origin',sid.encode())
        self.report['cases'].append('two_fresh_targets_accept_distinct_task_limits_without_retained_executions_or_original_counter_writers')
        for snapshot, source in zip(captures,sources): self.delete_content(snapshot,source)
        recaptured = self.capture(targets[0]['id'], selected[0][0])
        old_target = targets[0]['id']
        self.complete(self.client.terminate(old_target,str(uuid.uuid4())))
        stopped = self.client.sandbox(old_target)
        assert stopped['state'] == 'terminated' and stopped['cleanup'] == 'complete'
        absence = self.manager.observe(self.record(old_target))
        assert not any(absence['paths'].values()) and all(not p['present'] or not p.get('identity_start_matches') for p in absence['processes'].values())
        replacement = self.restore(recaptured, selected[0][1], 72)
        self.check_origin(replacement['record']['rootfs_boot']['manifest'],selected[0][0])
        assert self.client.read_file(replacement['id'],'independent-origin') == old_target.encode()
        self.check_guest(replacement['id'],'A')
        self.report['observations']['recapture'] = dict(snapshot=recaptured, old_target=old_target,
            original_target_absent=absence, replacement=replacement)
        self.report['cases'].append('recapture_of_an_independent_target_after_parent_content_GC_preserves_original_prepared_identity_and_boots_a_new_resource_request')
        self.delete_content(recaptured,old_target)
        repeated = self.client.restore_snapshot(recaptured['id'],replacement['request'],replacement['key'])
        assert repeated['sandbox']['id'] == replacement['id']
        try: self.client.restore_snapshot(recaptured['id'],replacement['request'],str(uuid.uuid4()))
        except ApiError as error: assert error.code == 'invalid_state', error
        else: raise AssertionError('collected rootfs content admitted another independent copy')
        self.report['cases'].append('recaptured_content_GC_preserves_live_independent_target_and_exact_retry_but_refuses_a_new_copy')
        live = sources+[targets[1]['id'], replacement['id']]
        original = {sid:self.record(sid) for sid in live}
        inventory = set((self.native_root/'records').glob('*.json'))
        source_before = {}
        for sid, eid in zip(sources, executions):
            execution = self.client.execution(eid)
            assert execution['sandbox_id'] == sid and execution['state'] == 'running' and execution['started_at']
            marker = uuid.uuid4().hex.encode()
            self.client.write_file(sid,'recovery-marker',marker)
            source_before[sid] = dict(execution=execution,
                counter=int(self.client.read_file(sid,'origin-counter')), marker=marker.decode())
        self.stop('worker',hard=True); death = self.manager.hard_kill()
        self.manager.start(); self.start('worker')
        assert self.client.profiles() == profiles
        assert inventory == set((self.native_root/'records').glob('*.json')), 'recovery allocated an extra VM at full capacity'
        recovered = []; source_recovery = []
        self.report['observations']['recovery'] = dict(death=death, current_owner=self.manager.diagnostics(),
            generations=recovered, source_before=source_before, source_recovery=source_recovery)
        for sid, marker in zip(live,['A','B','B','A']):
            current = self.record(sid)
            for field in ['owner','process','supervisor','selected_image','rootfs_boot']:
                assert current.get(field) == original[sid].get(field), field
            if sid in source_before:
                # A source already occupies its sandbox's serialized command slot.
                # Observe that same job and file RPCs instead of queuing another Start.
                before = source_before[sid]; until = time.monotonic()+15
                while True:
                    counter = int(self.client.read_file(sid,'origin-counter'))
                    if counter > before['counter']: break
                    assert time.monotonic() < until, 'original source writer stopped after manager recovery'
                    time.sleep(.05)
                assert self.client.read_file(sid,'recovery-marker') == before['marker'].encode()
                execution = self.client.execution(before['execution']['id'])
                for field in ['id','sandbox_id','started_at']:
                    assert execution[field] == before['execution'][field], field
                assert execution['state'] == 'running'
                source_recovery.append(dict(sandbox=sid, counter=counter, execution=execution,
                    marker=before['marker'], original_execution_continued=True))
            else:
                self.check_guest(sid,marker)
            recovered.append(dict(record=current, observation=self.manager.observe(current)))
        assert self.client.restore_snapshot(recaptured['id'],replacement['request'],replacement['key'])['sandbox']['id'] == replacement['id']
        self.report['cases'].append('manager_and_worker_SIGKILL_at_four_VM_capacity_preserve_all_original_generations_without_original_image_or_capture_content')
        self.free_staging()
        self.report['result'] = 'passed'

    def cleanup(self):
        errors = []
        if self.manager:
            try:
                self.stop('worker')
                error = self.manager.close()
                assert not error, error
                self.report['observations']['rootfs_final_collection'] = collect_rootfs(
                    self.cfg,self.manager,self.native,self.config,self.fixture)
            except Exception as error: errors.append('original rootfs collection: '+str(error))
        super().cleanup()
        if errors:
            self.report.update(result='failed',cleanup='unknown')
            self.report.setdefault('cleanup_errors',[]).extend(errors)
        elif self.report['cleanup'] == 'complete' and self.report['result'] == 'passed':
            collection = self.report['observations']['rootfs_final_collection']
            assert collection['result'] == 'passed'
            assert len(collection['generations']) == 8 and len(collection['references']['references']) == 4
            self.report['cases'].append('all_original_native_generations_provider_objects_content_and_four_target_references_are_positively_collected')


def suite(control,native,images,boot,fixture,source_base,builder,builder_owner):
    contract = Contract(control,native,images,boot,fixture,source_base,builder,builder_owner)
    try:
        contract.initialize(); contract.exercise()
    except Exception as error:
        contract.report.update(result='failed',error=str(error),traceback=traceback.format_exc())
    finally:
        try: contract.cleanup()
        except Exception as error:
            contract.report.update(result='failed',cleanup='unknown',cleanup_error=str(error),cleanup_traceback=traceback.format_exc())
    return contract.report
