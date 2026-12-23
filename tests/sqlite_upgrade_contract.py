"""Run the Rust offline preflight on a populated database from the M4 source."""
from argparse import ArgumentParser
from contextlib import closing
import fcntl
import hashlib
import json
import os
from pathlib import Path
import shutil
import signal
import sqlite3
import subprocess
import tempfile
import time
import traceback
from uuid import uuid4


BASELINE = '40cf9eb7b18b48330749566cff857c152911ba46'
BASELINE_SCHEMA = 29
# Pin the expected destination independently of the binary being checked.
CANDIDATE_SCHEMA = 35
ROOT = Path(__file__).resolve().parents[1]


def git(*args):
    return subprocess.check_output(['git', '-c', f'safe.directory={ROOT}', '-C', str(ROOT), *args], timeout=20)


def sha(path):
    with path.open('rb') as data:
        return hashlib.file_digest(data, 'sha256').hexdigest()


def seed(path, installation, ids, *, pending=False):
    files = ['schema.sql', *(f'schema-v{x}.sql' for x in range(2, BASELINE_SCHEMA + 1))]
    inputs = {}
    with closing(sqlite3.connect(path)) as db:
        for number, name in enumerate(files, 1):
            relative = 'crates/store/src/' + name
            source = git('show', BASELINE + ':' + relative)
            inputs[relative] = hashlib.sha256(source).hexdigest()
            db.executescript(source.decode())
            if number == 1:
                db.execute("INSERT INTO meta VALUES('schema_version','1')")
        db.execute("INSERT INTO meta VALUES('installation_id',?)", (installation,))
        db.execute("""INSERT INTO sandboxes(id,desired,state,cleanup,payload,request,cpu_millis,memory_bytes,pids,create_operation)
                    VALUES(?, 'terminated', ?, ?, '{}', '{}', 1000, 268435456, 128, ?)""",
                   (ids['sandbox'], 'running' if pending else 'terminated',
                    'pending' if pending else 'complete', ids['operation']))
        db.execute("INSERT INTO operations(id,resource_id,kind,state,payload) VALUES(?,?,'create','succeeded','{}')",
                   (ids['operation'], ids['sandbox']))
        db.execute("INSERT INTO idempotency VALUES('sandbox:create','original-key',?,?)", ('a' * 64, ids['sandbox']))
        db.execute("""INSERT INTO artifacts(id,sandbox_id,desired,state,cleanup,payload,request,create_operation)
                       VALUES(?,?,'available','available','pending',?,'{}',?)""",
                   (ids['artifact'], ids['sandbox'], json.dumps({'sha256':'b'*64,'id':ids['artifact']}), ids['operation']))
        db.execute("""INSERT INTO managed_volumes(id,installation_id,generation,creation_id,profile,capacity_bytes,
                       request_sha256,request,phase,dispatched,reference,created_at)
                       VALUES(?,?,?,?,'local-firecracker',4194304,?,'{}','ready',1,?,'2026-12-01T00:00:00Z')""",
                   (ids['volume'], installation, ids['generation'], ids['creation'], 'c'*64,
                    json.dumps({'volume':ids['volume'],'generation':ids['generation']})))
        assert db.execute("SELECT value FROM meta WHERE key='schema_version'").fetchone() == (str(BASELINE_SCHEMA),)
        db.commit()
        assert db.execute('PRAGMA journal_mode=WAL').fetchone() == ('wal',)
    path.chmod(0o600)
    path.with_suffix('.worker.lock').touch(mode=0o600, exist_ok=False)
    return inputs


def retained(path):
    with closing(sqlite3.connect(path.as_uri() + '?immutable=1', uri=True)) as db:
        return {table: db.execute(f'SELECT * FROM {table}').fetchall()
                for table in ('sandboxes','operations','idempotency','artifacts','managed_volumes')}


def stop_before_publish(command, directory, source, final, report):
    strace = shutil.which('strace')
    assert strace, 'the isolated interruption check requires strace'
    original = sha(source)
    trace = directory / 'publication.trace'
    process = subprocess.Popen([strace, '-f', '--kill-on-exit', '-o', str(trace),
                                '-e', 'trace=renameat2', '-e', 'inject=renameat2:delay_enter=30s', *command],
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True)
    scratch = None
    try:
        until = time.monotonic() + 10
        while time.monotonic() < until and process.poll() is None:
            partials = list(directory.glob('.goldenhoop-upgrade-*'))
            if len(partials) == 1 and (partials[0]/'upgrade.json').is_file():
                try:
                    ready = json.loads((partials[0]/'upgrade.json').read_bytes())
                except json.JSONDecodeError:
                    time.sleep(.02)
                    continue
                scratch = partials[0]
                break
            time.sleep(.02)
        assert scratch and process.poll() is None and not final.exists(), 'no live prepublication boundary'
        assert ready['backup_sha256']==original and ready['migrated_sha256']==sha(scratch/'migrated.sqlite3')
    finally:
        if process.poll() is None:
            os.killpg(process.pid, signal.SIGKILL)
        stdout, stderr = process.communicate(timeout=15)
    assert process.returncode==-signal.SIGKILL and not stdout, stderr.decode(errors='replace')
    assert sha(source)==original and not final.exists()
    assert scratch.parent==directory and not scratch.is_symlink()
    shutil.rmtree(scratch)
    assert not scratch.exists()
    trace.unlink()
    report['interrupted_publication'] = dict(original_sha256=original, original_unchanged=True,
                                              final_absent=True, exact_partial_collected=True)
    report['cases'].append('interrupted_after_real_migration_before_atomic_publication')


def exercise(args, directory, report):
    installation = str(uuid4())
    ids = {name: str(uuid4()) for name in ('sandbox','operation','artifact','volume','generation','creation')}
    source, final = directory/'control.db', directory/'upgrade'
    report['baseline_schema_sources'] = seed(source, installation, ids)
    report.update(installation=installation, retained_subjects=ids)

    def command(*, path=source, target=final, identity=installation, schema=BASELINE_SCHEMA):
        return [str(args.binary), '--database', str(path), 'prepare-sqlite-upgrade',
                '--installation', identity, '--from-schema', str(schema), '--output', str(target)]

    def call(**kwargs):
        return subprocess.run(command(**kwargs),
                              capture_output=True, text=True, encoding='utf-8', timeout=35)

    def refuse(label, text=None, target=final, *, path=source, **kwargs):
        before = sha(path)
        rc = call(target=target, path=path, **kwargs)
        assert rc.returncode and not rc.stdout, (label, rc.stdout, rc.stderr)
        if text:
            assert text in rc.stderr, (label, rc.stderr)
        assert sha(path) == before and not list(directory.glob('.goldenhoop-upgrade-*'))
        if label != 'output_collision_preserved':
            assert not target.exists(), label
        report['cases'].append(label)

    with source.with_suffix('.worker.lock').open('r+b') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        refuse('original_worker_lock_fences_preparation', 'original worker still owns')
    refuse('other_installation_identity_refused', 'installation or schema differs', identity=str(uuid4()))
    refuse('wrong_source_schema_refused', 'installation or schema differs', schema=30)
    final.mkdir(mode=0o700)
    token = final/'unrelated'
    token.write_bytes(b'untouched')
    refuse('output_collision_preserved', 'output already exists')
    assert token.read_bytes()==b'untouched'
    token.unlink()
    final.rmdir()

    active = directory/'active.db'
    seed(active, installation, ids, pending=True)
    refuse('live_sandbox_requires_drain', '1 sandbox resources', path=active)
    with closing(sqlite3.connect(source)) as db:
        db.execute('CREATE TABLE fixture_committed_wal(value TEXT)')
        assert source.with_name(source.name+'-wal').stat().st_size>0
        refuse('real_wal_requires_recovery_with_previous_version', 'SQLite sidecars remain')

    broken = directory/'migration-conflict.db'
    seed(broken, installation, ids)
    with closing(sqlite3.connect(broken)) as db:
        db.execute('CREATE TABLE sandbox_pools(candidate_conflict TEXT)')
    refuse('real_sql_migration_failure_does_not_publish_or_modify_source', path=broken)
    if args.interruption_check:
        stop_before_publish(command(), directory, source, final, report)
    after = call()
    assert after.returncode==0, (after.stdout, after.stderr)
    result = json.loads(after.stdout)
    assert result==json.loads((final/'upgrade.json').read_bytes())
    assert result['installation']==installation and result['from_schema']==BASELINE_SCHEMA and result['to_schema']==CANDIDATE_SCHEMA
    assert result['source_sha256']==result['backup_sha256']==sha(source)==sha(final/'backup.sqlite3')
    assert result['migrated_sha256']==sha(final/'migrated.sqlite3')!=result['backup_sha256']
    assert retained(source)==retained(final/'backup.sqlite3')==retained(final/'migrated.sqlite3')
    assert {p.name for p in final.iterdir()}=={'backup.sqlite3','migrated.sqlite3','upgrade.json'}
    modes = report['published_access_modes'] = {p.name:oct(p.stat().st_mode&0o777) for p in (final,*final.iterdir())}
    assert modes[final.name]=='0o700' and all(modes[p.name]=='0o600' for p in final.iterdir()), modes
    with closing(sqlite3.connect((final/'migrated.sqlite3').as_uri()+'?immutable=1', uri=True)) as db:
        assert db.execute("SELECT value FROM meta WHERE key='schema_version'").fetchone() == (str(CANDIDATE_SCHEMA),)
        assert db.execute("PRAGMA foreign_key_check").fetchall() == []
        assert db.execute('SELECT COUNT(*) FROM sandbox_batch_members').fetchone()==(0,)
        assert db.execute('SELECT COUNT(*) FROM sandbox_batches').fetchone()==(0,)
        assert db.execute('SELECT COUNT(*) FROM sandbox_pools').fetchone()==(0,)
        assert db.execute('SELECT COUNT(*) FROM desktop_workspace_generations').fetchone()==(0,)
    assert not list(directory.glob('.goldenhoop-upgrade-*'))
    report['cases'].append('offline_upgrade_preserves_original_bytes_and_exact_retained_rows')
    if args.interruption_check:
        report['interrupted_publication']['same_destination_retry_succeeded'] = True
    report['upgrade_receipt'] = result


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--source-commit')
    parser.add_argument('--interruption-check', action='store_true')
    args = parser.parse_args()
    args.binary = args.binary.resolve(strict=True)
    head = git('rev-parse','HEAD').decode().strip()
    report = dict(scope='actual Rust preflight on pinned historical DDL; no runtime upgrade', baseline_commit=BASELINE,
                  checkout_base_commit=head, binary_sha256=sha(args.binary), interruption_required=args.interruption_check,
                  sqlite_version=sqlite3.sqlite_version, cases=[], result='failed', cleanup='unknown')
    files = ('Cargo.lock','crates/control/Cargo.toml','crates/control/src/main.rs','crates/control/src/upgrade.rs',
             'crates/store/src/lib.rs','tests/sqlite_upgrade_contract.py')
    report['source_files_sha256'] = {name:sha(ROOT/name) for name in files}
    if args.source_commit:
        assert args.source_commit == head
        assert all(hashlib.sha256(git('show', head+':'+name)).hexdigest()==value
                   for name,value in report['source_files_sha256'].items())
        report['source_commit'] = head
    try:
        with tempfile.TemporaryDirectory(prefix='goldenhoop-sqlite-upgrade-') as scratch:
            exercise(args, Path(scratch), report)
            report['result'] = 'passed'
    except Exception as error:
        report['error'] = str(error)
        report['failure_site'] = [dict(file=Path(frame.filename).name, line=frame.lineno, function=frame.name)
                                  for frame in traceback.extract_tb(error.__traceback__)[-6:]]
    report['cleanup'] = 'complete' if 'scratch' in locals() and not Path(scratch).exists() else 'unknown'
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open('x', encoding='utf8') as file:
        json.dump(report, file, indent=2)
        file.write('\n')
    print(json.dumps({k:report[k] for k in ('result','cleanup','cases','checkout_base_commit')}, indent=2))
    if report['result'] != 'passed' or report['cleanup'] != 'complete':
        raise SystemExit(report.get('error','fixture collection unconfirmed'))


if __name__ == '__main__':
    main()
