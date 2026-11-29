"""Actual prepared RAM continuation, original-image GC and disk recapture."""
import base64
import copy
import datetime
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
from firecracker_memory_public_contract import check_reconnection
from firecracker_rootfs_prepared_contract import Contract as Rootfs, GUEST_CONFIG
from firecracker_rootfs_producer_contract import policy
from firecracker_rootfs_public_contract import collect as collect_rootfs


class Contract(Rootfs):
    def __init__(self, control, cli, native, images, *args):
        super().__init__(control, native, images, *args)
        self.cli = cli
        self.collection_errors = []
        self.report['scope'] = ('Actual direct and rootfs-derived prepared memory continuation after original '
            'image/content GC, positive source collection, single-use restoration, retained RAM executions, '
            'manager recovery and later rootfs recapture. Full combined M4-M6 remains unaccepted.')

    def case(self, name):
        self.report['cases'].append(name)
        print(json.dumps({'prepared_memory_case_passed': name}), flush=True)

    def native_call(self, value, expected=True):
        path = self.root/'memory-native-request.json'
        path.write_text(json.dumps(value), encoding='utf-8'); path.chmod(0o600)
        result = subprocess.run([str(self.native), 'driver-call', '--config', str(self.config),
            '--request', str(path)], capture_output=True, timeout=180)
        reply = json.loads(result.stdout)
        assert result.returncode == (0 if expected else 2) and reply['ok'] is expected, reply
        return reply['data'] if expected else reply['error']

    def terminate(self, sid):
        before = self.record(sid)
        self.complete(self.client.terminate(sid, str(uuid.uuid4())))
        current = self.client.sandbox(sid)
        observed = self.manager.observe(before)
        assert current['state'] == 'terminated' and current['cleanup'] == 'complete', current
        assert self.record(sid)['phase'] == 'collected' and not any(observed['paths'].values()), observed
        assert all(not p['present'] or p.get('identity_start_matches') is False for p in observed['processes'].values()), observed
        self.report['observations'].setdefault('terminations', []).append(dict(record=before, observation=observed))
        return before

    def output(self, eid, first_line=False):
        events = []; raw = b''
        stream = self.client.events(eid, _deadline=time.monotonic()+30)
        try:
            for event in stream:
                assert event['execution_id'] == eid
                events.append(event)
                if event['kind'] == 'stdout':
                    assert event['data']['encoding'] == 'base64'
                    raw += base64.b64decode(event['data']['data'], validate=True)
                if first_line and b'\n' in raw: break
        finally:
            stream.close()
            self.report['observations'].setdefault('outputs', {}).setdefault(eid, []).append(
                dict(events=events, stdout_base64=base64.b64encode(raw).decode()))
        return raw

    def running(self, eid):
        until = time.monotonic()+20
        while True:
            execution = self.client.execution(eid)
            if execution['state'] == 'running' and execution['started_at']: return execution
            assert execution['state'] not in ['succeeded','failed','cancelled','timed_out'], execution
            assert time.monotonic() < until; time.sleep(.05)

    def start_ram(self, sid):
        program = ("import os,time\nfrom pathlib import Path\n"
            "token=os.urandom(32).hex()\n"
            "with Path('/workspace/memory-once').open('a') as f:f.write('once')\n"
            "print(token,flush=True)\np=Path('/workspace/memory-counter');q=p.with_suffix('.next');n=0\n"
            "while not Path('/workspace/memory-release').exists():\n"
            " n+=1\n with q.open('w') as f:f.write(str(n));f.flush();os.fsync(f.fileno())\n"
            " os.replace(q,p);time.sleep(.05)\n"
            "print('resumed:'+token,flush=True)\n"
            "while not Path('/workspace/memory-finish').exists():time.sleep(.05)\nprint('done',flush=True)\n")
        admitted = self.client.start(sid, Command(['python3','-c',program], timeout_seconds=480,
            max_output_bytes=2048), str(uuid.uuid4()))
        token = self.output(admitted['id'], first_line=True).decode().strip()
        assert len(token) == 64 and len(bytes.fromhex(token)) == 32
        execution = self.running(admitted['id']); until = time.monotonic()+20
        while True:
            try:
                if int(self.client.read_file(sid,'memory-counter')) >= 2: break
            except ApiError as error: assert error.code == 'not_found', error
            assert time.monotonic() < until; time.sleep(.05)
        return dict(source=sid, execution=execution, token=token, program_sha256=hashlib.sha256(program.encode()).hexdigest())

    def memory_capture(self, ram, info):
        sid = ram['source']
        admitted = self.client.create_snapshot(sid, {'kind':'memory_and_disk'}, str(uuid.uuid4()))
        self.complete(admitted['operation'])
        snapshot = self.client.snapshot(admitted['snapshot']['id'])
        assert snapshot['state'] == 'ready' and snapshot['kind'] == 'memory_and_disk'
        status = self.native_call(dict(operation='checkpoint_inspect', capture=snapshot['id']))
        manifest = status['manifest']; ref = info['reference']
        assert status['phase'] == 'ready' and status['content_verified']
        assert manifest['rootfs_origin'] == dict(kind='prepared', image=ref['id'], generation=ref['generation'],
            manifest_sha256=ref['manifest_sha256'], disk=info['manifest']['disk'])
        assert manifest['disk']['size_bytes'] == info['manifest']['disk']['size_bytes']
        assert manifest['disk']['sha256'] != info['manifest']['disk']['sha256']
        result = dict(ram=ram, snapshot=snapshot, status=status, source_record=self.record(sid))
        self.report['observations'].setdefault('memory_captures', []).append(result)
        self.terminate(sid)
        return result

    def memory_restore(self, captured, spec):
        request = dict(target=copy.deepcopy(spec)); key = str(uuid.uuid4())
        reply = self.client.restore_snapshot(captured['snapshot']['id'], request, key)
        sid = reply['sandbox']['id']; self.sandboxes.append(sid)
        assert len(reply['executions']) == 1 and reply['executions'][0]['source_execution_id'] == captured['ram']['execution']['id'], reply
        eid = reply['executions'][0]['execution']['id']
        assert eid != captured['ram']['execution']['id'] and sid != captured['ram']['source']
        self.complete(reply['operation']); current = self.record(sid)
        binding = current['restore']
        assert current.get('selected_image') is None and current.get('rootfs_boot') is None
        assert binding['source_manifest'] == captured['status']['manifest']
        assert binding['intent']['reference'] == captured['status']['reference']
        assert binding['intent']['rootfs_origin'] == captured['status']['manifest']['rootfs_origin']
        assert binding['prepared_boot']['guest_config'] == dict(sha256=hashlib.sha256(GUEST_CONFIG).hexdigest(), size_bytes=len(GUEST_CONFIG))
        assert binding['prepared_boot']['workload_pids'] == 256 and current['resources'] == spec['resources']
        assert current['owner']['generation'] != captured['source_record']['owner']['generation']
        execution = self.running(eid)
        assert execution['sandbox_id'] == sid and execution['started_at'] == captured['ram']['execution']['started_at']
        assert self.client.read_file(sid,'memory-once') == b'once'
        result = dict(id=sid, execution=eid, request=request, key=key, reply=reply, record=current, capture=captured)
        self.report['observations'].setdefault('memory_targets', []).append(result)
        return result

    def memory_delete(self, captured):
        identity = captured['snapshot']['id']
        self.complete(self.client.delete_snapshot(identity, str(uuid.uuid4())))
        snapshot = self.client.snapshot(identity)
        assert snapshot['state'] == 'collected' and snapshot['cleanup'] == 'complete'
        native = self.native_call(dict(operation='checkpoint_collect', capture=identity))
        assert native['objects_absent'] and native['reserved_bytes'] == 0
        self.report['observations'].setdefault('memory_gc', []).append(native)

    def exercise(self):
        ready = self.start('api'); self.endpoint = 'http://'+ready['address']
        self.client = Client(self.endpoint, self.token)
        self.staging.mkdir(mode=0o700)
        run(['mount','-t','tmpfs','-o','size=512m,mode=0700,nr_inodes=128','goldenhoop-'+self.owner,str(self.staging)])
        mounts = [line.split() for line in Path('/proc/self/mountinfo').read_text().splitlines() if line.split()[4] == str(self.staging)]
        assert len(mounts) == 1; self.mount_id = mounts[0][0]; self.initial_free = os.statvfs(self.staging).f_bfree
        preparations = [self.prepare(self.source_image(marker)) for marker in ['A','B']]
        selected = [self.info(value) for value in preparations]
        cfg = self.cfg = dict(installation_id=ready['installation_id'], data_root=str(self.native_root), artifacts=self.boot,
            supervisor=dict(path=str(self.native), sha256=digest(self.native), size=self.native.stat().st_size),
            image='sha256:'+self.boot['rootfs']['sha256'],
            prepared_images=dict(inventory=self.inventory, max_disk_bytes=256*1024**2,
                disk_budget_bytes=max(2*self.boot['rootfs']['size'], 6*256*1024**2), staging_root=str(self.staging), staging_bytes=512*1024**2),
            checkpoints=dict(max_bytes=8*1024**3, max_checkpoints=4),
            rootfs=policy(self.builder,self.builder_owner,self.boot['rootfs']['size'],inspector_parent=True),
            max_resources=dict(cpu_millis=2000,memory_bytes=512*1024**2,pids=256),
            capacity=dict(cpu_millis=4000,memory_bytes=6*1024**3,max_vms=2),max_ttl_seconds=600)
        cfg['rootfs']['store']['max_captures'] = 8
        self.config.write_text(json.dumps(cfg),encoding='utf-8'); self.config.chmod(0o600)
        self.manager = Manager(self.native,self.config,cfg); self.manager.start(); self.start('worker')
        profiles = self.client.profiles()
        assert len(profiles) == 1 and profiles[0]['availability'] == 'available'
        assert set(profiles[0]['capabilities']) == {'commands','files','pause','network_isolation','artifacts','memory_snapshot','rootfs_snapshot','template_startup'}
        proofs = {}
        for kind in ['memory','rootfs']:
            values = [json.loads(p.read_bytes()) for p in (self.native_root/(kind+'-probes')).glob('*.json')]
            assert len(values) == 1 and values[0]['checked'] and values[0]['collected'] and values[0].get('error') is None
            proofs[kind] = values[0]
        sources = [self.create(image) for info,image in selected]
        records = [self.record(sid) for sid in sources]
        assert records[0]['selected_image'] == selected[0][0] and records[1]['selected_image'] == selected[1][0]
        assert records[0]['selected_image'] != records[1]['selected_image']
        assert records[0]['owner']['generation'] != records[1]['owner']['generation']
        self.check_guest(sources[1],'B')
        self.report['observations'].update(profiles=profiles, capability_probes=proofs, preparations=preparations,
            selected_images=[v[0] for v in selected], sources=records, rootfs_policy=cfg['rootfs'])
        self.case('actual_memory_and_rootfs_probes_precede_two_distinct_prepared_sources')
        image_gc = []
        for preparation in preparations:
            result = self.image_call(['collect-image','--id',preparation['id']])
            assert result['phase'] == 'collected' and result['provider_cleanup'] == 'complete'
            reference = preparation['disk']; prefix = self.blobs/'goldenhoop'/reference['installation_id']/'large'/reference['id']/reference['generation']
            assert not (prefix/'manifest').exists() and not list(prefix.glob('chunk-*'))
            image_gc.append(dict(result=result, original_chunks_absent=True))
        self.create(selected[0][1],expected={'invalid_request'})
        self.report['observations']['image_gc'] = image_gc
        self.case('original_image_jobs_and_chunks_are_collected_and_new_ordinary_consumers_are_refused')
        parent = self.capture(sources[1],selected[1][0]); self.terminate(sources[1])
        derived = self.restore(parent,selected[1][1],64); self.delete_content(parent,sources[1])
        self.report['observations']['derived_source'] = derived
        self.case('rootfs_derived_prepared_source_boots_after_original_source_and_parent_content_collection')
        specs = [self.spec(selected[0][1]),copy.deepcopy(derived['request']['target'])]
        rams = [self.start_ram(sid) for sid in [sources[0],derived['id']]]
        captures = [self.memory_capture(ram,info) for ram,(info,image) in zip(rams,selected)]
        self.case('direct_and_rootfs_derived_memory_captures_pin_original_prepared_identity_and_require_positive_source_absence')
        before = set((self.native_root/'records').glob('*.json'))
        wrong = dict(target=copy.deepcopy(specs[0])); wrong['target']['image'] = selected[1][1]
        try: self.client.restore_snapshot(captures[0]['snapshot']['id'],wrong,str(uuid.uuid4()))
        except ApiError as error: assert error.status == 409 and error.code == 'conflict', error
        else: raise AssertionError('cross-image public memory restoration was admitted')
        now = datetime.datetime.now(datetime.timezone.utc); target = copy.deepcopy(self.client.sandbox(sources[0]))
        target.update(id=str(uuid.uuid4()),image=selected[1][1],state='pending',desired_state='running',cleanup='pending',
            created_at=now.isoformat(),expires_at=(now+datetime.timedelta(seconds=600)).isoformat(),observed_at=None,reason=None)
        native_request = copy.deepcopy(wrong['target']); native_request['required_capabilities'] = ['commands','files']
        crossed = self.native_call(dict(operation='checkpoint_restore', restore=dict(sandbox=target,request=native_request,
            reference=captures[0]['status']['reference'],restoration=str(uuid.uuid4()),expected_source=self.handle(sources[0]))),expected=False)
        assert crossed['code'] == 'conflict' and before == set((self.native_root/'records').glob('*.json'))
        assert self.native_call(dict(operation='checkpoint_inspect',capture=captures[0]['snapshot']['id'])).get('restoration') is None
        self.report['observations']['cross_image_refusal'] = dict(public_status=409, public_code='conflict',native=crossed,
            native_inventory_unchanged=True,restoration_claim_absent=True)
        self.case('public_and_native_cross_image_requests_fail_before_target_allocation_or_single_use_claim')
        targets = [self.memory_restore(captured,spec) for captured,spec in zip(captures,specs)]
        retry = self.root/'memory-cli-restore.json'; retry.write_text(json.dumps(targets[0]['request']),encoding='utf-8'); retry.chmod(0o600)
        environment = dict(os.environ,GOLDENHOOP_ENDPOINT=self.endpoint,GOLDENHOOP_API_TOKEN=self.token,
            DOCKER_HOST='unix:///var/empty/goldenhoop-no-docker.sock')
        response = subprocess.run([str(self.cli),'snapshots','restore',captures[0]['snapshot']['id'],'--request',str(retry),
            '--idempotency-key',targets[0]['key'],'--no-wait'],env=environment,capture_output=True,check=True,timeout=45)
        cli = json.loads(response.stdout)
        assert cli['sandbox']['id'] == targets[0]['id'] and cli['operation']['id'] == targets[0]['reply']['operation']['id']
        self.report['observations']['cli_retry'] = cli
        self.case('two_new_VMMs_restore_exact_resources_sealed_boots_and_retained_executions_with_SDK_and_CLI_retry')
        original = {v['id']:self.record(v['id']) for v in targets}
        counters = {v['id']:int(self.client.read_file(v['id'],'memory-counter')) for v in targets}
        inventory = set((self.native_root/'records').glob('*.json'))
        self.stop('worker',hard=True); death = self.manager.hard_kill(); self.manager.start(); self.start('worker')
        recovered = []; self.report['observations']['recovery'] = dict(death=death,current_owner=self.manager.diagnostics(),
            original_records=original,before_counters=counters,generations=recovered)
        assert self.client.profiles() == profiles and inventory == set((self.native_root/'records').glob('*.json'))
        for target in targets:
            sid = target['id']; current = self.record(sid); observed = self.manager.observe(current)
            check_reconnection(death['owner'],self.manager.owner,original[sid],current,observed)
            until = time.monotonic()+15
            while int(self.client.read_file(sid,'memory-counter')) <= counters[sid]:
                assert time.monotonic() < until; time.sleep(.05)
            execution = self.running(target['execution'])
            assert execution['started_at'] == target['capture']['ram']['execution']['started_at']
            assert self.client.read_file(sid,'memory-once') == b'once'
            recovered.append(dict(record=current,observation=observed,execution=execution,counter=int(self.client.read_file(sid,'memory-counter'))))
        self.case('manager_and_worker_SIGKILL_at_two_VM_capacity_preserve_original_VMMs_and_running_RAM_jobs_without_Start_replay')
        first,second = targets
        self.client.write_file(first['id'],'memory-release',b'release'); self.client.write_file(first['id'],'memory-finish',b'finish')
        done = self.client.wait_execution(first['execution'],timeout=30)
        assert done['state'] == 'succeeded' and done['exit_code'] == 0 and done['cleanup'] == 'complete'
        output = self.output(first['execution'])
        assert output == ('resumed:'+first['capture']['ram']['token']+'\ndone\n').encode(), output
        self.check_guest(first['id'],'A'); self.terminate(first['id']); self.memory_delete(captures[0])
        repeated = self.client.restore_snapshot(captures[0]['snapshot']['id'],first['request'],first['key'])
        assert repeated['sandbox']['id'] == first['id'] and repeated['operation']['id'] == first['reply']['operation']['id']
        try: self.client.restore_snapshot(captures[0]['snapshot']['id'],first['request'],str(uuid.uuid4()))
        except ApiError as error: assert error.code in ['conflict','invalid_state'], error
        else: raise AssertionError('spent memory capture admitted a second target')
        self.report['observations']['retained_completion'] = dict(execution=done,stdout=output.decode(),exact_retry=repeated)
        self.case('original_RAM_nonce_completes_once_and_collected_memory_content_retains_permanent_single_use_retry_identity')
        recaptured = self.capture(second['id'],selected[1][0]); independent = self.restore(recaptured,selected[1][1],72)
        self.delete_content(recaptured,second['id']); self.check_guest(independent['id'],'B')
        frozen = self.client.read_file(independent['id'],'memory-counter'); time.sleep(.2)
        assert self.client.read_file(independent['id'],'memory-counter') == frozen
        assert self.client.read_file(independent['id'],'memory-once') == b'once'
        self.report['observations']['memory_to_rootfs'] = dict(snapshot=recaptured,target=independent,frozen_counter=frozen.decode())
        self.case('rootfs_recapture_of_prepared_memory_target_preserves_original_origin_and_boots_a_fresh_independent_execution_table')
        self.client.write_file(second['id'],'memory-release',b'release')
        output = self.output(second['execution'],first_line=True)
        assert output == ('resumed:'+second['capture']['ram']['token']+'\n').encode(), output
        self.running(second['execution']); self.client.cancel(second['execution'])
        cancelled = self.client.wait_execution(second['execution'],timeout=30)
        assert cancelled['state'] == 'cancelled' and cancelled['cleanup'] == 'complete'
        assert self.client.sandbox(second['id'])['state'] == 'running'
        self.check_guest(second['id'],'B')
        try: self.client.delete_snapshot(captures[1]['snapshot']['id'],str(uuid.uuid4()))
        except ApiError as error: assert error.code == 'invalid_state', error
        else: raise AssertionError('live prepared memory target lost its backing objects')
        self.terminate(second['id']); self.memory_delete(captures[1])
        self.report['observations']['retained_cancel'] = dict(execution=cancelled,stdout=output.decode(),backing_pinned_until_collection=True)
        self.case('rootfs_derived_RAM_nonce_survives_restore_and_cancel_confirms_descendant_cleanup_and_backing_retention')
        self.terminate(independent['id']); self.free_staging(); self.report['result'] = 'passed'

    def free_staging(self):
        assert not self.collection_errors, 'preserve snapshot diagnostics while original collection is unconfirmed'
        return super().free_staging()

    def cleanup(self):
        if self.manager:
            try:
                self.stop('worker'); error = self.manager.close(); assert not error, error
                self.report['observations']['rootfs_final_collection'] = collect_rootfs(self.cfg,self.manager,self.native,self.config,self.fixture)
                captures = []
                for path in sorted((self.native_root/'checkpoints').glob('capture-*.json')):
                    capture = json.loads(path.read_bytes())['intent']['source']['capture']
                    config = self.fixture/('collect-memory-'+str(uuid.UUID(capture))+'.json')
                    config.write_text(json.dumps(dict(root=str(self.native_root/'checkpoints'),installation=self.cfg['installation_id'],
                        capture=capture,policy=self.cfg['checkpoints'])),encoding='utf-8'); config.chmod(0o400)
                    result = subprocess.run([str(self.native),'checkpoint-collect','--config',str(config)],capture_output=True,timeout=45)
                    assert result.returncode == 0, result.stderr.decode(errors='replace')[-2000:]
                    value = json.loads(result.stdout)
                    assert value['objects_absent'] and value['reserved_bytes'] == 0
                    assert all(not os.path.lexists(self.native_root/'checkpoints'/f'capture-{capture}-{role}.bin') for role in ['state','memory','disk'])
                    captures.append(value)
                self.report['observations']['checkpoints_after_final_collection'] = captures
            except Exception as error: self.collection_errors.append(str(error))
        Images.cleanup(self)
        if self.collection_errors:
            self.report.update(result='failed',cleanup='unknown'); self.report.setdefault('cleanup_errors',[]).extend(self.collection_errors)
        elif self.report['result'] == 'passed' and self.report['cleanup'] == 'complete':
            collection = self.report['observations']['rootfs_final_collection']
            assert len(collection['generations']) == 11 and len(collection['references']['references']) == 3
            assert len(collection['content']['disks']) == 3
            assert len(self.report['observations']['checkpoints_after_final_collection']) == 3
            self.case('all_original_native_generations_memory_backings_rootfs_content_references_and_provider_objects_are_positively_collected')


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
