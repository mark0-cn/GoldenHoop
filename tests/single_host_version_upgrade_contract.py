"""Upgrade an installed gVisor worker using state produced by the accepted M4 binary."""
import argparse
import base64
from contextlib import closing
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import sqlite3
import stat
import subprocess
import tempfile
import traceback
from uuid import UUID, uuid4

from single_host_benchmark_contract import process_start
from sqlite_upgrade_contract import CANDIDATE_SCHEMA
from single_host_install_contract import API, ARTIFACTS, BIN, CFG, REPO, STATE, UNITS, WORKER
from single_host_install_contract import Install, absent, digest, record_file, text


BASELINE = '40cf9eb7b18b48330749566cff857c152911ba46'
DAEMON = BIN / 'goldenhoopd'
DATABASE = STATE / 'control.db'
LEGACY_BOOTSTRAP = BIN / 'fixture-legacy-bootstrap'
LEGACY_SCRIPT = b'''#!/bin/sh
set -eu
GOLDENHOOP_API_TOKEN=$(cat "$CREDENTIALS_DIRECTORY/bootstrap-token")
export GOLDENHOOP_API_TOKEN
exec /usr/local/libexec/goldenhoop/goldenhoopd --database /var/lib/goldenhoop-api/control.db api --bind "$GOLDENHOOP_LISTEN"
'''


def replace(path, expected_inode, update):
    original = path.lstat()
    assert stat.S_ISREG(original.st_mode) and original.st_nlink==1 and original.st_ino==expected_inode, path
    with tempfile.NamedTemporaryFile(mode='wb', prefix='.gh-installed-upgrade-', dir=path.parent, delete=False) as handle:
        staging = Path(handle.name)
        try:
            if isinstance(update, Path):
                with update.open('rb') as source:
                    shutil.copyfileobj(source, handle, 1024*1024)
            else:
                handle.write(update)
            os.fchown(handle.fileno(), original.st_uid, original.st_gid)
            os.fchmod(handle.fileno(), stat.S_IMODE(original.st_mode))
            handle.flush()
            os.fsync(handle.fileno())
            assert path.lstat().st_ino==expected_inode
            os.replace(staging, path)
            parent = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY)
            try:
                os.fsync(parent)
            finally:
                os.close(parent)
        finally:
            if staging.exists():
                assert staging.parent==path.parent
                staging.unlink()
    return path.stat().st_ino


def sidecars_absent():
    return all(absent(DATABASE.with_name(DATABASE.name+suffix)) for suffix in ('-wal','-shm','-journal'))


def on_disk_metadata(*, offline=False):
    if offline:
        assert sidecars_absent()
    query = '?mode=ro&immutable=1' if offline else '?mode=ro'
    with closing(sqlite3.connect(DATABASE.as_uri()+query, uri=True)) as connection:
        return dict(connection.execute("SELECT key,value FROM meta WHERE key IN ('installation_id','schema_version')"))


def fixture_units(bundle):
    units = {}
    for name in (API, WORKER):
        unit = (bundle/'systemd'/name).read_text(encoding='utf8')
        assert unit.count('Type=notify\nNotifyAccess=main\n')==1
        unit = unit.replace('Type=notify\nNotifyAccess=main\n', 'Type=exec\n')
        if name==API:
            old_line, = [line for line in unit.splitlines() if line.startswith('ExecStart=')]
            assert ' --systemd-credential bootstrap-token' in old_line
            unit = unit.replace(old_line, f'ExecStart={LEGACY_BOOTSTRAP}')
        else:
            assert unit.count(' --systemd-notify ')==1
            unit = unit.replace(' --systemd-notify ', ' ')
        units[name] = unit.encode()
    return units


class VersionUpgrade(Install):
    baseline_schema = 29
    candidate_schema = CANDIDATE_SCHEMA
    legacy_startup = True

    def directory_layout(self):
        self.bundle_root = self.stage_package()
        self.legacy_units = fixture_units(self.bundle_root)
        record_file(LEGACY_BOOTSTRAP, LEGACY_SCRIPT, 0o555)
        self.owned[LEGACY_BOOTSTRAP] = LEGACY_BOOTSTRAP.stat().st_ino

    def set_services(self, *, legacy):
        if self.started:
            assert all(self.status(unit,'MainPID')=='0' for unit in UNITS)
        binary = self.args.baseline_binary if legacy else self.bundle_root/'bin/goldenhoopd'
        self.owned[DAEMON] = replace(DAEMON, self.owned[DAEMON], binary)
        current = self.args.baseline_sha256 if legacy else self.report['candidate_files_sha256']['bin/goldenhoopd']
        assert digest(DAEMON)==current
        for unit,path in UNITS.items():
            contents = self.legacy_units[unit] if legacy else (self.bundle_root/'systemd'/unit).read_bytes()
            self.units[unit] = replace(path,self.units[unit],contents)
            assert path.read_bytes()==contents

    def begin(self, *, legacy):
        old_startup = legacy and self.legacy_startup
        if old_startup:
            text('systemctl','daemon-reload')
            self.started = True
            text('systemctl','start',API,timeout=55)
            api = self.ready(API,'api',legacy=True)
            identity = self.request('GET','/healthz')['installation_id']
            assert identity==self.installation
            text('systemctl','start',WORKER,timeout=165)
        else:
            self.start_package()
            api = self.ready(API,'api')
        worker = self.ready(WORKER,'worker',legacy=old_startup)
        actual = on_disk_metadata()
        schema = self.baseline_schema if legacy else self.candidate_schema
        assert actual==dict(installation_id=self.installation,schema_version=str(schema))
        assert self.request('GET','/v1/profiles',status=401,auth=False)['code']=='unauthorized'
        self.poll('/v1/profiles',lambda value:any(p['id']=='local-gvisor' and p['availability']=='available' for p in value),
                  'gVisor did not become available')
        expected_daemon = DAEMON.stat()
        for pid,uid in ((api,self.uid),(worker,0)):
            running = Path(f'/proc/{pid}/exe').stat()
            assert (running.st_dev,running.st_ino)==(expected_daemon.st_dev,expected_daemon.st_ino)
            assert int(re.search(r'^Uid:\s+(\d+)',Path(f'/proc/{pid}/status').read_text(),re.M)[1])==uid
        return dict(api=api,worker=worker,schema=int(actual['schema_version']),binary_sha256=digest(DAEMON))

    def stop(self, processes):
        identities = {processes[role]:process_start(processes[role]) for role in ('api','worker')}
        assert all(ticks is not None for ticks in identities.values())
        text('systemctl','stop', API,timeout=55)
        text('systemctl','stop',WORKER,timeout=105)
        assert all(self.status(unit,'MainPID')=='0' and self.status(unit,'ActiveState')=='inactive' for unit in UNITS)
        assert all(process_start(pid)!=ticks for pid,ticks in identities.items()), identities
        assert sidecars_absent(), 'SQLite sidecars remain after stopping both original services'

    def create(self, payload, create_key):
        spec = dict(profile='local-gvisor',image=self.args.image,ttl_seconds=300,
                    resources=dict(cpu_millis=1000,memory_bytes=268435456,pids=128))
        data = self.request('POST','/v1/sandboxes',body=spec,key=create_key,status=202)
        sid = str(UUID(data['sandbox']['id']))
        path = '/v1/sandboxes/'+sid
        self.operation(data['operation'])
        runtime = self.runtime(sid)
        runtime['start_ticks'] = process_start(runtime['pid'])
        assert runtime['start_ticks'] is not None
        self.request('PUT',path+'/files',body=dict(path='proof.bin',data_base64=base64.b64encode(payload).decode()),status=204)
        command = dict(argv=['python3','-c',"import os,sys;from pathlib import Path; assert os.getuid()==1000 and Path('/workspace/proof.bin').read_bytes().hex()==sys.argv[1]",payload.hex()],timeout_seconds=12)
        execution = self.request('POST',path+'/commands',body=command,key=str(uuid4()),status=202)
        observed = self.poll('/v1/executions/'+execution['id'],lambda item:item['state']=='succeeded','installed original execution did not finish')
        assert observed['exit_code']==0 and observed['cleanup']=='complete'
        return dict(spec=spec,id=sid,path=path,container=runtime,execution=execution['id'],create_operation=data['operation']['id'])

    def collect(self, sandbox):
        self.operation(self.request('DELETE',sandbox['path'],key=str(uuid4()),status=202))
        assert self.request('GET',sandbox['path'])['cleanup']=='complete'
        assert not self.docker_ids(sandbox['id'])
        runtime = sandbox['container']
        assert process_start(runtime['pid'])!=runtime['start_ticks']

    def preflight(self, output):
        assert on_disk_metadata(offline=True)==dict(installation_id=self.installation,schema_version=str(self.baseline_schema))
        binary = self.bundle_root/'bin/goldenhoopd'
        original = digest(DATABASE)
        result = json.loads(text(binary,'--database',DATABASE,'prepare-sqlite-upgrade','--installation',self.installation,
                                 '--from-schema',self.baseline_schema,'--output',output,timeout=75))
        assert result==json.loads((output/'upgrade.json').read_bytes())
        assert result['installation']==self.installation
        assert (result['from_schema'],result['to_schema'])==(self.baseline_schema,self.candidate_schema)
        assert result['source_sha256']==result['backup_sha256']==original==digest(DATABASE)==digest(output/'backup.sqlite3')
        assert result['migrated_sha256']==digest(output/'migrated.sqlite3')
        assert min(result['retained_rows'][k] for k in ('sandboxes','operations','executions','idempotency_keys','artifacts'))>0
        return result

    def set_database(self, source, expected_sha):
        assert all(self.status(unit,'MainPID')=='0' for unit in UNITS) and sidecars_absent()
        before = DATABASE.lstat()
        assert before.st_uid==self.uid and stat.S_IMODE(before.st_mode)==0o600
        inode = replace(DATABASE,before.st_ino,source)
        after = DATABASE.stat()
        assert after.st_ino==inode and after.st_ino!=before.st_ino and after.st_uid==before.st_uid and after.st_gid==before.st_gid
        assert stat.S_IMODE(after.st_mode)==0o600 and digest(DATABASE)==expected_sha

    def check_schema_compatibility(self, output, scratch):
        older_probe = scratch/'rollback-refusal.sqlite3'
        shutil.copyfile(output/'migrated.sqlite3',older_probe)
        older_probe.chmod(0o600)
        previous = subprocess.run([str(self.args.baseline_binary),'--database',str(older_probe),'api','--bind','127.0.0.1:0'],
                                  env={**os.environ,'GOLDENHOOP_API_TOKEN':self.token},capture_output=True,text=True,timeout=15)
        assert previous.returncode and 'database schema version is unsupported' in previous.stderr and 'api_started' not in previous.stdout
        self.report['old_binary_refused_candidate_database_copy']=True

    def backup_artifact(self, blob, scratch):
        return blob.stat()

    def restore_artifact(self, blob, original, scratch):
        return original

    def remove_baseline_helper(self):
        assert LEGACY_BOOTSTRAP.lstat().st_ino==self.owned[LEGACY_BOOTSTRAP]
        LEGACY_BOOTSTRAP.unlink()
        del self.owned[LEGACY_BOOTSTRAP]

    def exercise_upgrade(self, scratch):
        self.report['phase'] = 'old_installation'
        self.directory_layout()
        self.set_services(legacy=True)
        original_services = self.begin(legacy=True)
        self.report['original_services'] = original_services
        config_before = {path.name:(path.stat().st_ino,digest(path)) for path in CFG.iterdir()}
        key = str(uuid4())
        payload = b'original-installed-artifact:'+uuid4().bytes
        source = self.create(payload,key)
        captured = self.request('POST',source['path']+'/artifacts',body={'path':'proof.bin'},key=str(uuid4()),status=202)
        self.operation(captured['operation'])
        artifact_id = str(UUID(captured['artifact']['id']))
        artifact = '/v1/artifacts/'+artifact_id
        expected_payload = hashlib.sha256(payload).hexdigest()
        assert self.request('GET',artifact)['sha256']==expected_payload
        assert self.request('GET',artifact+'/content',raw=True)==payload
        [blob] = [p for p in (ARTIFACTS/'artifacts').rglob('*') if p.is_file() and not p.is_symlink()
                  and p.stat().st_size==len(payload) and digest(p)==expected_payload]
        self.collect(source)
        assert not self.docker_ids()
        self.stop(original_services)
        original_blob = self.backup_artifact(blob, scratch)
        self.report.update(original_runtime=source['container'],original_sandbox=source['id'],original_execution=source['execution'],
                           original_artifact=artifact_id,original_artifact_sha256=expected_payload,original_sandbox_collected=True)
        self.report['phase']='prepare_candidate_and_prove_rollback'
        output = scratch/'before-rollback'
        first = self.preflight(output)
        self.report['before_rollback_preflight']=first

        self.check_schema_compatibility(output, scratch)

        self.set_database(output/'migrated.sqlite3',first['migrated_sha256'])
        self.set_services(legacy=False)
        assert on_disk_metadata(offline=True)==dict(installation_id=self.installation,schema_version=str(self.candidate_schema))
        # The candidate hasn't served any requests. Restore the exact original
        # backup and service binary before allowing the old instance to start.
        self.set_database(output/'backup.sqlite3',first['backup_sha256'])
        original_blob = self.restore_artifact(blob, original_blob, scratch)
        self.set_services(legacy=True)
        restored = self.begin(legacy=True)
        assert self.request('GET',artifact+'/content',raw=True)==payload
        assert self.request('GET',source['path'])['cleanup']=='complete' and not self.docker_ids()
        self.stop(restored)
        self.report.update(pre_admission_rollback_services=restored,
                           pre_admission_rollback_restored_original_artifact=True)

        self.report['phase']='candidate_installation'
        output = scratch/'final-upgrade'
        second = self.preflight(output)
        self.set_database(output/'migrated.sqlite3',second['migrated_sha256'])
        self.set_services(legacy=False)
        self.remove_baseline_helper()
        current = self.begin(legacy=False)
        self.report['candidate_docker_socket_boundary']=self.api_docker_socket_boundary(current['api'])
        assert {path.name:(path.stat().st_ino,digest(path)) for path in CFG.iterdir()}==config_before
        assert self.request('GET',artifact+'/content',raw=True)==payload
        assert (blob.stat().st_dev,blob.stat().st_ino)==(original_blob.st_dev,original_blob.st_ino) and digest(blob)==expected_payload

        replay = self.request('POST','/v1/sandboxes',body=source['spec'],key=key,status=202)
        assert replay['sandbox']['id']==source['id'] and replay['operation']['id']==source['create_operation']
        late = self.request('POST',source['path']+'/commands',body={'argv':['true'],'timeout_seconds':5},key=str(uuid4()),status=409)
        assert late['code']=='invalid_state' and not self.docker_ids()
        assert self.request('GET','/v1/executions/'+source['execution'])['state']=='succeeded'
        fresh = self.create(b'post-upgrade-command',str(uuid4()))
        assert fresh['id']!=source['id'] and fresh['container']['container_id']!=source['container']['container_id']
        self.collect(fresh)
        self.operation(self.request('DELETE',artifact,key=str(uuid4()),status=202))
        removed = self.request('GET',artifact)
        assert removed['state']=='deleted' and removed['cleanup']=='complete' and absent(blob)
        self.report.update(phase='complete',final_preflight=second,candidate_services=current,
                           installation=self.installation,original_configuration_unchanged=True,
                           original_artifact_same_host_file_after_upgrade=True,exact_old_create_replayed_without_allocation=True,
                           delayed_command_refused=True,new_candidate_sandbox_collected=True,original_artifact_collected=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ('bundle','output','scratch','baseline-binary'):
        parser.add_argument('--'+key,required=True,type=Path)
    for key in ('source-commit','image','owner','baseline-source','baseline-sha256'):
        parser.add_argument('--'+key,required=True)
    args = parser.parse_args()
    assert __debug__ and os.geteuid()==0 and re.fullmatch(r'[0-9]+-[0-9]+',args.owner)
    assert args.baseline_source==BASELINE and args.baseline_binary.is_file() and not args.baseline_binary.is_symlink()
    assert re.fullmatch(r'[a-f0-9]{64}',args.baseline_sha256) and digest(args.baseline_binary)==args.baseline_sha256
    git = lambda *parts:text('git','-c',f'safe.directory={REPO}','-C',REPO,*parts)
    assert re.fullmatch(r'[a-f0-9]{40}',args.source_commit) and git('rev-parse','HEAD')==args.source_commit
    files = ('Cargo.lock','crates/control/src/main.rs','crates/control/src/upgrade.rs','crates/store/src/lib.rs',
             'packaging/systemd/goldenhoop-api.service','packaging/systemd/goldenhoop-worker.service',
             'tests/single_host_install_contract.py','tests/single_host_version_upgrade_contract.py',
             '.github/actions/ci-installation/action.yml')
    report = dict(result='failed',cleanup='unknown',scope='real installed gVisor versioned-source upgrade; local artifacts',
                  baseline_source=BASELINE,baseline_binary_sha256=args.baseline_sha256,source_commit=args.source_commit,
                  source_files_sha256={name:digest(REPO/name) for name in files})
    scope = VersionUpgrade(args,report)
    try:
        with tempfile.TemporaryDirectory(prefix='gh-installed-upgrade-',dir=args.scratch.resolve(strict=True)) as work:
            scope.exercise_upgrade(Path(work))
        assert not Path(work).exists()
        report['staging_absent']=True
        report['result']='passed'
    except Exception as error:
        report['error']=f'{type(error).__name__}: {error}'.replace(scope.token,'[redacted]')
        report['failure_site']=[dict(file=Path(frame.filename).name,line=frame.lineno,function=frame.name)
                                for frame in traceback.extract_tb(error.__traceback__)[-6:]]
    finally:
        try:
            scope.cleanup()
            assert 'work' not in locals() or not Path(work).exists()
            report['cleanup']='complete'
        except Exception as error:
            report.update(result='failed',cleanup_error=str(error).replace(scope.token,'[redacted]'))
    args.output.parent.mkdir(parents=True,exist_ok=True)
    with args.output.open('x',encoding='utf8') as out:
        json.dump(report,out,indent=2,sort_keys=True)
        out.write('\n')
    print(json.dumps(report))
    return int(report['result']!='passed' or report['cleanup']!='complete')


if __name__=='__main__':
    raise SystemExit(main())
