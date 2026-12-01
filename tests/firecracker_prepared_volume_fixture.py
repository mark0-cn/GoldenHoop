"""Own the image producer, selected disk and private staging for the KVM gate."""
import hashlib
import io
import json
import os
import re
import subprocess
import tarfile
import uuid
from pathlib import Path

from firecracker_guest_contract import run


class PreparedVolumeFixture:
    def __init__(self, public, database, binary, base, builder, inventory, host_mount=False):
        self.database, self.binary, self.base, self.builder = database, binary, base, builder
        self.inventory = inventory
        self.host_mount = host_mount
        self.staging, self.blobs = public / 's', public / 'artifacts'
        self.owner, self.job, self.generation = (str(uuid.uuid4()) for _ in range(3))
        self.tag = 'goldenhoop-native-prepared-volume:' + self.owner
        self.label = 'dev.goldenhoop.owner=' + self.owner
        self.task = 'dev.goldenhoop.task=m4-native-prepared-volume-fixture'
        self.initial_free = self.source_id = self.info = self.disk = self.mount_id = None
        self.mount_attempted = self.build_attempted = self.submitted = False

    def mounts(self):
        matches = []
        for line in Path('/proc/self/mountinfo').read_text().splitlines():
            left, right = [field.split() for field in line.split(' - ', 1)]
            if left[4] == str(self.staging):
                matches.append((left[0], right[0], right[1]))
        return matches

    def image_call(self, *arguments, allow_collected_failure=False):
        process = subprocess.run([str(self.binary), '--database', str(self.database),
            '--artifact-root', str(self.blobs), *arguments], timeout=360, capture_output=True,
            env=dict(PATH='/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin', LANG='C.UTF-8',
                     DOCKER_HOST='unix:///var/run/docker.sock'))
        assert process.stdout, process.stderr.decode(errors='replace')[-2000:]
        value = json.loads(process.stdout)
        assert process.returncode == 0 or (allow_collected_failure and process.returncode == 2
            and value['phase'] == 'failed_collected' and value['provider_cleanup'] == 'complete'), value
        return value

    def image_present(self):
        return run(['docker','image','ls','--quiet','--no-trunc',
                    '--filter','reference='+self.tag]).strip()

    def prepare(self):
        self.staging.mkdir(mode=0o700)
        assert not self.mounts()
        self.mount_attempted = True
        run(['mount','-t','tmpfs','-o','size=512m,mode=0700,nr_inodes=128',
             'goldenhoop-'+self.owner,str(self.staging)])
        if self.host_mount:
            # The installed manager copies this existing filesystem when it
            # creates its namespace; later host mount events must not fan out.
            run(['mount', '--make-private', str(self.staging)])
        ((self.mount_id, kind, source),) = self.mounts()
        assert kind == 'tmpfs' and source == 'goldenhoop-'+self.owner
        self.initial_free = os.statvfs(self.staging).f_bfree
        assert re.fullmatch(r'[a-z0-9][a-z0-9._/:-]{0,199}', self.base)
        assert not self.image_present()
        base = json.loads(run(['docker', 'image', 'inspect', self.base]))[0]
        context = io.BytesIO()
        with tarfile.open(fileobj=context, mode='w') as archive:
            for name, data in [('Dockerfile', f'FROM {self.base}\nCOPY marker /prepared-volume-marker\n'.encode()),
                               ('marker', self.owner.encode())]:
                entry = tarfile.TarInfo(name)
                entry.size, entry.mode = len(data), 0o444
                archive.addfile(entry, io.BytesIO(data))
        self.build_attempted = True
        run(['docker','build','--network','none','--label',self.label,'--label',self.task,
             '--tag',self.tag,'-'], timeout=180, input=context.getvalue())
        source = json.loads(run(['docker', 'image', 'inspect', self.tag]))[0]
        self.source_id = source['Id']
        assert source['Config']['Labels']['dev.goldenhoop.owner'] == self.owner
        assert source['RootFS']['Layers'][:-1] == base['RootFS']['Layers']
        assert json.loads(run(['docker','image','inspect',self.base]))[0]['Id'] == base['Id']
        self.submitted = True
        prepared = self.image_call('prepare','--id',self.job,'--generation',self.generation,
                                   '--source-image',self.source_id,'--builder-image',self.builder,
                                   '--disk-bytes',str(256*1024**2),'--runtime','runsc')
        assert prepared['image_ready'] and prepared['provider_cleanup'] == 'complete' and prepared['error'] is None
        self.disk = prepared['disk']
        self.info = self.image_call('inspect-image','--id',self.job,'--trusted-inventory',json.dumps(self.inventory))
        reference = self.info['reference']
        expected = hashlib.sha256(json.dumps(self.info['manifest'],sort_keys=True,separators=(',',':')).encode()).hexdigest()
        assert reference == dict(id=self.job, generation=self.generation, manifest_sha256=expected)
        return f'prepared:{self.job}:{self.generation}:{expected}'

    def policy(self, rootfs_size):
        return dict(inventory=self.inventory, max_disk_bytes=256*1024**2,
                    disk_budget_bytes=rootfs_size, staging_root=str(self.staging),
                    staging_bytes=512*1024**2)

    def collect_image(self):
        result = self.image_call('collect-image', '--id', self.job)
        assert result['phase'] == 'collected' and result['provider_cleanup'] == 'complete', result
        self.assert_artifact_absent()

    def assert_artifact_absent(self):
        if self.disk is not None:
            prefix = self.blobs/'goldenhoop'/self.disk['installation_id']/'large'/self.disk['id']/self.disk['generation']
            assert not (prefix/'manifest').exists() and not list(prefix.glob('chunk-*'))

    def cleanup(self, settled_phase):
        errors = []
        try:
            if settled_phase and settled_phase not in ('collected','failed_collected'):
                if settled_phase not in ('ready','collecting'):
                    result = self.image_call('reconcile-image','--id',self.job,allow_collected_failure=True)
                    settled_phase = result['phase']
                if settled_phase in ('ready','collecting'):
                    self.collect_image()
                else:
                    assert settled_phase in ('collected','failed_collected'), settled_phase
            self.assert_artifact_absent()
        except Exception as error:
            errors.append(f'prepared image job collection: {error}')
        try:
            if self.build_attempted and self.image_present():
                actual = json.loads(run(['docker','image','inspect',self.tag]))[0]
                assert actual['Config']['Labels']['dev.goldenhoop.owner'] == self.owner
                assert actual['Config']['Labels']['dev.goldenhoop.task'] == self.task.split('=',1)[1]
                assert self.source_id is None or actual['Id'] == self.source_id
                run(['docker','image','rm',self.tag])
            if self.build_attempted:
                assert not self.image_present()
        except Exception as error:
            errors.append(f'prepared source image collection: {error}')
        try:
            if self.mount_attempted and self.mounts():
                ((identity, kind, source),) = self.mounts()
                assert kind == 'tmpfs' and source == 'goldenhoop-'+self.owner
                assert self.mount_id is None or identity == self.mount_id
                assert self.initial_free is None or os.statvfs(self.staging).f_bfree == self.initial_free
                assert not list(self.staging.iterdir())
                run(['umount',str(self.staging)])
            if self.mount_attempted:
                assert not self.mounts()
        except Exception as error:
            errors.append(f'prepared staging collection: {error}')
        return errors
