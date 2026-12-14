"""Run the actual two-round browser/Python/Rust contract against an installed archive."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import subprocess
import traceback
import uuid

from goldenhoop import Client
from firecracker_desktop_contract import exercise, failure_cleanup
from firecracker_manager_fixture import Manager
from installer_desktop_evidence import browser_diagnostic, transition_diagnostic


ETC = Path('/etc/goldenhoop-desktop')
DATABASE = Path('/var/lib/goldenhoop-desktop-api/control.db')
ENDPOINT = 'http://127.0.0.1:17892'


def status(installed, pid_name):
    pid = int(subprocess.check_output(['systemctl','show',pid_name,'-p','MainPID','--value']))
    assert pid > 1 and (Path('/proc')/str(pid)/'exe').samefile(installed), pid_name
    return pid


def run(out):
    assert __debug__ and not out.exists() and not out.is_symlink()
    assert os.geteuid() == 0 and Path('/dev/kvm').is_char_device()
    marker = json.loads((ETC/'install.json').read_bytes())
    version = marker['version']
    installed = Path('/opt/goldenhoop-desktop') / version
    assert (installed/'manifest.json').resolve().parent.parent == Path('/opt/goldenhoop-desktop')
    manifest = json.loads((installed/'manifest.json').read_bytes())
    assert hashlib.sha256((installed/'manifest.json').read_bytes()).hexdigest() == marker['manifest']
    assert manifest['source_commit'] == os.environ['GITHUB_SHA'] and manifest['version'] == version
    conf_path = ETC/'firecracker.json'
    cfg = json.loads(conf_path.read_bytes())
    i = cfg['installation_id']
    assert i == (ETC/'installation-id').read_text().strip() == str(uuid.UUID(i))
    data_root = Path(cfg['data_root'])
    supervisor = installed/'bin/goldenhoop-firecracker'
    assert cfg['supervisor']['path'] == str(supervisor)
    for unit, exe in (('goldenhoop-desktop-api.service', installed/'bin/goldenhoopd'),
                      ('goldenhoop-desktop-worker.service', installed/'bin/goldenhoopd'),
                      (f'goldenhoop-firecracker@{i}.service', supervisor)):
        status(exe, unit)
    native = Manager(supervisor, conf_path, cfg)  # observation methods only: never start or stop a supervisor
    report = {'scope':'installed desktop archive', 'cases':[], 'observations':{}}
    sids, caps = [], []
    token = (ETC/'token').read_text().strip()
    def record(sid):
        return json.loads((data_root/'records'/f'{uuid.UUID(sid)}.json').read_bytes())
    proof = {'result':'failed', 'source_commit':manifest['source_commit'], 'installation_id':i,
             'version':version, 'public_cleanup':'unknown', 'native_cleanup':'unknown',
             'kvm_host':{'os':platform.system(), 'kernel':platform.release(), 'machine':platform.machine()}}
    try:
        with Client(ENDPOINT, token) as client:
            def complete(op):
                return client.wait_operation(op['id'], timeout=180)
            def terminate(sid):
                complete(client.terminate(sid,'installed-test-terminate-'+sid))
                r = client.sandbox(sid)
                assert (r['state'],r['cleanup']) == ('terminated','complete')
            def verify_cleanup(states):
                for sid in sids:
                    r = client.sandbox(sid)
                    assert r['state'] in states and r['cleanup'] == 'complete'
                for cap in caps:
                    r = client.snapshot(cap)
                    assert (r['state'],r['cleanup']) == ('collected','complete')
                proof['public_cleanup'] = 'complete'
                for sid in sids:
                    r = record(sid)
                    assert r['phase'] == 'collected' and r['owner']['installation_id'] == i
                    obs = native.observe(r)
                    assert not any(obs['paths'].values())
                    assert not any(p.get('identity_start_matches') for p in obs['processes'].values())
                for cap in caps:
                    checkpoint = data_root/'checkpoints'
                    r = json.loads((checkpoint/f'capture-{cap}.json').read_bytes())
                    assert r['intent']['source']['capture'] == cap and r['phase'] == 'collected'
                    assert not any(os.path.lexists(checkpoint/f'capture-{cap}-{role}.bin')
                                   for role in ('state','memory','disk'))
                proof['native_cleanup'] = 'complete'
            try:
                exercise(client, ENDPOINT, token, cfg, complete, terminate, record, native,
                         report, sids, caps, database=DATABASE, installed_sdk=True)
            except Exception:
                cleanup_errors = []
                def recover(call, *args):
                    try:
                        call(*args)
                    except Exception as exc:
                        cleanup_errors.append(type(exc).__name__)
                if sids:
                    recover(failure_cleanup,client,sids[0],ENDPOINT,token,DATABASE,data_root,sids,caps,{})
                    for sid in sids:
                        recover(terminate,sid)
                    for cap in caps:
                        recover(lambda c:complete(client.delete_snapshot(c, 'installed-test-collect-'+c)),cap)
                    recover(verify_cleanup, ("terminated", "failed"))
                proof['failure_cleanup_errors'] = cleanup_errors
                raise
            assert len(set(sids)) == 3 and len(set(caps)) == 2
            verify_cleanup(("terminated",))
            d = report['observations']['desktop']
            entries = d['generations']
            assert d['completed_kvm_cycles'] == 2 and [t['binding']['generation'] for t in entries] == [1,2,3]
            assert entries[0]['installed_service_rejoined'] is True
            assert {t['viewer_sdk'] for t in entries} == {'python','rust'}
            results = [{k:v[k] for k in ('pid','start_ticks','ram_nonce_sha256')}
                       for v in (d['resident_ready'], d['resident_after_restore'])]
            assert results[0] == results[1] and results[0]['pid'] > 0
            browser = {k:d['browser'][k] for k in ('channel','os','version')}
            assert browser['version'] and browser['channel'] in ('chrome','msedge','chromium')
            proof.update(result='passed', completed_kvm_cycles=2, browser_generations=len(entries), python_rust=True,
                         same_process=True, installed_service_rejoined=True, resident=results[0], snapshot_ids=caps,
                         browser=browser, windows_edge_against_kvm=(browser['os'],browser['channel'])==('Windows','msedge'),
                         linux_chrome_against_kvm=(browser['os'],browser['channel'])==('Linux','chrome'),
                         frames=[{'generation':t['binding']['generation'],'before':t['before_input']['png_sha256'],
                                  'after':t['after_input']['png_sha256']} for t in entries])
    except Exception as err:
        # Exception repr and test trace locals may contain a ticket or private token.
        proof['error_type'] = type(err).__name__
        if isinstance(err, AssertionError) and err.args and isinstance(err.args[0], dict):
            if transition := transition_diagnostic(err.args[0].get("transition")):
                proof["transition"] = transition
            diagnostic = browser_diagnostic(err.args[0].get("diagnostic"))
            if diagnostic:
                proof["browser_failure"] = diagnostic
        proof['error_location'] = [f'{Path(t.filename).name}:{t.lineno}' for t in traceback.extract_tb(err.__traceback__)]
    with out.open('x', encoding='utf-8') as f:
        json.dump(proof, f, indent=2)
        f.write('\n')
    if proof['result'] != 'passed':
        if proof.get("transition"):
            print("Desktop transition",json.dumps(proof["transition"],sort_keys=True))
        raise SystemExit(f"installed desktop contract failed: {proof['error_type']} at {proof['error_location']}")


if __name__ == '__main__':
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--output', required=True, type=Path)
    run(p.parse_args().output)
