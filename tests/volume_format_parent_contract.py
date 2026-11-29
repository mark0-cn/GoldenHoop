"""Actual root-host Rust parent under runsc; no native-volume/mount acceptance.

Uses the real daemon and an owner-private response fault proxy. Never edits the
Rust journal, injects an ACK, or makes a replacement formatting attempt.
"""
import argparse
import copy
import datetime
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import signal
import socket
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

parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument('--binary',type=Path,required=True)
parser.add_argument('--image',required=True)
parser.add_argument('--image-owner',required=True)
parser.add_argument('--source-commit',required=True)
parser.add_argument('--output',type=Path,required=True)
args=parser.parse_args()
assert sys.platform=='linux' and os.geteuid()==0
assert re.fullmatch(r'sha256:[0-9a-f]{64}',args.image)
assert re.fullmatch(r'[0-9a-f]{40}',args.source_commit)
root=Path(__file__).resolve().parents[1]
binary=args.binary.resolve();assert binary.is_file()
destination=args.output.resolve();assert not destination.exists() and destination.suffix=='.json'
assert subprocess.check_output(['git','rev-parse','HEAD'],cwd=root).decode().strip()==args.source_commit
paths=[root/p for p in ['Cargo.toml','Cargo.lock','images/agent/Dockerfile','images/host/Dockerfile','spec/domain.openapi.json',
    'tests/volume_format_parent_contract.py','tests/image_fault_proxy.py','tests/rootfs_host_fixture.py','.github/workflows/volume-format-parent.yml']]
paths+=sorted(p for p in (root/'crates').rglob('*') if p.is_file() and '__pycache__' not in p.parts)
inputs={p.relative_to(root).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in paths}
objects=subprocess.check_output(['git','cat-file','--batch'],cwd=root,input=('\n'.join(args.source_commit+':'+p for p in sorted(inputs))+'\n').encode());offset=0
for path in sorted(inputs):
    end=objects.index(b'\n',offset);header=objects[offset:end].split();assert len(header)==3 and header[1]==b'blob'
    size=int(header[2]);start=end+1;assert hashlib.sha256(objects[start:start+size]).hexdigest()==inputs[path],path
    offset=start+size+1
assert offset==len(objects)
owner=str(uuid.uuid4());installation=owner
directory=Path('/var/lib')/('goldenhoop-volume-parent-'+uuid.UUID(owner).hex)
assert not directory.exists();directory.mkdir(mode=0o700)
directory_identity=(directory.stat().st_dev,directory.stat().st_ino)
(directory/'owner.json').write_text(json.dumps({'owner':owner,'source':args.source_commit}));(directory/'owner.json').chmod(0o600)
destination.parent.mkdir(parents=True,exist_ok=True);destination.touch(exist_ok=False)
report=dict(timestamp=datetime.datetime.now(datetime.timezone.utc).isoformat(),result='running',cleanup='pending',runtime='runsc',
    owner=owner,source_commit=args.source_commit,source_files_sha256=inputs,image=args.image,binary_sha256=hashlib.sha256(binary.read_bytes()).hexdigest(),
    scope='Actual private Rust formatter parent, independent raw disk handoff, original producer cuts, late create adoption and physical host/provider collection. No native volume backing, drive, mount or snapshot support.',
    cases=[],operations=[],observations={},fixture_resources=[],native_volume_acceptance='unverified',public_volume_capability=False)
processes=[];server=None;server_thread=None;inventory_container=None;inventory_client=None;inventory_host=None

def save():destination.write_bytes((json.dumps(report,indent=2)+'\n').encode())
def docker(*args,check=True):
    result=subprocess.run(['docker',*args],capture_output=True,timeout=60)
    if check and result.returncode:raise RuntimeError(result.stderr.decode(errors='replace')[-3000:])
    return result
def inspect(kind,name):
    value=docker(kind,'inspect',name,check=False)
    if value.returncode:
        assert re.search(rb'no such (?:object|image|container|volume)',value.stderr,re.I),value.stderr
        return None
    return json.loads(value.stdout)[0]
def original_labels(value,intent,part):
    labels=value['Labels'] if part in {'input','output'} else value['Config']['Labels']
    expected={'dev.goldenhoop.installation':owner,'dev.goldenhoop.volume':intent['volume']['volume'],
        'dev.goldenhoop.creation':intent['volume']['creation'],'dev.goldenhoop.generation':intent['volume']['generation'],
        'dev.goldenhoop.role':'volume-format','dev.goldenhoop.part':part}
    assert all(labels.get(k)==v for k,v in expected.items()),labels
    assert re.fullmatch(r'[0-9a-f]{64}',labels['dev.goldenhoop.request-sha256'])
def resource(intent,part):return 'ghvf-'+uuid.UUID(owner).hex+'-'+uuid.UUID(intent['volume']['generation']).hex+'-'+part
def snapshot_proxy():return proxy.STATE.snapshot()
def command(operation,*action):return [str(binary),'--directory',operation['directory'],*action]
def call(operation,*action,expected=0):
    result=subprocess.run(command(operation,*action),env=environment,capture_output=True,timeout=900)
    assert result.returncode==expected,(action,result.returncode,result.stdout,result.stderr)
    value=json.loads(result.stdout);return value
def intent(capacity=64*1024**2):
    return dict(volume=dict(installation=owner,volume=str(uuid.uuid4()),generation=str(uuid.uuid4()),creation=str(uuid.uuid4()),
                spec=dict(profile='local-firecracker',capacity_bytes=capacity)),image=args.image,runtime='runsc',inventory=copy.deepcopy(inventory))
def operation(label,value=None):
    value=value or intent();path=directory/label;path.mkdir(mode=0o700)
    (path/'intent.json').write_text(json.dumps(value));(path/'intent.json').chmod(0o600)
    record=dict(label=label,directory=str(path),intent=value);report['operations'].append(record);save();return record
def journal(operation):return json.loads((Path(operation['directory'])/'journal.json').read_bytes())
def require_absent(operation):
    state=journal(operation);assert state['phase']=='collected' and state['pending'] is None
    assert not state['input_created'] and not state['output_created']
    for part in ['formatter','seeder']:
        if state[part+'_id'] is not None:assert inspect('container',state[part+'_id']) is None
        assert inspect('container',resource(operation['intent'],part)) is None
    for part in ['input','output']:assert inspect('volume',resource(operation['intent'],part)) is None
    if state['host'] is not None:assert host_absent(state['host']),state['host']
    operation.update(journal=state,physical_host_and_provider_absent=True);save()
def file_observation(operation,output):
    assert output['typed_output'];path=Path(operation['directory'])/'volume.ext4'
    metadata=path.stat();manifest=output['manifest'];expected=operation['intent']['volume']
    assert metadata.st_size==expected['spec']['capacity_bytes']==manifest['disk']['size_bytes']
    assert metadata.st_uid==metadata.st_gid==0 and stat.S_IMODE(metadata.st_mode)==0o400 and metadata.st_nlink==1
    hash=hashlib.sha256()
    with path.open('rb') as file:
        block=file.read(2048)[1024:2048];file.seek(0)
        for part in iter(lambda:file.read(1024*1024),b''):hash.update(part)
    assert hash.hexdigest()==manifest['disk']['sha256']
    assert struct.unpack_from('<H',block,0x38)[0]==0xef53 and struct.unpack_from('<H',block,0x3a)[0]==1
    assert struct.unpack_from('<I',block,0x18)[0]==2 and str(uuid.UUID(bytes=block[0x68:0x78]))==expected['generation']
    assert output['file']['inode']==metadata.st_ino and output['file']['device']==metadata.st_dev
    return dict(sha256=hash.hexdigest(),device=metadata.st_dev,inode=metadata.st_ino,size=metadata.st_size,mode=stat.S_IMODE(metadata.st_mode))
def case(name,observation):report['cases'].append(name);report['observations'][name]=observation;save();print(json.dumps({'passed':name}),flush=True)
def start(operation,*extra):
    process=subprocess.Popen(command(operation,'run','--intent',str(Path(operation['directory'])/'intent.json'),*extra),env=environment,stdout=subprocess.PIPE,stderr=subprocess.PIPE)
    processes.append(process);operation['producer_pid']=process.pid;save();return process
def wait_until(predicate,process,seconds=120):
    end=time.monotonic()+seconds
    while time.monotonic()<end:
        if predicate():return
        assert process.poll() is None,(process.returncode,process.communicate())
        time.sleep(.03)
    raise TimeoutError('The original boundary was not observed; no replacement run is allowed')
def kill_original(process):
    assert process.poll() is None
    fd=os.pidfd_open(process.pid)
    try:signal.pidfd_send_signal(fd,signal.SIGKILL)
    finally:os.close(fd)
    stdout,stderr=process.communicate(timeout=30)
    assert process.returncode==-9 and not Path('/proc/'+str(process.pid)).exists()
    return dict(pid=process.pid,status=process.returncode,original_process_absent=True,stdout=stdout.decode(errors='replace'),stderr=stderr.decode(errors='replace'))
def no_create_after(before):
    later=snapshot_proxy()['requests'][len(before['requests']):]
    assert all(v['method'] not in {'POST','PUT','PATCH'} for v in later),later
    return later

save()
try:
    image=inspect('image',args.image);assert image['Id']==args.image and image['Config']['Labels']['dev.goldenhoop.owner']==args.image_owner
    assert image['Config']['Labels']['dev.goldenhoop.source']==args.source_commit and image['Config']['Labels']['dev.goldenhoop.image-builder']=='offline-ext4-v1'
    inventory_container='ghvfp-'+uuid.UUID(owner).hex+'-inventory'
    report['fixture_resources'].append(dict(kind='container',name=inventory_container,status='create_started'));save()
    docker('create','--interactive','--name',inventory_container,'--label','dev.goldenhoop.owner='+owner,'--label','dev.goldenhoop.task=m4-volume-format-parent-fixture',
        '--runtime','runsc','--network','none','--read-only','--cap-drop','ALL','--security-opt','no-new-privileges',
        '--memory','512m','--memory-swap','512m','--pids-limit','64','--cpu-period','100000','--cpu-quota','100000',
        '--entrypoint','/bin/sh',args.image,'-c','read release; test "$release" = go; exec /usr/local/bin/goldenhoop-image-builder volume-inventory')
    inventory_client=subprocess.Popen(['docker','start','--attach','--interactive',inventory_container],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE)
    wait_until(lambda:inspect('container',inventory_container)['State']['Running'],inventory_client,30)
    actual=inspect('container',inventory_container);inventory_host=host_observe(actual['Id'],actual['State']['Pid'])
    stdout,stderr=inventory_client.communicate(input=b'go\n',timeout=30);assert inventory_client.returncode==0,(stdout,stderr)
    inventory=json.loads(stdout)
    actual=inspect('container',inventory_container);assert actual['Image']==args.image and actual['State']['Pid']==0 and actual['State']['ExitCode']==0
    docker('rm',inventory_container);assert inspect('container',inventory_container) is None
    end=time.monotonic()+15
    while not host_absent(inventory_host):assert time.monotonic()<end;time.sleep(.03)
    report['fixture_resources'][0].update(status='confirmed_absent',host_observation=inventory_host,original_process_and_cgroup_absent=True)
    proxy.BACKEND_SOCKET='/var/run/docker.sock';proxy.STATE=proxy.State()
    server=proxy.Server(str(directory/'docker.sock'),proxy.Handler);server_thread=threading.Thread(target=server.serve_forever,daemon=True);server_thread.start()
    environment=dict(os.environ,DOCKER_HOST='unix://'+str(directory/'docker.sock'))

    completed=operation('completed');result=call(completed,'run','--intent',str(Path(completed['directory'])/'intent.json'))
    assert result['passed'] and result['phase']=='collected';observed=file_observation(completed,result['output']);require_absent(completed)
    case('actual_runsc_Rust_parent_returns_original_independent_disk_only_after_physical_collection',dict(result=result,file=observed))

    substitute=Path(completed['directory'])/'substitute.ext4';shutil.copyfile(Path(completed['directory'])/'volume.ext4',substitute);substitute.chmod(0o400)
    before=snapshot_proxy();refused=call(completed,'verify','--file',str(substitute),expected=2);no_create_after(before)
    assert not refused['passed'] and substitute.stat().st_ino!=observed['inode'];assert file_observation(completed,result['output'])==observed
    case('same_bytes_different_host_inode_cannot_reconstitute_original_handoff',refused)

    conflict=operation('namespace_conflict');foreign_name=resource(conflict['intent'],'seeder')
    report['fixture_resources'].append(dict(kind='container',name=foreign_name,status='create_started'));save()
    docker('create','--name',foreign_name,'--label','dev.goldenhoop.owner='+owner,'--label','dev.goldenhoop.task=m4-volume-format-parent-fixture',
        '--network','none','--read-only','--cap-drop','ALL','--entrypoint','/bin/true',args.image)
    original_foreign=inspect('container',foreign_name);before=snapshot_proxy()
    refused=call(conflict,'run','--intent',str(Path(conflict['directory'])/'intent.json'),expected=2);no_create_after(before)
    after_foreign=inspect('container',foreign_name);assert after_foreign['Id']==original_foreign['Id'] and after_foreign['State']['Status']=='created'
    assert journal(conflict)['phase']=='unconfirmed' and not refused['passed']
    docker('rm',original_foreign['Id']);assert inspect('container',foreign_name) is None;report['fixture_resources'][-1]['status']='confirmed_absent'
    before=snapshot_proxy();settled=call(conflict,'reconcile');no_create_after(before);require_absent(conflict)
    assert not settled['output']['typed_output']
    case('existing_generation_namespace_is_preserved_and_refused_before_any_new_provider_effect',dict(refused=refused,foreign_id=original_foreign['Id'],settled=settled))

    for label,phase,success in [('pre_authorization','running_observed',False),('sealed_output','output_verified',True)]:
        op=operation(label);process=start(op,'--hold-phase',phase)
        marker=Path(op['directory'])/'held.json';wait_until(marker.exists,process)
        held=json.loads(marker.read_bytes());assert held['pid']==process.pid and held['phase']==phase
        original=journal(op);assert original['phase']==phase and held['state']==original
        identity=None
        if success:
            metadata=(Path(op['directory'])/'volume.ext4').stat();identity=(metadata.st_dev,metadata.st_ino,metadata.st_size)
        death=kill_original(process);before=snapshot_proxy();recovered=call(op,'reconcile');requests=no_create_after(before)
        require_absent(op);assert recovered['phase']=='collected' and recovered['output']['typed_output']==success
        if success:
            output_observation=file_observation(op,recovered['output']);assert (output_observation['device'],output_observation['inode'],output_observation['size'])==identity
        else:assert (Path(op['directory'])/'volume.ext4').stat().st_size==0
        replay_before=snapshot_proxy();replay=call(op,'refuse-replay');no_create_after(replay_before);assert replay['replay_refused']
        case('SIGKILL_original_parent_at_'+phase+'_recovers_without_format_or_create_replay',dict(death=death,held=held,recovered=recovered,requests=requests,replay=replay))

    late=operation('late_create');proxy.STATE.arm({'mode':'create_after'});process=start(late)
    wait_until(lambda:(snapshot_proxy()['fault'] or {}).get('hit',False),process)
    boundary=snapshot_proxy()['fault'];assert boundary['backend_completed'] and boundary['status']==201
    original=journal(late);assert original['pending']=='create_seeder' and original['seeder_id'] is None
    created=inspect('container',boundary['container_id']);original_labels(created,late['intent'],'seeder');assert created['State']['Status']=='created'
    death=kill_original(process);proxy.STATE.release()
    end=time.monotonic()+30
    while any(not v.get('handler_finished') for v in snapshot_proxy()['requests']):
        assert time.monotonic()<end;time.sleep(.03)
    before=snapshot_proxy();recovered=call(late,'reconcile');requests=no_create_after(before);require_absent(late)
    assert journal(late)['seeder_id']==boundary['container_id'] and not recovered['output']['typed_output']
    case('actual_Docker_create_lost_ACK_is_adopted_and_collected_by_original_identity_without_replay',dict(boundary=boundary,unacknowledged=original,death=death,recovered=recovered,requests=requests))

    wrong=intent();wrong['inventory']['debugfs']['sha256']='0'*64;op=operation('wrong_tools',wrong)
    refused=call(op,'run','--intent',str(Path(op['directory'])/'intent.json'),expected=2);assert not refused['passed'];require_absent(op)
    assert (Path(op['directory'])/'volume.ext4').stat().st_size==0
    case('actual_runsc_changed_tools_refused_no_output_handoff_and_physical_collection',refused)

    op=operation('no_development_optin');op['intent']['runtime']='runc_development';(Path(op['directory'])/'intent.json').write_text(json.dumps(op['intent']))
    before=snapshot_proxy();refused=subprocess.run(command(op,'run','--intent',str(Path(op['directory'])/'intent.json')),env=environment,capture_output=True,timeout=30)
    assert refused.returncode and b'explicit host opt-in' in refused.stderr and not (Path(op['directory'])/'journal.json').exists();no_create_after(before)
    case('development_runtime_refused_before_provider_effects_without_explicit_host_optin',dict(exit_code=refused.returncode,stderr=refused.stderr.decode()))
    report['result']='passed'
except BaseException as error:
    report.update(result='failed',error=str(error),traceback=traceback.format_exc())
finally:
    errors=[]
    if inventory_client is not None:
        try:
            if inventory_client.poll() is None:inventory_client.kill()
            inventory_client.communicate(timeout=15)
        except BaseException as error:errors.append('inventory attach client: '+str(error))
    for process in processes:
        try:
            if process.poll() is None:kill_original(process)
            else:process.communicate(timeout=10)
        except BaseException as error:errors.append('producer: '+str(error))
    try:
        fault=snapshot_proxy()['fault']
        if fault and not fault['released']:proxy.STATE.release()
        if server is not None:
            server.shutdown();server.server_close();server_thread.join(timeout=5);assert not server_thread.is_alive()
        end=time.monotonic()+30
        while any(not v.get('handler_finished') for v in snapshot_proxy()['requests']):
            assert time.monotonic()<end;time.sleep(.03)
        report['proxy']=snapshot_proxy()
    except BaseException as error:errors.append('original proxy requests: '+str(error))
    for op in report['operations']:
        try:
            for part in ['formatter','seeder']:
                name=resource(op['intent'],part);actual=inspect('container',name)
                if actual is not None:
                    if actual['Config']['Labels'].get('dev.goldenhoop.task')=='m4-volume-format-parent-fixture':
                        assert actual['Config']['Labels']['dev.goldenhoop.owner']==owner
                    else:original_labels(actual,op['intent'],part)
                    docker('rm','--force',actual['Id'])
                assert inspect('container',name) is None
            for part in ['output','input']:
                name=resource(op['intent'],part);actual=inspect('volume',name)
                if actual is not None:original_labels(actual,op['intent'],part);docker('volume','rm',name)
                assert inspect('volume',name) is None
            path=Path(op['directory'])/'journal.json'
            if path.exists():
                observed=json.loads(path.read_bytes());op['final_journal']=observed
                if observed['host'] is not None:assert host_absent(observed['host']),observed['host']
            op['fixture_resources_absent']=True
        except BaseException as error:errors.append(op['label']+': '+str(error))
    try:
        if inventory_container:
            actual=inspect('container',inventory_container)
            if actual:
                assert actual['Config']['Labels']['dev.goldenhoop.owner']==owner and actual['Config']['Labels']['dev.goldenhoop.task']=='m4-volume-format-parent-fixture'
                docker('rm','--force',actual['Id'])
            assert inspect('container',inventory_container) is None
            if inventory_host is not None:assert host_absent(inventory_host)
            report['fixture_resources'][0]['status']='confirmed_absent'
        for resource_ in report['fixture_resources']:
            assert inspect(resource_['kind'],resource_['name']) is None
            resource_['status']='confirmed_absent'
        for command_ in [('ps','-aq'),('volume','ls','-q')]:assert not docker(*command_,'--filter','label=dev.goldenhoop.installation='+owner).stdout.strip()
        assert directory.resolve().parent==Path('/var/lib') and directory.name=='goldenhoop-volume-parent-'+uuid.UUID(owner).hex
        assert (directory.stat().st_dev,directory.stat().st_ino)==directory_identity and json.loads((directory/'owner.json').read_bytes())['owner']==owner
        shutil.rmtree(directory);assert not directory.exists();report['fixture_directory_absent']=True
    except BaseException as error:errors.append('fixture collection: '+str(error))
    for path,sha in inputs.items():
        if hashlib.sha256((root/path).read_bytes()).hexdigest()!=sha:errors.append('source changed: '+path)
    report['cleanup']='complete' if not errors else 'unknown';report['cleanup_errors']=errors
    if errors:report['result']='failed'
    save()
print(json.dumps({k:v for k,v in report.items() if k not in {'source_files_sha256','operations','observations','proxy'}}),flush=True)
raise SystemExit(0 if report['result']=='passed' else 1)
