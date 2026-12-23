"""Offline desktop packaging and installation safety. These are not KVM workload tests."""
from contextlib import closing, redirect_stderr
from io import StringIO
import json
import errno
import hashlib
import os
from pathlib import Path
import random
import socket
import sqlite3
import subprocess
import sys
import tarfile
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch
import uuid
import zlib

ROOT = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT/'scripts'), str(ROOT/'packaging/desktop')]
import build_desktop_bundle as builder
import desktopctl as ctl


def memory_fixture():
    block = random.Random(33).randbytes(ctl.PACK_BLOCK)
    modified = b"x" * ctl.PACK_PAGE + block[ctl.PACK_PAGE:]
    return block + modified + block + bytes(ctl.PACK_BLOCK) + b"a" * ctl.PACK_BLOCK + b"tail"


def make_source(folder):
    files = {k:k.encode() for k in ctl.FILES-{ctl.MANIFEST}}
    files['config/firecracker-instance.service'] = (ROOT/'packaging/systemd/goldenhoop-firecracker@.service').read_bytes()
    files['config/policy.json'] = (ROOT/'packaging/desktop/policy.json').read_bytes()
    archive = builder.write_archive(folder/'build', '0.1.0-beta.3', 'a'*40, files)
    source = folder/'source'
    with tarfile.open(archive) as tar:
        for m in tar:
            assert m.isfile() and m.name.startswith('goldenhoop-desktop/')
            dest = source / m.name.removeprefix('goldenhoop-desktop/')
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_bytes(tar.extractfile(m).read())
    return files, source, archive


NODE=dict(cpu_millis=6000,memory_mib=8192,free_mib=65536)
def planned(dest, manifest, inputs, commands_only):
    assert inputs==NODE
    return dict(capacity=dict(cpu_millis=5000,memory_bytes=6553*1024**2,max_vms=5),
                checkpoints=dict(max_bytes=24*1024**3,max_checkpoints=9),
                max_resources=dict(cpu_millis=5000,memory_bytes=5*1024**3,pids=256),
                max_ttl_seconds=86400)


class DesktopBundle(unittest.TestCase):
    def test_package_rejects_an_obsolete_desktop_launcher(self):
        reviewed = (ROOT / "images/microvm/desktop/desktop.py").read_bytes()
        builder.verify_launcher(reviewed)
        cached = reviewed.replace(b"wait_for(banner)", b"wait_for(observe)")
        with self.assertRaisesRegex(ValueError, "desktop launcher"):
            builder.verify_launcher(cached)

    @unittest.skipUnless(sys.platform == "linux", "uses the Linux downloader's file size limit")
    def test_checkpoint_download_cannot_exceed_the_local_ledger_size(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder)/"oversize"
            command = """import pathlib, sys
try:
    pathlib.Path(sys.argv[1]).write_bytes(bytes(8192))
except OSError:
    sys.exit(2)
"""
            with self.assertRaises(subprocess.CalledProcessError):
                ctl.command(sys.executable, "-c", command, path, file_limit=4096)
            self.assertLessEqual(path.stat().st_size, 4096)
            path.write_bytes(bytes(8192))

    def test_checkpoint_packing_preserves_page_deltas_duplicates_holes_and_partial_tail(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            source, packed, target = root/"input", root/"packed", root/"decoded"
            content = memory_fixture()
            source.write_bytes(content)
            size, digest = len(content), ctl.sha(source)
            self.assertEqual(ctl.pack_checkpoint(source, packed, size, digest), packed)
            self.assertLess(packed.stat().st_size, size // 4)
            stats = ctl.unpack_checkpoint(packed, target, size, digest)
            self.assertEqual(stats, {"zero_bytes":ctl.PACK_BLOCK, "reused_bytes":ctl.PACK_BLOCK,
                                     "unchanged_pages":63})
            self.assertEqual(target.read_bytes(), content)
            encoded = packed.read_bytes()
            packed.unlink()
            self.assertEqual(ctl.pack_checkpoint(source, packed, size, digest), packed)
            self.assertEqual(packed.read_bytes(), encoded)
            packed.unlink()
            source.write_bytes(random.Random(27).randbytes(size))
            self.assertEqual(ctl.pack_checkpoint(source, packed, size, ctl.sha(source)), source)
            self.assertFalse(packed.exists())

    def test_checkpoint_decoder_bounds_references_compression_and_whole_archive(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            source, packed = root/"input", root/"packed"
            source.write_bytes(memory_fixture())
            size, digest = source.stat().st_size, ctl.sha(source)
            ctl.pack_checkpoint(source, packed, size, digest)
            encoded = packed.read_bytes()
            header = ctl.PACK_MAGIC + bytes.fromhex(digest)
            bad_frames = [
                ctl.PACK_FRAME.pack(ctl.REPEAT, 0, bytes(32)),
                ctl.PACK_FRAME.pack(ctl.RAW, 2**32 - 1, bytes(32)),
                ctl.PACK_FRAME.pack(ctl.ZERO, 0, bytes(32)),
            ]
            cases = [encoded[:-1], encoded + b"x", encoded[:-1] + bytes([encoded[-1] ^ 1]),
                     b"x" + encoded[1:], encoded[:80], encoded[:200] + b"x" + encoded[201:]]
            for frame in bad_frames:
                cases.append(header + frame + hashlib.sha256(header + frame).digest())
            for index, malformed in enumerate(cases):
                with self.subTest(case=index), self.assertRaises(ValueError):
                    packed.write_bytes(malformed)
                    ctl.unpack_checkpoint(packed, root/f"output-{index}", size, digest)
            compressed = zlib.compress(bytes(ctl.PACK_BLOCK))
            for case in (compressed + compressed, compressed[:-1], zlib.compress(bytes(2 * ctl.PACK_BLOCK))):
                with self.assertRaises(ValueError):
                    ctl.inflate_checkpoint(case, ctl.PACK_BLOCK)

    @unittest.skipUnless(sys.platform == 'linux', 'uses the Linux TCP state table')
    def test_port_probe_distinguishes_a_retired_connection_from_an_owned_port(self):
        with socket.create_server(('127.0.0.1', 0)) as server:
            addr = server.getsockname()
            with patch.object(ctl, 'PORT', addr[1]):
                with self.assertRaises(OSError) as busy:
                    ctl.api_port_free()
                self.assertEqual(busy.exception.errno, errno.EADDRINUSE)
            with socket.create_connection(addr, timeout=2) as client, server.accept()[0] as peer:
                # Order the FINs so that the former server port enters TIME_WAIT.
                peer.shutdown(socket.SHUT_WR)
                self.assertEqual(client.recv(1), b'')
                client.shutdown(socket.SHUT_WR)
                self.assertEqual(peer.recv(1), b'')
        with patch.object(ctl, 'PORT', addr[1]):
            self.assertIs(ctl.api_port_free(), False)  # retry, not proof of availability
        for reuse in (0, 1):
            with self.subTest(reuse=reuse), socket.socket() as owner:
                owner.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, reuse)
                owner.bind(('127.0.0.1', 0))
                port = owner.getsockname()[1]
                with patch.object(ctl, 'PORT', port):
                    with self.assertRaises(OSError) as busy:
                        ctl.api_port_free()
                    self.assertEqual(busy.exception.errno, errno.EADDRINUSE)
                owner.listen(1)
        with patch.object(ctl, 'PORT', port):
            self.assertTrue(ctl.api_port_free())

    def test_archive_is_deterministic_complete_and_no_clobber(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            files, src, archive = make_source(root)
            another = builder.write_archive(root/'second', '0.1.0-beta.3', 'a'*40, files)
            self.assertEqual(archive.read_bytes(), another.read_bytes())
            with self.assertRaises(FileExistsError):
                builder.write_archive(archive.parent, '0.1.0-beta.3', 'a'*40, files)
            m = ctl.metadata(src)
            ctl.ensure_assets(src, root/'unused', m, check=True)
            self.assertFalse((root/'unused').exists())
            for bad in ('v0.1.0','0.1.0-beta.03','../../outside'):
                with self.assertRaises(ValueError):
                    builder.write_archive(root/'third', bad, 'a'*40, files)
            self.assertFalse((root/'third').exists())

    def test_manifest_rejects_extra_missing_linked_or_wrong_artifact(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            _, src, _ = make_source(root)
            m = ctl.metadata(src)
            (src/'boot/kernel').write_bytes(b'x'*m['files']['boot/kernel']['size'])
            with self.assertRaisesRegex(ValueError, 'digest'):
                ctl.ensure_assets(src, root/'unused', m, check=True)
            for bad in ('../escape','/etc/shadow'):
                m['files'][bad] = m['files']['boot/kernel']
                (src/ctl.MANIFEST).write_text(json.dumps(m))
                with self.assertRaisesRegex(ValueError, 'incomplete'):
                    ctl.metadata(src)
                del m['files'][bad]
            del m['files']['boot/kernel']
            (src/ctl.MANIFEST).write_text(json.dumps(m))
            with self.assertRaises(ValueError):
                ctl.metadata(src)

    def test_accept_only_the_checked_upstream_pair_and_kernel(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            tgz = root/'pair.tgz'
            files = {n:root/n for n in ('firecracker','jailer','kernel')}
            for n,p in files.items():
                p.write_bytes(n.encode())
            with tarfile.open(tgz, 'w:gz') as tar:
                for name in ('firecracker','jailer'):
                    tar.add(files[name], arcname=f'v2/{name}-v2-x86_64', recursive=False)
            pins = {'firecracker':{'sha256':ctl.sha(tgz),'version':'2'},
                    'kernel':{'size':files['kernel'].stat().st_size,'sha256':ctl.sha(files['kernel'])}}
            builder.check_upstream(pins, files, tgz)
            for k in ('jailer','kernel'):
                files[k].write_text('mixed inputs')
                with self.assertRaises(ValueError):
                    builder.check_upstream(pins, files, tgz)
                files[k].write_bytes(k.encode())

    @patch.object(ctl,'native_policy',side_effect=planned)
    def test_fixed_endpoint_unit_pins_and_short_socket_path(self,planner):
        with tempfile.TemporaryDirectory() as d:
            _, src, _ = make_source(Path(d))
            i = str(uuid.uuid4())
            m = ctl.metadata(src)
            c = ctl.config(src, m, i,inputs=NODE)
            planner.assert_called_once_with(src,m,NODE,False)
            self.assertEqual(c['image'], 'sha256:'+c['desktop_rootfs_sha256'])
            self.assertGreater(c['checkpoints']['max_bytes'], 10*1024**3)
            self.assertLess(len(str(ctl.NATIVE.as_posix()+'/vm/'+'f'*12+'/j/firecracker/'+i+'/root/vsock.sock')), 108)
            for agent in (None,'sha256:'+'a'*64):
                u = ctl.units(src,c['image'],i,agent)
                self.assertIn('LoadCredential=', u[ctl.API])
                self.assertIn('127.0.0.1:17892',u[ctl.API])
                self.assertIn('FileDescriptorStorePreserve=yes',u[ctl.MANAGER.format(i)])
                self.assertIn(('both --agent-image '+agent) if agent else 'firecracker --firecracker-config',u[ctl.WORKER])
                self.assertNotIn('allow-runc-development',u[ctl.WORKER])
            manager = ctl.units(src,c["image"],i,scheduled=True,node_only=True)
            self.assertEqual(set(manager), {ctl.MANAGER.format(i)})
            self.assertNotIn("goldenhoopd", manager[ctl.MANAGER.format(i)])
            with self.assertRaises(ValueError):
                ctl.units(src,c["image"],i,node_only=True)
            cli_units=ctl.units(src,c['image'],i,commands_only=True)
            self.assertIn('--disable-desktop',cli_units[ctl.API])
            for value in ('--desktop-origin','--desktop-assets','GOLDENHOOP_DESKTOP_IMAGE','--agent-image'):
                self.assertFalse(any(value in unit for unit in cli_units.values()))
            commands=ctl.config(src,m,i,True,NODE)
            self.assertNotIn('desktop_rootfs_sha256',commands)
            self.assertGreaterEqual(commands['max_resources']['memory_bytes'],1024**3)
            self.assertGreaterEqual(commands['max_ttl_seconds'],1800)
            # Compare the actual packaged policies. Firecracker reserves VMM
            # overhead and its checkpoint manager before writing any VM journal.
            reserve = (256 + 768 + 128) * 1024**2
            self.assertIn('checkpoints', commands)
            # Reserve the manager once and the guest plus VMM overhead for every advertised desktop.
            slots = c['capacity']['max_vms']
            self.assertEqual(slots, 5)
            required = (768 + 128) * 1024**2 + slots * ((512 + 256) * 1024**2)
            self.assertGreaterEqual(c['capacity']['memory_bytes'], required)
            self.assertGreaterEqual(c['capacity']['cpu_millis'], slots * 1000)
            self.assertGreaterEqual(commands['capacity']['memory_bytes'] - reserve, 1024**3)
            self.assertEqual(ctl.endpoint({'commands_only':True}),{'mode':'commands-only','endpoint':'http://127.0.0.1:17892'})

    def test_do_not_claim_available_if_runtime_or_memory_missing(self):
        fc = {'id':'local-firecracker','availability':'available','capabilities':['files','commands','memory_snapshot']}
        docker = {'id':'local-gvisor','availability':'available','capabilities':['commands']}
        self.assertTrue(ctl.profile_ok([fc], None))
        self.assertTrue(ctl.profile_ok([fc,docker], 'sha256:'+'e'*64))
        self.assertFalse(ctl.profile_ok([fc], 'sha256:'+'e'*64))
        self.assertFalse(ctl.profile_ok([{**fc,'capabilities':['commands']}], None))

    def test_command_only_smoke_checks_returned_bytes_and_command_cleanup(self):
        path='/v1/sandboxes/'+str(uuid.uuid4()); eid=str(uuid.uuid4())
        flag={'corrupt':False, 'cleanup':'complete'}
        written={}
        def api(p,method='GET',data=None,key=None):
            if method=='PUT':
                self.assertEqual((p,data['path']),(path+'/files','install-proof'))
                written['data']=data['data_base64']
            elif method=='POST':
                self.assertEqual((p,data['argv']),(path+'/commands',['/bin/cp','/workspace/install-proof','/workspace/install-proof.copy']))
                return {'id':eid}
            elif p=='/v1/executions/'+eid:
                return {'state':'succeeded','exit_code':0,'cleanup':flag['cleanup']}
            else:
                self.assertEqual(p,path+'/files?path=install-proof.copy&max_bytes=24')
                return {'data_base64':'' if flag['corrupt'] else written['data']}
        with patch.object(ctl,'http',side_effect=api):
            fields = {}
            self.assertEqual(ctl.command_smoke(path,fields),{'command':True,'files':'verified','desktop':'disabled'})
            self.assertEqual(fields, {'execution_id':eid,'state':'succeeded'})
            flag['corrupt']=True
            with self.assertRaisesRegex(ValueError,'different file content'): ctl.command_smoke(path,{})
            flag['corrupt']=False;flag['cleanup']='pending'
            with self.assertRaisesRegex(ValueError,'command failed'): ctl.command_smoke(path,{})

    def test_create_http_rejection_reports_status_without_guessing_a_sandbox_to_delete(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            (root/'firecracker.json').write_text(json.dumps({'image':'sha256:'+'a'*64}))
            rejection = ctl.error.HTTPError('http://localhost/v1/sandboxes', 422, 'private detail', {}, None)
            messages = StringIO()
            with patch.object(ctl, 'ETC', root), patch.object(ctl, 'ready', return_value={'mode':'commands-only'}), \
                 patch.object(ctl, 'http', side_effect=rejection) as api, redirect_stderr(messages):
                with self.assertRaises(ctl.error.HTTPError) as caught:
                    ctl.smoke()
            self.assertIs(caught.exception, rejection)
            self.assertEqual(api.call_count, 1)
            self.assertEqual(json.loads(messages.getvalue().removeprefix('goldenhoop-smoke: ')),
                             {'stage':'create', 'sandbox_id':None, 'http_status':422})

    def test_smoke_preserves_create_error_and_requires_both_collection_receipts(self):
        sid, inst, create, delete, other = (str(uuid.uuid4()) for _ in range(5))
        path = '/v1/sandboxes/' + sid
        cases = (
            ('collected', None), ('public_pending', 'receipts did not agree'),
            ('native_missing', 'native collection receipt missing'), ('wrong_installation', 'receipts did not agree'),
            ('wrong_public_id', 'receipts did not agree'), ('delete_failed', 'conflict'),
            ('create_failed_no_record', 'create operation .*quota_exceeded'),
        )
        for case, failure in cases:
            with self.subTest(case=case), tempfile.TemporaryDirectory() as d:
                root = Path(d)
                (root/'records').mkdir()
                (root/'firecracker.json').write_text(json.dumps({'image':'sha256:'+'a'*64}))
                if case not in ('native_missing', 'create_failed_no_record'):
                    (root/'records'/(sid+'.json')).write_text(json.dumps({'phase':'collected', 'owner':{
                        'sandbox_id':sid, 'installation_id':other if case == 'wrong_installation' else inst}}))
                calls = []
                def api(p, method='GET', data=None, key=None):
                    calls.append((method, p))
                    if method == 'POST':
                        self.assertEqual((p, data), ('/v1/sandboxes', {'profile':'local-firecracker','image':'sha256:'+'a'*64}))
                        return {'sandbox':{'id':sid}, 'operation':{'id':create,'resource_id':sid}}
                    if method == 'DELETE':
                        self.assertTrue(key)
                        self.assertEqual(p, path)
                        return {'id':delete,'resource_id':sid}
                    if p == path:
                        return {'id':other if case == 'wrong_public_id' else sid, 'state':'terminated',
                                'cleanup':'pending' if case == 'public_pending' else 'complete'}
                    oid = p.removeprefix('/v1/operations/')
                    self.assertIn(oid, (create, delete))
                    code = ('quota_exceeded' if oid == create and case == 'create_failed_no_record' else
                            'conflict' if oid == delete and case == 'delete_failed' else None)
                    return {'id':oid, 'resource_id':sid, 'state':'failed' if code else 'succeeded',
                            'error':{'code':code, 'message':'secret guest text'} if code else None}
                messages = StringIO()
                with patch.multiple(ctl, ETC=root, NATIVE=root), redirect_stderr(messages), \
                     patch.object(ctl, 'ready', return_value={'installation_id':inst, 'mode':'commands-only'}), \
                     patch.object(ctl, 'http', side_effect=api), patch.object(ctl, 'command_smoke', return_value={'command':True}) as work:
                    if failure:
                        with self.assertRaisesRegex(ValueError, failure):
                            ctl.smoke()
                    else:
                        self.assertEqual(ctl.smoke(), {'sandbox_id':sid,'profile':'local-firecracker','cleanup':'complete','command':True})
                self.assertEqual(calls.count(('DELETE', path)), 1)
                self.assertEqual(calls.count(('GET', path)), int(case != 'delete_failed'))
                self.assertEqual(work.call_count, int(case != 'create_failed_no_record'))
                rows = [json.loads(line.removeprefix('goldenhoop-smoke: ')) for line in messages.getvalue().splitlines()]
                if case == 'create_failed_no_record':
                    self.assertEqual([r['stage'] for r in rows], ['create', 'collection'])
                    self.assertEqual(rows[0]['operation_id'], create)
                    self.assertEqual(rows[0]['code'], 'quota_exceeded')
                    self.assertEqual(rows[1]['native_phase'], 'missing')
                    self.assertNotIn('secret guest text', messages.getvalue())
                elif case == 'delete_failed':
                    self.assertEqual([(r['stage'], r['operation_id'], r['code']) for r in rows], [('delete', delete, 'conflict')])
                elif failure:
                    self.assertEqual([r['stage'] for r in rows], ['collection'])
                else:
                    self.assertEqual(rows, [])

    def test_retirement_preserves_even_a_hibernated_workspace(self):
        with tempfile.TemporaryDirectory() as d:
            db = Path(d)/'d.sqlite'
            with closing(sqlite3.connect(db)) as c, c:
                c.executescript('CREATE TABLE sandboxes(state TEXT,cleanup TEXT,handle TEXT); CREATE TABLE snapshots(state TEXT,payload TEXT);'
                                'CREATE TABLE artifacts(state TEXT,cleanup TEXT);')
                c.execute("INSERT INTO sandboxes VALUES('terminated','complete',NULL)")
                c.execute("INSERT INTO snapshots VALUES('ready',?)", ('{"cleanup":"pending"}',))
            with patch.object(ctl,'DATABASE',db):
                with self.assertRaisesRegex(ValueError, 'snapshots'):
                    ctl.quiet_database()
                with closing(sqlite3.connect(db)) as c, c:
                    self.assertEqual(c.execute("SELECT state FROM snapshots").fetchone(),('ready',))
                    c.execute("UPDATE snapshots SET state='collected',payload=?", ('{"cleanup":"complete"}',))
                    c.execute("INSERT INTO artifacts VALUES('deleted',NULL)")
                with self.assertRaisesRegex(ValueError, 'artifacts'):
                    ctl.quiet_database()
                with closing(sqlite3.connect(db)) as c, c:
                    c.execute("UPDATE artifacts SET cleanup='complete'")
                    c.execute("INSERT INTO sandboxes VALUES('failed','complete',NULL)")
                ctl.quiet_database()
                for cleanup, handle in [('pending', None), ('complete', 'retained'), (None, None)]:
                    with closing(sqlite3.connect(db)) as c, c:
                        c.execute("UPDATE sandboxes SET cleanup=?,handle=? WHERE state='failed'", (cleanup,handle))
                    with self.assertRaisesRegex(ValueError, 'sandboxes'):
                        ctl.quiet_database()


@unittest.skipUnless(sys.platform=='linux' and os.getuid()==0, 'requires a disposable root Linux filesystem')
class RootSafety(unittest.TestCase):
    def test_s3_checkpoint_requires_a_local_receipt_and_validates_each_readback(self):
        for memory in (b"fixture-memory", memory_fixture()):
            with self.subTest(size=len(memory)):
                self.checkpoint_roundtrip(memory)

    def checkpoint_roundtrip(self, memory):
        with tempfile.TemporaryDirectory(dir="/var/lib") as folder:
            root = Path(folder)
            objects = root / "checkpoints"
            objects.mkdir(mode=0o700)
            instance, capture = str(uuid.uuid4()), str(uuid.uuid4())
            roles = ("state","memory","disk")
            manifest = {"source":{"installation":instance,"capture":capture}}
            for role in roles:
                path = objects/f"capture-{capture}-{role}.bin"
                path.write_bytes(memory if role == "memory" else ("fixture-"+role).encode())
                path.chmod(0o400)
                manifest[role] = {"sha256":ctl.sha(path),"size_bytes":path.stat().st_size}
            data = {"phase":"ready","producer_settled":True,"manifest":manifest,
                    "reference":dict(manifest["source"],manifest_sha256="d"*64)}
            (objects/f"capture-{capture}.json").write_bytes(ctl.document(data))
            args = SimpleNamespace(action="archive-checkpoint", capture=capture, bucket="test-bucket",
                                   endpoint="https://storage.invalid")
            remote = {}
            def transport(*cmd, **_):
                if "--sse" in cmd:
                    self.assertEqual(cmd[-1], "AES256")
                    remote[cmd[-3]] = Path(cmd[-4]).read_bytes()
                else:
                    Path(cmd[-1]).write_bytes(remote[cmd[-2]])
            with patch.object(ctl,"NATIVE",root), patch.object(ctl,"check_installed",return_value=instance), \
                    patch.object(ctl,"stopped_desktop",return_value={"phase":"drained"}), \
                    patch.object(ctl.shutil,"which",return_value="/usr/bin/aws"), patch.object(ctl,"command",transport):
                state = objects/f"capture-{capture}-state.bin"
                state.chmod(0o600)
                with self.assertRaisesRegex(ValueError, "read-only"):
                    ctl.transfer_checkpoints(args)
                self.assertFalse(remote)
                state.chmod(0o400)
                receipt = ctl.transfer_checkpoints(args)
                self.assertEqual(receipt["result"],"verified_s3_copy")
                self.assertEqual(len(remote),3)
                memory_url = next(key for key in remote if "/memory-" in key)
                stats = receipt["storage"]["memory"]
                self.assertEqual(stats["raw_bytes"], len(memory))
                self.assertEqual(stats["stored_bytes"], len(remote[memory_url]))
                if len(memory) >= 4 * ctl.PACK_BLOCK:
                    self.assertLess(stats["stored_bytes"], len(memory) // 4)
                else:
                    self.assertEqual(remote[memory_url], memory)
                args.action = "fetch-checkpoint"
                with self.assertRaises(ValueError):
                    ctl.transfer_checkpoints(args)
                (objects/f"capture-{capture}-memory.bin").unlink()
                original, remote[memory_url] = remote[memory_url], remote[memory_url][:-1]
                with self.assertRaises(ValueError):
                    ctl.transfer_checkpoints(args)
                self.assertFalse((objects/f"recovery-{capture}").exists())
                self.assertEqual(list(objects.glob(".s3-*")), [])
                remote[memory_url] = original
                with patch.object(ctl, "stopped_desktop", side_effect=[{"phase":"drained"}, {"phase":"changed"}]):
                    with self.assertRaisesRegex(ValueError, "installation changed"):
                        ctl.transfer_checkpoints(args)
                self.assertFalse((objects/f"recovery-{capture}").exists())
                self.assertEqual(list(objects.glob(".s3-*")), [])
                for _ in range(2):
                    self.assertEqual(ctl.transfer_checkpoints(args)["result"],"staged")
                self.assertEqual((objects/f"recovery-{capture}/memory").read_bytes(), memory)
                self.assertEqual(set(p.name for p in (objects/f"recovery-{capture}").iterdir()), set(roles))
                unexpected = objects/f"recovery-{capture}/unexpected"
                unexpected.write_bytes(b"preserve")
                with self.assertRaisesRegex(ValueError, "unexpected files"):
                    ctl.transfer_checkpoints(args)
                self.assertEqual(unexpected.read_bytes(), b"preserve")
                args.endpoint = "http://storage.invalid"
                with self.assertRaises(ValueError):
                    ctl.transfer_checkpoints(args)

    def test_read_only_plan_interrupted_install_resume_and_refuse_changed_unit(self):
        # Real permissions, bytes, receipts and kernel socket bind; stub external services, not KVM.
        with tempfile.TemporaryDirectory(dir='/root') as d:
            root=Path(d); _,src,_=make_source(root)
            paths={'ETC':root/'config', 'OPT':root/'opt', 'STATE':root/'state', 'NATIVE':root/'state/n',
                   'DATABASE':root/'api/db', 'API_DATA':root/'api', 'COMMAND':root/'launcher',
                   'UNITS':root/'units'}
            paths['UNITS'].mkdir()
            i=str(uuid.uuid4()); version='0.1.0-beta.3'
            interrupted=True; changes=[]
            def fake_sc(*args,**unused):
                nonlocal interrupted
                changes.append(args)
                if interrupted and args==('enable','--now',ctl.API):
                    interrupted=False
                    raise RuntimeError('injected API startup interruption')
                return ''
            def unit_property(unit,field):
                path=paths['UNITS']/unit
                return {'FragmentPath':str(path) if path.exists() else '', 'DropInPaths':'',
                        'ActiveState':'inactive', 'LoadState':'loaded' if path.exists() else 'not-found'}[field]
            def fake_http(path):
                if path=='/healthz':
                    return {'version':version,'worker_ready':True,'installation_id':i}
                self.assertEqual(path,'/v1/profiles')
                return [{'id':'local-firecracker','availability':'available','capabilities':['commands','files','memory_snapshot']}]
            with patch.object(ctl,'capacity_inputs',return_value=NODE) as measured, patch.object(ctl,'native_policy',side_effect=planned), \
                 patch.multiple(ctl,**paths, PORT=0), patch.object(ctl,'requirements'), \
                 patch.object(ctl,'unit_property',side_effect=unit_property),patch.object(ctl,'sc',side_effect=fake_sc), \
                 patch.object(ctl,'namespace_ready',return_value=True),patch.object(ctl,'http',side_effect=fake_http), \
                 patch.object(ctl.shutil,'disk_usage',return_value=SimpleNamespace(free=32*1024**3)):
                before=set(root.rglob('*'))
                self.assertEqual(ctl.install(src,True,None)['plan'],'new')
                self.assertEqual(set(root.rglob('*')),before)
                self.assertEqual(changes,[])
                with self.assertRaisesRegex(RuntimeError,'interruption'): ctl.install(src,False,None)
                token=paths['ETC']/'token'; disk=paths['OPT']/version/'boot/rootfs.ext4'
                original=(token.read_bytes(),token.stat().st_ino,disk.stat().st_ino)
                self.assertEqual(ctl.install(src,False,None)['installation_id'],i)
                self.assertEqual(original,(token.read_bytes(),token.stat().st_ino,disk.stat().st_ino))
                self.assertEqual(ctl.check_installed(),i)
                self.assertEqual(measured.call_count,2)  # preview and initial install only
                changes.clear()
                with self.assertRaisesRegex(ValueError,'another version, mode'): ctl.install(src,False,'sha256:'+'f'*64)
                with self.assertRaisesRegex(ValueError,'another version, mode'): ctl.install(src,False,None,True)
                with self.assertRaisesRegex(ValueError,'cannot enable'): ctl.install(src,False,'sha256:'+'f'*64,True)
                self.assertEqual(changes,[])
                # Foreign overrides and tampering must stop any attempted owner-specific operation.
                unit=paths['UNITS']/ctl.WORKER
                unit.write_text('foreign worker\n')
                with self.assertRaisesRegex(ValueError,'changed systemd unit'): ctl.repair()
                with self.assertRaisesRegex(ValueError,'unit was changed'): ctl.uninstall()
                self.assertEqual(unit.read_text(),'foreign worker\n')
                self.assertEqual(changes,[])

    def test_resume_recognizes_only_identical_owned_bytes_and_modes(self):
        with tempfile.TemporaryDirectory(dir='/root') as d:
            root=Path(d); _,src,_=make_source(root)
            dest=root/'installed'; ctl.private_dir(dest, 0o755)
            m=ctl.metadata(src)
            first = next(iter(m['files']))
            ctl.ensure_assets(src, dest, {'files':{first:m['files'][first]}})
            inode=(dest/first).stat().st_ino
            ctl.ensure_assets(src, dest, m)
            self.assertEqual((dest/first).stat().st_ino,inode)
            f=dest/'boot/kernel'; f.chmod(0o600); f.write_text('leave this alone')
            with self.assertRaisesRegex(ValueError,'differs'):
                ctl.ensure_assets(src, dest, m)
            self.assertEqual(f.read_text(),'leave this alone')

    def test_foreign_link_owner_and_world_writable_ancestors_are_refused(self):
        with tempfile.TemporaryDirectory(dir='/root') as d:
            root=Path(d); f=root/'credential'
            ctl.put(f,b'secret',0o600)
            os.link(f,root/'alias')
            with self.assertRaises(ValueError): ctl.put(f,b'secret',0o600)
            (root/'alias').unlink()
            (root/'alias').symlink_to(f)
            with self.assertRaises(ValueError): ctl.put(root/'alias',b'secret',0o600)
            os.chown(f,1000,1000)
            with self.assertRaises(ValueError): ctl.put(f,b'secret',0o600)
            bad=root/'unsafe'; bad.mkdir(); bad.chmod(0o777)
            with self.assertRaises(ValueError): ctl.put(bad/'output',b'x',0o600)
            self.assertFalse((bad/'output').exists())

    def test_live_linux_peer_proof_refuses_another_executable_before_token(self):
        with tempfile.TemporaryDirectory(dir='/root') as d:
            dest=Path(d); (dest/'bin').mkdir()
            role=dest/'bin/goldenhoopd'; role.symlink_to('/proc/self/exe')
            with socket.socket() as s:
                s.bind(('127.0.0.1',0)); s.listen(1)
                prog = ('import socket,sys;s=socket.socket(fileno=int(sys.argv[1]));c,_=s.accept();'
                        'print("ready",flush=True);sys.stdin.readline();print(len(c.recv(1)),flush=True)')
                with subprocess.Popen([sys.executable,'-Bc',prog,str(s.fileno())],pass_fds=[s.fileno()],
                                      stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True) as child:
                    try:
                        with socket.create_connection(s.getsockname()) as client:
                            self.assertEqual(child.stdout.readline().strip(),'ready')
                            with patch.object(ctl,'sc',return_value=str(child.pid)), patch.object(ctl,'PORT',s.getsockname()[1]):
                                ctl.server_owns_connection(client.getsockname()[1],dest)
                                role.unlink(); role.symlink_to('/bin/sh')
                                with self.assertRaisesRegex(ValueError,'executable'):
                                    ctl.server_owns_connection(client.getsockname()[1],dest)
                        child.stdin.write('\n'); child.stdin.flush()
                        self.assertEqual(child.stdout.readline().strip(),'0')  # the peer got no credential
                    finally:
                        child.terminate()


if __name__=='__main__':
    unittest.main()
