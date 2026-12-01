"""Use the shipped systemd unit for the real public KVM volume contract."""
import json
import os
from pathlib import Path
import re
import subprocess
from tempfile import NamedTemporaryFile
import time
import uuid

from firecracker_guest_contract import run
from firecracker_manager_fixture import Manager


UNIT = Path(__file__).resolve().parents[1] / 'packaging/systemd/goldenhoop-firecracker@.service'
RECEIPT = 'installation-mount-namespace.json'


class InstalledVolumeManager(Manager):
    def __init__(self, binary, config, cfg, *, unit_template=None):
        super().__init__(binary, config, cfg)
        installation = str(uuid.UUID(cfg['installation_id']))
        self.unit = f'goldenhoop-m6-volume-{installation}.service'
        self.unit_path = Path('/run/systemd/system') / self.unit
        self.unit_template = unit_template if unit_template is not None else UNIT
        self.content = self._unit_content(binary, config)
        self.unit_id = None
        self.namespace = None
        self.namespace_inode = None
        self.first_namespace = os.readlink('/proc/1/ns/mnt')
        self.harness_namespace = os.readlink('/proc/self/ns/mnt')
        self.mounts = None
        self.lease_requests = None
        self.retirement = None
        self.unit_collected = False
        self.last_pid = None
        self.staging_observation = None

    def _unit_content(self, binary, config):
        for path in (binary, config):
            assert re.fullmatch(r'/[A-Za-z0-9_./-]+', str(path))
        installation = str(uuid.UUID(self.cfg['installation_id']))
        original = self.unit_template.read_text(encoding='utf-8')
        template, edits = re.subn(r'^ExecStart=.+$', f'ExecStart={binary} manage-installed '
                                  f'--installation {installation} --config {config}', original, flags=re.M)
        assert edits == 1
        return template.replace('%i', installation).encode()

    def _systemctl(self, *args):
        return run(['systemctl', *args], timeout=25).decode().strip()

    def _status(self):
        fields = ('LoadState', 'ActiveState', 'MainPID', 'ExecMainStatus', 'NFileDescriptorStore',
                  'ExecMainStartTimestampMonotonic')
        return dict(line.split('=', 1) for line in self._systemctl(
            'show', self.unit, *(f'--property={field}' for field in fields)).splitlines())

    def _load_state(self):
        result = subprocess.run(['systemctl', 'show', self.unit, '--property=LoadState', '--value'],
                                capture_output=True, timeout=15)
        state = result.stdout.decode().strip()
        assert result.returncode == 0 or (result.returncode == 1 and state == 'not-found'), result.stderr
        return state

    def _owner_file(self):
        metadata = self.unit_path.lstat()
        assert (metadata.st_dev, metadata.st_ino) == self.unit_id and metadata.st_uid == 0
        assert not self.unit_path.is_symlink() and self.unit_path.read_bytes() == self.content

    def _install(self):
        assert self._load_state() == 'not-found' and not os.path.lexists(self.unit_path)
        descriptor = os.open(self.unit_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o644)
        with os.fdopen(descriptor, 'wb') as file:
            metadata = os.fstat(file.fileno())
            self.unit_id = (metadata.st_dev, metadata.st_ino)
            file.write(self.content)
            file.flush()
            os.fsync(file.fileno())
        self._systemctl('daemon-reload')
        self._systemctl('enable', '--runtime', self.unit)

    def _receipt(self):
        receipt = json.loads((self.root / RECEIPT).read_bytes())
        assert receipt['installation'] == self.cfg['installation_id']
        if self.namespace_inode is not None:
            assert receipt['namespace'] == self.namespace_inode
        return receipt

    def _saved_descriptors(self):
        assert self.namespace is not None
        found = []
        for entry in Path('/proc/1/fd').iterdir():
            try:
                target = os.readlink(entry)
            except FileNotFoundError:
                continue
            if target == self.namespace:
                found.append(entry)
        return found

    def _wait(self, predicate, message, timeout=70):
        until = time.monotonic() + timeout
        while time.monotonic() < until:
            state = self._status()
            try:
                result = predicate(state)
            except (FileNotFoundError, ProcessLookupError):
                result = None
            if result:
                return result
            time.sleep(.1)
        raise AssertionError(f'{message}: {self._status()}\n{self._journal()}')

    def _journal(self):
        return run(['journalctl', '--no-pager', '-u', self.unit, '-n', '22'], timeout=12).decode()[-5000:]

    def start(self):
        if self.unit_id is None:
            self._install()
        self._owner_file()
        state = self._status()
        if state['ActiveState'] == 'failed':
            self._systemctl('reset-failed', self.unit)
        self._systemctl('start', '--no-block', self.unit)

        def ready(state):
            pid = int(state['MainPID'])
            if pid <= 1 or state['NFileDescriptorStore'] != '1':
                return None
            mark = json.loads((self.root / 'manager.json').read_bytes())
            if not mark['ready'] or mark['process']['pid'] != pid:
                return None
            return pid, mark

        pid, self.owner = self._wait(ready, 'installed native manager did not become ready')
        self.last_pid = pid
        receipt = self._receipt()
        assert receipt['phase'] == 'active'
        namespace = os.readlink(f'/proc/{pid}/ns/mnt')
        assert namespace == f'mnt:[{receipt["namespace"]["inode"]}]'
        assert namespace not in (self.first_namespace, self.harness_namespace)
        if self.namespace is not None:
            assert namespace == self.namespace
        self.namespace = namespace
        self.namespace_inode = receipt['namespace']
        assert self._saved_descriptors()
        staging = Path(self.cfg['prepared_images']['staging_root'])
        native = Path(f'/proc/{pid}/root') / staging.relative_to('/')
        host, joined = staging.stat(), native.stat()
        assert (host.st_dev, host.st_ino) == (joined.st_dev, joined.st_ino)
        stats = os.statvfs(native)
        capacity = stats.f_bsize * stats.f_blocks
        assert self.cfg['prepared_images']['max_disk_bytes'] <= capacity <= self.cfg['prepared_images']['staging_bytes']
        seen = {'device': joined.st_dev, 'inode': joined.st_ino, 'bytes': capacity}
        assert self.staging_observation in (None, seen)
        self.staging_observation = seen
        return self.verify_start(pid)

    def hard_kill(self):
        self._owner_file()
        prior = self.owner
        pid = int(self._status()['MainPID'])
        assert pid > 1 and pid == prior['process']['pid'] and pid == self.last_pid
        start = int(Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19])
        assert prior['process']['start_ticks'] == start
        self._systemctl('kill', '--kill-whom=main', '--signal=SIGKILL', self.unit)
        self._wait(lambda state: state['MainPID'] != str(pid) and not Path(f'/proc/{pid}').exists(),
                   'original systemd main process remained after SIGKILL', timeout=25)
        assert self._saved_descriptors(), 'the original namespace was not held after SIGKILL'
        found = {'owner': prior, 'actual_process_absent': True, 'same_namespace_descriptor_held': True}
        self.deaths.append(found)
        return found

    def observe_mounts(self, running_vm):
        generation = uuid.UUID(running_vm['owner']['generation'])
        store = Path(self.cfg['native_volumes']['path'])
        alias = store / generation.hex[:2] / f'alias-{generation}.json'
        value = json.loads(alias.read_bytes())
        assert value['header']['target']['owner'] == running_vm['owner'] and value['phase'] == 'published'
        links = value['state']['links']
        assert links and [link['request'] for link in links] == value['header']['requests']
        pid = int(self._status()['MainPID'])
        assert pid == self.last_pid and os.readlink(f'/proc/{pid}/ns/mnt') == self.namespace
        jail = self.root / 'vm' / generation.hex[:12] / 'j/firecracker' / str(generation) / 'root/volumes'
        paths = [(jail, value['state']['anchor_id'])]
        for index, link in enumerate(links):
            slot = f'disk-{index}.ext4'
            assert link['slot'] == slot and link['request']['read_only']
            paths.append((jail / slot, link['mount_unique_id']))
        mounts = []
        for path, unique in paths:
            text = run(['nsenter', f'--mount=/proc/{pid}/ns/mnt', '--', 'findmnt', '-n', '-o', 'ID,OPTIONS',
                        '--mountpoint', str(path)], timeout=8).decode().strip().splitlines()
            [mounted] = text
            mid, flags = mounted.split(None, 1)
            assert int(mid) > 0 and unique > 0 and 'ro' in flags.split(',')
            mounts.append({'path': str(path), 'mountinfo_id': int(mid), 'recorded_unique_id': unique})
        observed = {'namespace': self.namespace, 'generation': str(generation), 'mounts': mounts}
        if self.mounts is not None:
            assert self.mounts == observed
        self.mounts = observed
        self.lease_requests = value['header']['requests']
        return observed

    def expect_live_retirement_refused(self):
        result = subprocess.run([str(self.binary), 'request-retirement', '--config', str(self.config)],
                                capture_output=True, timeout=15)
        assert result.returncode != 0 and b'native installation already has an owner' in result.stderr
        assert self._receipt()['phase'] == 'active' and self._saved_descriptors()

    def ensure_collection_owner(self):
        if self.unit_id is None:
            return
        pid = int(self._status()['MainPID'])
        if self.owner is None or pid != self.owner['process']['pid']:
            self.maintenance_restart = True
            self.start()

    def _observe_drained_mounts(self):
        if self.mounts is None:
            return None
        [descriptor] = self._saved_descriptors()
        content = run(['nsenter', f'--mount={descriptor}', '--', 'cat', '/proc/self/mountinfo'], timeout=10)
        remaining = {int(line.split()[0]) for line in content.splitlines()}
        assert remaining.isdisjoint(mount['mountinfo_id'] for mount in self.mounts['mounts'])
        store = Path(self.cfg['native_volumes']['path'])
        generation = uuid.UUID(self.mounts['generation'])
        alias = json.loads((store / generation.hex[:2] / f'alias-{generation}.json').read_bytes())
        assert alias['closed'] and alias['phase'] == 'collected'
        leases = []
        for request in self.lease_requests:
            key = uuid.UUID(request['attachment'])
            lease = json.loads((store / key.hex[:2] / f'lease-{key}.json').read_bytes())
            assert lease['closed'] and lease['request'] == request and lease['alias'] == str(generation)
            leases.append(str(key))
        return {'original_kernel_mount_ids_absent': True, 'original_alias_closed': True,
                'original_attachment_leases_closed': leases}

    def stop_drained(self):
        self._owner_file()
        self.ensure_collection_owner()
        self._systemctl('stop', '--no-block', self.unit)
        stopped = self._wait(lambda state: state['MainPID'] == '0'
                            and state['ActiveState'] in ('inactive', 'failed') and state,
                            'installed manager did not stop', timeout=190)
        assert stopped['ActiveState'] == 'inactive' and stopped['ExecMainStatus'] == '0'
        assert stopped['NFileDescriptorStore'] == '1' and len(self._saved_descriptors()) == 1
        receipt = self._receipt()
        assert receipt['phase'] == 'drained' and not (self.root/'manager.sock').exists()
        return stopped, receipt

    def install_replacement(self, binary, config, cfg):
        self._owner_file()
        assert self._status()['MainPID'] == '0' and self._status()['ActiveState'] == 'inactive'
        assert self._receipt()['phase'] == 'drained' and len(self._saved_descriptors()) == 1
        assert cfg == {**self.cfg, 'supervisor': cfg['supervisor']}
        content = self._unit_content(binary, config)
        with NamedTemporaryFile(mode='wb', prefix='.gh-upgrade-unit-', dir=self.unit_path.parent, delete=False) as stream:
            temporary = Path(stream.name)
            try:
                stream.write(content)
                stream.flush()
                os.fchmod(stream.fileno(), 0o644)
                os.fsync(stream.fileno())
                self._owner_file()
                os.replace(temporary, self.unit_path)
                info = stream.fileno()
                self.unit_id = (os.fstat(info).st_dev, os.fstat(info).st_ino)
            finally:
                if temporary.exists():
                    temporary.unlink()
        self.content, self.binary, self.config, self.cfg = content, binary, config, cfg
        self._owner_file()
        self._systemctl('daemon-reload')

    def close(self):
        if self.unit_id is None:
            return None
        stopped, receipt = self.stop_drained()
        readback = self._observe_drained_mounts()
        if readback:
            inventory = receipt['drain']['inventory']
            assert inventory['vm_generations'] > 0 and inventory['volumes']['alias_generations'] > 0
            assert inventory['volumes']['attachment_leases'] > 0
        request = run([str(self.binary), 'request-retirement', '--config', str(self.config)], timeout=15)
        assert json.loads(request) == {'retirement': 'requested', 'requires_service_start': True}
        # This owned fixture deliberately exercises several administrative
        # restarts inside one systemd start-limit interval. Make the planned
        # maintenance start explicit without weakening the shipped unit.
        self._owner_file()
        self._systemctl('reset-failed', self.unit)
        assert self._status() == stopped and len(self._saved_descriptors()) == 1
        self._systemctl('start', '--no-block', self.unit)
        final = self._wait(lambda state: state['ExecMainStartTimestampMonotonic']
                           != stopped['ExecMainStartTimestampMonotonic'] and state['MainPID'] == '0'
                           and state['ActiveState'] == 'inactive' and state,
                           'installed systemd retirement did not settle')
        assert final['NFileDescriptorStore'] == '0' and final['ExecMainStatus'] == '0'
        retired = self._receipt()
        assert retired == {**receipt, 'phase': 'retired'} and not self._saved_descriptors()
        assert not (self.root / 'manager.json').exists() and not (self.root / 'manager.sock').exists()
        self.retirement = {'actual_stored_descriptor_absent': True, 'record': retired, 'original_mounts_and_leases': readback}
        self._remove_owned_unit()
        return None

    def _remove_owned_unit(self):
        self._owner_file()
        self._systemctl('disable', '--runtime', self.unit)
        if self._status()['ActiveState'] == 'failed':
            self._systemctl('reset-failed', self.unit)
        self.unit_path.unlink()
        self._systemctl('daemon-reload')
        assert not os.path.lexists(self.unit_path) and self._load_state() == 'not-found'
        self.unit_collected = True

    def cleanup_before_admission(self):
        # This is only fixture cleanup before the worker was ever started.
        # No native generation, cgroup or manager socket may be left behind.
        assert self.owner is None
        if self.unit_id is None:
            return
        self._owner_file()
        self._systemctl('stop', self.unit)
        assert self._status()['MainPID'] == '0'
        assert not any(os.path.lexists(self.root / name) for name in ('manager.json', 'manager.sock'))
        for name in ('vm', 'records'):
            directory = self.root / name
            if directory.exists():
                assert not directory.is_symlink() and not any(directory.iterdir())
        key = uuid.UUID(self.cfg['installation_id']).hex
        assert not any(group.name.startswith((f'ghm-{key}-', f'ghv-{key}-', f'ghs-{key}-'))
                       for group in Path('/sys/fs/cgroup').iterdir())
        if (self.root / RECEIPT).exists():
            receipt = self._receipt()
            assert receipt['phase'] in ('prepared', 'active')
            assert receipt['boot'] == Path('/proc/sys/kernel/random/boot_id').read_text().strip()
            self.namespace = f'mnt:[{receipt["namespace"]["inode"]}]'
            assert self.namespace not in (self.first_namespace, self.harness_namespace)
            for path in self._saved_descriptors():
                metadata = path.stat()
                assert (metadata.st_dev, metadata.st_ino) == (receipt['namespace']['device'], receipt['namespace']['inode'])
        else:
            assert self._status()['NFileDescriptorStore'] == '0'
        self._remove_owned_unit()
        if self.namespace is not None:
            until = time.monotonic() + 12
            while self._saved_descriptors() and time.monotonic() < until:
                time.sleep(.1)
            assert not self._saved_descriptors()

    def diagnostics(self):
        tail = ''
        if self.unit_id is not None and not self.unit_collected:
            try:
                tail = self._journal()
            except (AssertionError, subprocess.SubprocessError) as error:
                tail = str(error)
        return {'owner': self.owner, 'actual_manager_deaths': self.deaths, 'retirement': self.retirement,
                'unit_collected': self.unit_collected, 'maintenance_restart': self.maintenance_restart,
                'prepared_staging_readback': self.staging_observation,
                'stderr_tail': tail}
