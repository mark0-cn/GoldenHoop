"""Actual jailed KVM guest gate. Python prepares test fixtures, never a runtime.

The lifecycle, authentication, RPC and VMM collection under test are Rust. No
emulator/container execution can substitute for guest execution in this gate.
"""
import argparse
import datetime
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import tomllib
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid


MAX_FIXTURE_BYTES = 128 * 1024 * 1024


def digest(path):
    result = hashlib.sha256()
    with path.open('rb') as source:
        for block in iter(lambda: source.read(65536), b''):
            result.update(block)
    return result.hexdigest()


def run(command, timeout=60, **kwargs):
    result = subprocess.run(command, timeout=timeout, capture_output=True, **kwargs)
    if result.returncode:
        raise AssertionError(f'{command[0]} failed ({result.returncode}): {result.stderr.decode(errors="replace")[-3000:]}')
    return result.stdout


def open_fixture(url):
    origin = urllib.parse.urlsplit(url)
    is_public_release = (origin.scheme == 'https' and origin.netloc == 'github.com'
                         and '/releases/download/' in origin.path and not origin.query)
    if not is_public_release:
        return urllib.request.urlopen(url, timeout=30)
    # GitHub redirects the stable release URL to a short-lived asset URL.
    # A cache can serve an old redirect even when the pinned asset is intact.
    headers = {'Cache-Control': 'no-cache', 'Pragma': 'no-cache'}
    try:
        return urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=30)
    except urllib.error.HTTPError as error:
        target = urllib.parse.urlsplit(error.geturl())
        if (error.code != 618 or str(error.reason).strip().lower() != 'jwt:expired'
                or target.scheme != 'https' or target.netloc != 'release-assets.githubusercontent.com'):
            raise
        error.close()
    # Resolve the original public URL once more, never replay the signed URL.
    fresh = origin._replace(query='goldenhoop_fixture=' + uuid.uuid4().hex).geturl()
    return urllib.request.urlopen(urllib.request.Request(fresh, headers=headers), timeout=30)


def open_shared_fixture(path):
    if not stat.S_ISREG(path.lstat().st_mode):
        raise ValueError(f'shared fixture is not a regular file: {path.name}')
    # The guest harness may run under sudo. Do not follow a replaced symlink or
    # block on a FIFO before verifying the bytes against the repository pin.
    flags = getattr(os, 'O_NOFOLLOW', 0) | getattr(os, 'O_NONBLOCK', 0)
    source = open(path, 'rb', opener=lambda name, mode: os.open(name, mode | flags))
    info = os.fstat(source.fileno())
    if not stat.S_ISREG(info.st_mode):
        source.close()
        raise ValueError(f'shared fixture is not a regular file: {path.name}')
    if info.st_size > MAX_FIXTURE_BYTES:
        source.close()
        raise ValueError('upstream fixture exceeds limit')
    return source


def download(spec, destination, *, from_file=None):
    started = time.monotonic()
    source = open_fixture(spec['url']) if from_file is None else open_shared_fixture(from_file)
    with source, destination.open('xb') as output:
        try:
            total, checksum = 0, hashlib.sha256()
            while block := source.read(65536):
                total += len(block)
                if total > MAX_FIXTURE_BYTES:
                    raise ValueError('upstream fixture exceeds limit')
                if time.monotonic() - started >= 180:
                    raise TimeoutError('upstream download deadline')
                output.write(block)
                checksum.update(block)
            if checksum.hexdigest() != spec['sha256']:
                raise AssertionError('upstream fixture digest mismatch')
            if 'size' in spec and total != spec['size']:
                raise AssertionError('upstream fixture length mismatch')
        except BaseException:
            output.close()
            destination.unlink()
            raise


def stage_upstream(upstream, directory, *, shared_dir=None):
    if shared_dir is not None and not stat.S_ISDIR(shared_dir.lstat().st_mode):
        raise ValueError('shared upstream must be a directory, not a link')
    release, kernel = directory / 'firecracker.tgz', directory / 'kernel'
    for kind, path in [('firecracker', release), ('kernel', kernel)]:
        download(upstream[kind], path, from_file=shared_dir / path.name if shared_dir is not None else None)
    return release, kernel


def artifact(path):
    return {'path': str(path), 'sha256': digest(path), 'size': path.stat().st_size}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--binary', type=Path, required=True)
    parser.add_argument('--image', required=True)
    parser.add_argument('--owner', required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--source-commit', required=True)
    parser.add_argument('--desktop-package-dir', type=Path,
                        help='Package the same binaries, disk, kernel and viewer only after the desktop contract passes')
    parser.add_argument('--driver-contract', action='store_true')
    parser.add_argument('--public-contract', action='store_true')
    parser.add_argument('--agent-task-contract', action='store_true')
    parser.add_argument('--memory-public-contract', action='store_true')
    parser.add_argument('--desktop-contract', action='store_true',
                        help='Verify unsaved desktop state and an independent execution across a real restore')
    parser.add_argument('--rootfs-public-contract', action='store_true')
    parser.add_argument('--rootfs-prepared-contract', action='store_true')
    parser.add_argument('--memory-prepared-contract', action='store_true')
    parser.add_argument('--template-pins-contract', action='store_true')
    parser.add_argument('--template-catalog-contract', action='store_true')
    parser.add_argument('--template-allocation-contract', action='store_true')
    parser.add_argument('--template-startup-contract', action='store_true')
    parser.add_argument('--manager-recovery-contract', action='store_true')
    parser.add_argument('--metadata-recovery-contract', action='store_true')
    parser.add_argument('--cgroup-test-manifest', type=Path)
    parser.add_argument('--root-recovery-contract', action='store_true')
    parser.add_argument('--guest-barrier-contract', action='store_true')
    parser.add_argument('--rootfs-barrier-contract', action='store_true')
    parser.add_argument('--guest-authority-contract', action='store_true')
    parser.add_argument('--checkpoint-contract', action='store_true')
    parser.add_argument('--managed-checkpoint-contract', action='store_true')
    parser.add_argument('--managed-restore-contract', action='store_true')
    parser.add_argument('--managed-restore-cut-contract', action='store_true')
    parser.add_argument('--rootfs-producer-contract', action='store_true')
    parser.add_argument('--rootfs-inspector-parent-contract', action='store_true')
    parser.add_argument('--rootfs-coldboot-contract', action='store_true')
    parser.add_argument('--continuation-contract', action='store_true')
    parser.add_argument('--prepared-image-placement', action='store_true')
    parser.add_argument('--images-binary', type=Path)
    parser.add_argument('--builder-image')
    parser.add_argument('--builder-owner')
    parser.add_argument('--control', type=Path)
    parser.add_argument('--cli', type=Path)
    parser.add_argument('--kubernetes-node-worker-test', type=Path)
    parser.add_argument('--kubernetes-public-node', type=Path)
    parser.add_argument('--kubernetes-bundle-archive', type=Path)
    parser.add_argument('--kind', type=Path)
    parser.add_argument('--shared-upstream', type=Path, help='Read the pinned VMM and kernel from this directory offline')
    args = parser.parse_args()
    if args.desktop_package_dir and not args.desktop_contract:
        parser.error('--desktop-package-dir requires the desktop KVM contract')
    kubernetes_firecracker = args.kubernetes_node_worker_test or args.kubernetes_public_node
    if (bool(kubernetes_firecracker) != bool(args.kind)
            or (args.kubernetes_node_worker_test and args.kubernetes_public_node)
            or (args.kubernetes_public_node and not args.control)):
        parser.error('Kubernetes evidence needs --kind and exactly one of --kubernetes-node-worker-test or --kubernetes-public-node with --control')
    if args.kubernetes_bundle_archive and not args.kubernetes_public_node:
        parser.error('the packaged installation requires the Kubernetes public node gate')
    if kubernetes_firecracker and any(value for name, value in vars(args).items()
                                     if name.endswith('_contract') or name == 'prepared_image_placement'):
        parser.error('Kubernetes Firecracker node verification is a separate hardware gate')
    if args.rootfs_inspector_parent_contract and not args.rootfs_producer_contract:
        parser.error('Rust inspector parent requires the original Rust producer contract')
    if args.rootfs_coldboot_contract and not args.rootfs_inspector_parent_contract:
        parser.error('Rootfs cold boot requires the Rust inspector parent contract')
    if args.desktop_contract:
        other = [name for name, value in vars(args).items() if value and name.endswith('_contract')
                 and name not in ('public_contract', 'desktop_contract')]
        if (not args.public_contract or other or any((args.cgroup_test_manifest, args.prepared_image_placement,
                args.images_binary, args.builder_image, args.builder_owner))):
            parser.error('the desktop needs its dedicated public KVM case and desktop guest')
    if args.public_contract and (not (args.desktop_contract or args.driver_contract or args.agent_task_contract or args.memory_public_contract or args.rootfs_public_contract or args.rootfs_prepared_contract or args.memory_prepared_contract or args.template_pins_contract or args.template_catalog_contract or args.template_allocation_contract or args.template_startup_contract) or not args.control or not args.cli):
        parser.error('public contract requires a driver or snapshot-public contract, --control and --cli')
    if args.agent_task_contract:
        other = [name for name, value in vars(args).items() if name.endswith('_contract')
                 and name not in ['public_contract', 'agent_task_contract'] and value]
        if (not args.public_contract or other or args.cgroup_test_manifest or args.prepared_image_placement
                or args.images_binary or args.builder_image or args.builder_owner):
            parser.error('guest task ownership requires its separate public gate without other hardware or builder selectors')
    if args.memory_public_contract and (not args.public_contract or args.driver_contract or args.manager_recovery_contract):
        parser.error('public memory restoration is a separate targeted public gate')
    if args.rootfs_public_contract and (not args.public_contract or args.driver_contract or args.memory_public_contract
                                       or args.manager_recovery_contract or not args.builder_image or not args.builder_owner):
        parser.error('public rootfs requires its separate public gate and pinned inspector image/owner')
    if args.rootfs_prepared_contract and (not args.public_contract or args.driver_contract or args.rootfs_public_contract
            or args.memory_public_contract or args.manager_recovery_contract or args.prepared_image_placement
            or not args.images_binary or not args.builder_image or not args.builder_owner):
        parser.error('prepared rootfs requires its separate public gate and actual images binary/pinned builder')
    if args.memory_prepared_contract:
        other = ['driver_contract','memory_public_contract','rootfs_public_contract','rootfs_prepared_contract','template_pins_contract',
            'manager_recovery_contract','metadata_recovery_contract','cgroup_test_manifest','root_recovery_contract',
            'guest_barrier_contract','rootfs_barrier_contract','guest_authority_contract','checkpoint_contract',
            'managed_checkpoint_contract','managed_restore_contract','managed_restore_cut_contract','rootfs_producer_contract',
            'rootfs_inspector_parent_contract','rootfs_coldboot_contract','continuation_contract','prepared_image_placement']
        if (not args.public_contract or not args.images_binary or not args.builder_image or not args.builder_owner
                or any(getattr(args, name) for name in other)):
            parser.error('prepared memory requires its separate public gate and actual images binary/pinned builder')
    if args.template_pins_contract:
        other = ['driver_contract','memory_public_contract','rootfs_public_contract','rootfs_prepared_contract','memory_prepared_contract',
            'manager_recovery_contract','metadata_recovery_contract','cgroup_test_manifest','root_recovery_contract',
            'guest_barrier_contract','rootfs_barrier_contract','guest_authority_contract','checkpoint_contract',
            'managed_checkpoint_contract','managed_restore_contract','managed_restore_cut_contract','rootfs_producer_contract',
            'rootfs_inspector_parent_contract','rootfs_coldboot_contract','continuation_contract','prepared_image_placement']
        if (not args.public_contract or not args.images_binary or not args.builder_image or not args.builder_owner
                or any(getattr(args,name) for name in other)):
            parser.error('template pins require a separate targeted gate and actual images binary/pinned builder')
    if args.template_catalog_contract:
        other = ['driver_contract','memory_public_contract','rootfs_public_contract','rootfs_prepared_contract','memory_prepared_contract',
            'template_pins_contract','manager_recovery_contract','metadata_recovery_contract','cgroup_test_manifest','root_recovery_contract',
            'guest_barrier_contract','rootfs_barrier_contract','guest_authority_contract','checkpoint_contract',
            'managed_checkpoint_contract','managed_restore_contract','managed_restore_cut_contract','rootfs_producer_contract',
            'rootfs_inspector_parent_contract','rootfs_coldboot_contract','continuation_contract','prepared_image_placement']
        if (not args.public_contract or not args.images_binary or not args.builder_image or not args.builder_owner
                or any(getattr(args, name) for name in other)):
            parser.error('template catalog requires a separate targeted gate and actual images binary/pinned builder')
    if args.template_allocation_contract:
        other = ['driver_contract','memory_public_contract','rootfs_public_contract','rootfs_prepared_contract','memory_prepared_contract',
            'template_pins_contract','template_catalog_contract','manager_recovery_contract','metadata_recovery_contract','cgroup_test_manifest','root_recovery_contract',
            'guest_barrier_contract','rootfs_barrier_contract','guest_authority_contract','checkpoint_contract',
            'managed_checkpoint_contract','managed_restore_contract','managed_restore_cut_contract','rootfs_producer_contract',
            'rootfs_inspector_parent_contract','rootfs_coldboot_contract','continuation_contract','prepared_image_placement']
        if (not args.public_contract or not args.images_binary or not args.builder_image or not args.builder_owner
                or any(getattr(args, name) for name in other)):
            parser.error('template allocation requires its separate public gate and actual images binary/pinned builder')
    if args.template_startup_contract:
        other = [name for name, value in vars(args).items() if value and name.endswith('_contract')
                 and name not in ['public_contract', 'template_startup_contract']]
        if (not args.public_contract or other or args.prepared_image_placement or args.cgroup_test_manifest
                or not args.images_binary or not args.builder_image or not args.builder_owner):
            parser.error('template startup requires its separate public gate and actual images binary/pinned builder')
    if args.manager_recovery_contract and not args.public_contract:
        parser.error('manager recovery requires the actual public contract')
    if args.metadata_recovery_contract and not args.manager_recovery_contract:
        parser.error('metadata recovery requires the retained manager/public/driver contract')
    if args.cgroup_test_manifest and not args.metadata_recovery_contract:
        parser.error('cgroup receipt acceptance requires the retained metadata/KVM contract')
    if args.root_recovery_contract and not args.cgroup_test_manifest:
        parser.error('root recovery requires the compiled cgroup/root test manifest and retained baseline')
    if args.prepared_image_placement and (not args.root_recovery_contract or not args.images_binary or not args.builder_image or not args.builder_owner):
        parser.error('prepared placement requires the retained root47 contract and actual host/builder components')
    if args.guest_barrier_contract and (not args.root_recovery_contract or not args.driver_contract):
        parser.error('guest barrier requires the retained root47 and actual native driver contract')
    if (args.rootfs_barrier_contract or args.rootfs_producer_contract) and (not args.driver_contract or not args.builder_image or not args.builder_owner
                                       or args.guest_barrier_contract or args.public_contract or args.checkpoint_contract):
        parser.error('rootfs barrier requires its targeted driver and actual isolated inspector; retained full regression belongs to stage acceptance')
    if args.guest_authority_contract and not args.guest_barrier_contract:
        parser.error('guest authority requires the retained actual guest-barrier and root47 contract')
    if args.checkpoint_contract and not args.guest_authority_contract:
        parser.error('private capture requires the retained actual authority55 contract')
    if args.managed_checkpoint_contract and not args.checkpoint_contract:
        parser.error('managed capture requires the retained private capture60 contract')
    if args.continuation_contract and not args.managed_checkpoint_contract:
        parser.error('private continuation requires the retained managed capture64 contract')
    if args.managed_restore_contract and (args.driver_contract or args.checkpoint_contract or args.managed_checkpoint_contract or args.continuation_contract):
        parser.error('targeted native restoration uses its own contract; full retained regression belongs to stage acceptance')
    if args.managed_restore_cut_contract and (args.driver_contract or args.checkpoint_contract or args.managed_checkpoint_contract or args.continuation_contract or args.managed_restore_contract):
        parser.error('native restoration writer cut uses a separate targeted gate')
    assert re.fullmatch(r'[0-9a-f]{40}', args.source_commit)
    assert re.fullmatch(r'[0-9]+-[0-9]+', args.owner)
    root = Path(__file__).resolve().parent.parent
    sources = [root / 'Cargo.toml', root / 'Cargo.lock', Path(__file__).resolve(),
               root / 'images/agent/Dockerfile', root / '.github/workflows/stage-acceptance.yml',
               root / 'scripts/ci_cases.json']
    if args.driver_contract:
        sources += [root / 'tests/firecracker_driver_contract.py', root / 'tests/firecracker_manager_fixture.py']
    if kubernetes_firecracker:
        sources += [root / 'tests' / name for name in [
            'kubernetes_firecracker_node_contract.py', 'kubernetes_cri.py', 'firecracker_manager_fixture.py',
            'postgres_metadata_contract.py', 'artifact_contract.py', 'api_contract.py']]
        sources.append(root / '.github/actions/ci-cluster/action.yml')
        sources += sorted(p for p in (root / 'crates/kubernetes').rglob('*') if p.is_file())
        if args.kubernetes_public_node:
            sources.append(root / 'tests/kubernetes_firecracker_gateway.py')
            for crate in ('control', 'core', 'store', 'artifacts'):
                sources += sorted(p for p in (root / 'crates' / crate).rglob('*') if p.is_file())
        if args.kubernetes_bundle_archive:
            sources += [root / 'tests/kubernetes_bundle.py', root / '.github/actions/ci-installation/action.yml']
    for crate in ['firecracker', 'guest-init', 'agent', 'protocol', 'runtime']:
        sources += sorted((root / f'crates/{crate}').rglob('*.rs'))
        sources.append(root / f'crates/{crate}/Cargo.toml')
    if args.public_contract:
        sources += [root / 'tests/firecracker_public_contract.py', root / 'tests/firecracker_manager_fixture.py']
        # Production control embeds SQL migrations; full workspace tests also
        # compile fixture JSON. Bind every crate input rather than Rust alone.
        sources += sorted(p for p in (root / 'crates').rglob('*') if p.is_file() and '__pycache__' not in p.parts)
        sources += sorted((root / 'sdk/python').rglob('*.py')) + [root / 'sdk/python/pyproject.toml']
        sources += [root / 'sdk/python/src/goldenhoop/py.typed']
        sources += [root / 'spec/domain.openapi.json']
    if args.agent_task_contract:
        sources += [root/'tests/firecracker_agent_task_contract.py', root/'images/host/Dockerfile',
                    root/'.github/actions/ci-firecracker/action.yml']
    if args.memory_public_contract:
        sources += [root / 'tests/firecracker_memory_public_contract.py', root / '.github/actions/ci-firecracker/action.yml']
    if args.desktop_contract:
        sources += sorted((root / 'tests').glob('firecracker_desktop*.py'))
        sources += [root / '.github/actions/ci-firecracker/action.yml',
                    root / 'scripts/install_desktop_viewer.py', root / 'images/microvm/desktop/desktop.py']
    if args.rootfs_public_contract or args.rootfs_prepared_contract or args.memory_prepared_contract or args.template_pins_contract or args.template_catalog_contract or args.template_allocation_contract or args.template_startup_contract:
        sources += [root/'tests'/name for name in [
            'firecracker_rootfs_public_contract.py', 'firecracker_rootfs_producer_contract.py',
            'firecracker_rootfs_inspector_parent_contract.py', 'firecracker_rootfs_coldboot_contract.py',
            'firecracker_rootfs_barrier_contract.py', 'firecracker_barrier_contract.py',
            'rootfs_inspection_contract.py', 'rootfs_host_fixture.py', 'image_builder_contract.py']]
        sources += [root/'.github/actions/ci-guest/action.yml', root/'.github/actions/ci-guest-build/action.yml',
                    root/'scripts/ci_guest_assets.sh', root/'.github/actions/setup-runsc/action.yml', root/'images/host/Dockerfile',
                    root/'images/microvm/guest.json', root/'tests/fixtures/rootfs-preflight.Dockerfile']
    if args.rootfs_prepared_contract or args.memory_prepared_contract or args.template_pins_contract or args.template_catalog_contract or args.template_allocation_contract or args.template_startup_contract:
        sources += [root/'tests/firecracker_rootfs_prepared_contract.py', root/'tests/firecracker_image_placement_contract.py']
    if args.memory_prepared_contract:
        sources += [root/'tests/firecracker_memory_prepared_contract.py',root/'tests/firecracker_memory_public_contract.py']
    if args.template_pins_contract:
        sources += [root/'tests/firecracker_template_pins_contract.py']
    if args.template_catalog_contract:
        sources += [root/'tests/firecracker_template_catalog_contract.py']
    if args.template_allocation_contract:
        sources += [root/'tests/firecracker_template_allocation_contract.py',
                    root/'tests/firecracker_template_catalog_contract.py']
    if args.template_startup_contract:
        sources += [root/'tests'/name for name in ['firecracker_template_startup_contract.py',
            'firecracker_template_catalog_contract.py', 'firecracker_template_allocation_contract.py',
            'firecracker_memory_prepared_contract.py', 'firecracker_memory_public_contract.py']]
        sources += [root/'.github/actions/ci-guest/action.yml']
    if args.manager_recovery_contract:
        sources.append(root/'tests/firecracker_manager_recovery_contract.py')
    if args.metadata_recovery_contract:
        sources.append(root/'tests/firecracker_metadata_contract.py')
    if args.cgroup_test_manifest:
        sources.append(root/'tests/firecracker_cgroup_contract.py')
    if args.root_recovery_contract:
        sources.append(root/'tests/firecracker_root_contract.py')
    if args.prepared_image_placement:
        sources += [root/'tests/firecracker_image_placement_contract.py',root/'.github/actions/ci-firecracker/action.yml',root/'images/host/Dockerfile']
    if args.guest_barrier_contract:
        sources.append(root/'tests/firecracker_barrier_contract.py')
    if args.rootfs_barrier_contract or args.rootfs_producer_contract:
        sources += [root/'tests/firecracker_rootfs_barrier_contract.py', root/'tests/firecracker_barrier_contract.py',
                    root/'tests/rootfs_inspection_contract.py', root/'tests/rootfs_host_fixture.py', root/'tests/image_builder_contract.py',
                    root/'tests/fixtures/rootfs-preflight.Dockerfile', root/'.github/actions/ci-images/action.yml',
                    root/'images/host/Dockerfile']
        sources += sorted(p for p in (root/'crates').rglob('*') if p.is_file() and '__pycache__' not in p.parts)
        if args.rootfs_producer_contract:
            sources += [root/'tests/firecracker_rootfs_producer_contract.py',root/'.github/actions/ci-images/action.yml']
        if args.rootfs_inspector_parent_contract:
            sources += [root/'tests/firecracker_rootfs_inspector_parent_contract.py',root/'.github/actions/ci-images/action.yml']
        if args.rootfs_coldboot_contract:
            sources += [root/'tests/firecracker_rootfs_coldboot_contract.py',root/'tests/firecracker_rootfs_copy_fault_contract.py',root/'.github/actions/ci-images/action.yml']
        if args.rootfs_producer_contract:
            sources += [root/'tests/firecracker_rootfs_unused_contract.py']
    if args.guest_authority_contract:
        sources.append(root/'tests/firecracker_authority_contract.py')
    if args.checkpoint_contract:
        sources.append(root/'tests/firecracker_checkpoint_contract.py')
    if args.managed_checkpoint_contract:
        sources.append(root/'tests/firecracker_managed_checkpoint_contract.py')
    if args.continuation_contract:
        sources += [root/'tests/firecracker_continuation_contract.py',root/'.github/actions/ci-firecracker/action.yml']
    if args.managed_restore_contract:
        sources += [root/'tests/firecracker_driver_contract.py',root/'tests/firecracker_manager_fixture.py',root/'tests/firecracker_managed_restore_contract.py',root/'.github/actions/ci-firecracker/action.yml']
    if args.managed_restore_cut_contract:
        sources += [root/'tests/firecracker_driver_contract.py',root/'tests/firecracker_manager_fixture.py',root/'tests/firecracker_restore_cut_contract.py',root/'.github/actions/ci-firecracker/action.yml']
    sources += sorted((root / 'images/microvm').glob('*.json'))
    desktop_timings = []
    report = {
        'suite': 'actual jailed Firecracker guest bootstrap',
        'timestamp': datetime.datetime.now(datetime.timezone.utc).isoformat(),
        'source_commit': args.source_commit,
        'source_files_sha256': {p.relative_to(root).as_posix(): digest(p) for p in sources},
        'host': {'system': platform.system(), 'architecture': platform.machine(),
                 'kernel': platform.release(), 'uid': os.geteuid()},
        'result': 'failed', 'cleanup': 'unknown', 'cases': [],
        'guest_started': False, 'runtime_capabilities_verified': False,
        'scope': 'private real guest bootstrap only; public lifecycle, expiry, recovery, snapshots and templates remain unaccepted',
    }
    fixture = Path('/var/lib') / f'ghf-{uuid.uuid4().hex[:8]}'
    container = None
    image_id = None
    owns_fixture = False
    guest_collected = True
    try:
        assert platform.system() == 'Linux' and platform.machine() == 'x86_64' and os.geteuid() == 0
        bundle = None
        if args.kubernetes_bundle_archive:
            from kubernetes_bundle import Bundle
            bundle = Bundle.verify(args.kubernetes_bundle_archive, args.binary.parent.parent, args.source_commit)
            bundle.require_paths(goldenhoop_firecracker=args.binary, goldenhoopd=args.control,
                                 goldenhoop_kube_firecracker_node=args.kubernetes_public_node)
            report['bundle'] = bundle.receipt()
        fixture.mkdir(mode=0o700)
        owns_fixture = True
        upstream = json.loads((root / 'images/microvm/upstream.json').read_text())
        release, kernel = stage_upstream(upstream, fixture, shared_dir=args.shared_upstream)
        with tarfile.open(release, 'r:gz') as archive:
            for binary in ['firecracker', 'jailer']:
                entries = [entry for entry in archive.getmembers()
                           if entry.name.split('/')[-1] == f'{binary}-v1.18.0-x86_64']
                assert len(entries) == 1 and entries[0].isfile() and 0 < entries[0].size <= 64 * 1024 * 1024
                with archive.extractfile(entries[0]) as source, (fixture / binary).open('xb') as output:
                    shutil.copyfileobj(source, output, length=65536)
                (fixture / binary).chmod(0o500)
        kernel.chmod(0o400)
        image = json.loads(run(['docker', 'image', 'inspect', args.image]))[0]
        assert image['Config']['Labels'].get('dev.goldenhoop.run') == args.owner
        assert image['Config']['Labels'].get('dev.goldenhoop.task') == 'm4-guest'
        assert image['Config']['Labels'].get('dev.goldenhoop.microvm') == 'rootfs'
        if args.desktop_contract:
            assert image['Config']['Labels'].get('dev.goldenhoop.desktop') == 'xfce', 'expected the desktop guest target'
        image_id = image['Id']
        report['image'] = {'id': image_id, 'owner': args.owner, 'guest_container_started': False}
        container = run(['docker', 'create', '--network', 'none', '--label', 'dev.goldenhoop.task=m4-guest-export',
                         '--label', f'dev.goldenhoop.run={args.owner}', image_id]).decode().strip()
        exported = fixture / 'rootfs.tar'
        with exported.open('xb') as output:
            subprocess.run(['docker', 'export', container], stdout=output, stderr=subprocess.PIPE,
                           check=True, timeout=60)
        contents = fixture / 'rootfs'
        contents.mkdir()
        run(['tar', '-xf', str(exported), '-C', str(contents)])
        report['guest_binaries'] = {name: artifact(contents / path) for name, path in [
            ('agent', 'usr/local/bin/goldenhoop-agent'), ('init', 'sbin/goldenhoop-init')]}
        if bundle:
            for program, asset in [('agent', 'bin/goldenhoop-agent'), ('init', 'bin/goldenhoop-init')]:
                assert report['guest_binaries'][program]['sha256'] == bundle.file_hashes[asset], program
            report['bundle']['guest_config_sha256'] = digest(contents / 'etc/goldenhoop/guest.json')
            assert report['bundle']['guest_config_sha256'] == bundle.file_hashes['config/microvm-guest.json']
        disk = fixture / 'rootfs.ext4'
        # Offline ext4 construction: no filesystem is mounted on the host.
        blocks = 524288 if args.desktop_contract else 262144
        run(['mkfs.ext4', '-q', '-F', '-b', '4096', '-d', str(contents), str(disk), str(blocks)], timeout=120)
        disk.chmod(0o400)
        binary = fixture / 'goldenhoop-firecracker'
        shutil.copyfile(args.binary.resolve(strict=True), binary)
        binary.chmod(0o500)
        report['binary_sha256'] = digest(binary)
        if bundle:
            assert report['binary_sha256'] == bundle.file_hashes['bin/goldenhoop-firecracker']
        boot = {name: artifact(fixture / path) for name, path in [
            ('firecracker', 'firecracker'), ('jailer', 'jailer'), ('kernel', 'kernel'), ('rootfs', 'rootfs.ext4')]}
        report['artifacts'] = boot
        config = fixture / 'boot.json'
        config.write_text(json.dumps(boot), encoding='utf-8')
        config.chmod(0o400)
        corrupt = json.loads(json.dumps(boot))
        corrupt['kernel']['sha256'] = '0' * 64
        refused_config = fixture / 'refused.json'
        refused_config.write_text(json.dumps(corrupt), encoding='utf-8')
        refused_config.chmod(0o400)
        guest_collected = False
        refused_process = subprocess.run([str(binary), 'probe-guest', '--config', str(refused_config)],
                                         capture_output=True, timeout=60)
        refused = json.loads(refused_process.stdout)
        report['corrupt_artifact_control'] = refused
        guest_collected = (refused['cleanup'] == 'complete' and refused['root_absent'] and
                           refused['cgroup_absent'] and refused['vmm_reaped'])
        assert guest_collected, 'corrupt artifact failure-path collection unconfirmed'
        assert refused_process.returncode == 2 and not refused['passed'] and not refused['guest_started']
        assert refused['process'] is None and refused['error'] == 'artifact digest mismatch'
        refused_suffix = f'ghv-{uuid.UUID(refused["generation"]).hex[:8]}'
        assert not (Path('/var/lib') / refused_suffix).exists()
        assert not (Path('/sys/fs/cgroup') / refused_suffix).exists()
        guest_collected = False
        started = time.monotonic()
        process = subprocess.Popen([str(binary), 'probe-guest', '--config', str(config)],
                                   stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            stdout, stderr = process.communicate(timeout=240)
        except subprocess.TimeoutExpired:
            # Rust handles TERM by fencing and collecting its owned generation.
            process.terminate()
            stdout, stderr = process.communicate(timeout=45)
            report['watchdog_terminated_operation'] = True
        report['duration_milliseconds'] = round((time.monotonic() - started) * 1000)
        report['exit_code'] = process.returncode
        report['stderr'] = stderr.decode(errors='replace')[-3000:]
        report['probe'] = json.loads(stdout)
        probe = report['probe']
        report['guest_started'] = probe['guest_started']
        guest_collected = (probe['cleanup'] == 'complete' and probe['root_absent'] and
                           probe['cgroup_absent'] and probe['vmm_reaped'])
        assert guest_collected, 'actual Rust VMM/jail/cgroup collection unconfirmed'
        generation = uuid.UUID(probe['generation'])
        suffix = f'ghv-{generation.hex[:8]}'
        assert not (Path('/var/lib') / suffix).exists(), 'owned VM root still exists'
        assert not (Path('/sys/fs/cgroup') / suffix).exists(), 'owned VM cgroup still exists'
        assert probe['runtime_profile_published'] is False
        assert not stderr and process.returncode == 0 and probe['passed'], probe.get('error')
        assert probe['guest_started'] and len(probe['checks']) >= 5
        boot_lines = re.findall(r'Command line: ([^\r\n]+)', probe['console'])
        assert len(boot_lines) == 1, 'actual private guest kernel command line was not retained'
        boot_scope = boot_lines[0].split()
        assert 'goldenhoop.generation='+str(generation) in boot_scope
        assert 'goldenhoop.pids=256' in boot_scope
        report['probe_boot_scope'] = {'generation': str(generation), 'pids': 256,
                                      'kernel_command_line': boot_lines[0]}
        report['cases'] = ['corrupt_kernel_digest_refused_before_launch_with_confirmed_collection'] + probe['checks']
        report['result'] = 'passed'
        if kubernetes_firecracker:
            from kubernetes_firecracker_node_contract import suite as node_suite
            guest_collected = False
            public = (args.control.resolve(strict=True), args.kubernetes_public_node.resolve(strict=True)
                      ) if args.kubernetes_public_node else None
            node_test = args.kubernetes_node_worker_test
            details = node_suite(binary, boot, fixture, args.kind.resolve(strict=True),
                                 node_test.resolve(strict=True) if node_test else None, args.source_commit, public,
                                 bundle=bundle)
            report['kubernetes_node_worker'] = details
            guest_collected = details.get('native_manager_collected', False)
            assert details['result'] == 'passed' and details['cleanup'] == 'complete', details.get('error')
        if args.root_recovery_contract:
            from firecracker_root_contract import suite as root_suite
            guest_collected=False
            roots=root_suite(binary,boot,fixture,args.cgroup_test_manifest,args.owner)
            report['roots']=roots;guest_collected=roots['cleanup']=='complete'
            report['cases']+=['root:'+case for case in roots['cases']]
            assert roots['result']=='passed' and guest_collected,roots.get('error','root recovery collection unconfirmed')
        if args.cgroup_test_manifest:
            from firecracker_cgroup_contract import suite as cgroup_suite
            guest_collected = False
            cgroups = cgroup_suite(args.cgroup_test_manifest,fixture,args.owner)
            report['cgroups'] = cgroups
            guest_collected = cgroups['cleanup']=='complete'
            report['cases'] += ['cgroup:'+case for case in cgroups['cases']]
            assert cgroups['result']=='passed' and guest_collected,cgroups.get('error','cgroup receipt collection unconfirmed')
        if args.metadata_recovery_contract:
            from firecracker_metadata_contract import suite as metadata_suite
            guest_collected = False
            metadata = metadata_suite(binary,boot,fixture)
            report['metadata'] = metadata
            guest_collected = metadata['cleanup']=='complete'
            report['cases'] += ['metadata:'+case for case in metadata['cases']]
            assert metadata['result']=='passed' and guest_collected,metadata.get('error','metadata control collection unconfirmed')
            report['scope'] = 'actual native/public/manager baseline and inode-bound interrupted metadata publication; earlier allocation effects, snapshots/templates and full M4 remain unaccepted'
        if args.driver_contract or args.managed_restore_contract or args.managed_restore_cut_contract:
            from firecracker_driver_contract import suite
            report['scope'] = 'actual native RuntimeDriver/AgentTransport lifecycle; public Worker/SDK integration and full M4 remain unaccepted'
            guest_collected = False
            driver = suite(binary, boot, fixture, guest_barrier=args.guest_barrier_contract,
                           guest_authority=args.guest_authority_contract, managed_checkpoint=args.managed_checkpoint_contract or args.managed_restore_contract or args.managed_restore_cut_contract,
                           managed_restore_only=args.managed_restore_contract or args.managed_restore_cut_contract,
                           managed_restore_cut=args.managed_restore_cut_contract,
                           rootfs_barrier=args.rootfs_barrier_contract, rootfs_producer=args.rootfs_producer_contract, inspector_image=args.builder_image,
                           inspector_owner=args.builder_owner, source_commit=args.source_commit,
                           rootfs_inspector_parent=args.rootfs_inspector_parent_contract,rootfs_coldboot=args.rootfs_coldboot_contract)
            report['driver'] = driver
            guest_collected = driver['cleanup'] == 'complete'
            report['cases'] += ['driver:' + case for case in driver['cases']]
            assert driver['result'] == 'passed' and guest_collected, driver.get('error', 'native driver collection unconfirmed')
        if args.public_contract:
            from firecracker_public_contract import suite as public_suite
            tools = []
            for source, name in [(args.control, 'goldenhoopd'), (args.cli, 'goldenhoop')]:
                target = fixture / name
                shutil.copyfile(source.resolve(strict=True), target); target.chmod(0o500)
                tools.append(target)
            report['public_binaries_sha256'] = {tool.name: digest(tool) for tool in tools}
            guest_collected = False
            if args.rootfs_prepared_contract or args.memory_prepared_contract or args.template_pins_contract or args.template_catalog_contract or args.template_allocation_contract or args.template_startup_contract:
                images = fixture/'goldenhoop-images'
                shutil.copyfile(args.images_binary.resolve(strict=True),images); images.chmod(0o500)
                report['images_binary_sha256'] = digest(images)
                if args.template_startup_contract:
                    from firecracker_template_startup_contract import suite as prepared_suite
                    public = prepared_suite(*tools,binary,images,boot,fixture,args.image,args.builder_image,args.builder_owner)
                elif args.template_allocation_contract:
                    from firecracker_template_allocation_contract import suite as prepared_suite
                    public = prepared_suite(*tools,binary,images,boot,fixture,args.image,args.builder_image,args.builder_owner)
                elif args.template_catalog_contract:
                    from firecracker_template_catalog_contract import suite as prepared_suite
                    public = prepared_suite(*tools,binary,images,boot,fixture,args.image,args.builder_image,args.builder_owner)
                elif args.template_pins_contract:
                    from firecracker_template_pins_contract import suite as prepared_suite
                    public = prepared_suite(*tools,binary,images,boot,fixture,args.image,args.builder_image,args.builder_owner)
                elif args.memory_prepared_contract:
                    from firecracker_memory_prepared_contract import suite as prepared_suite
                    public = prepared_suite(*tools,binary,images,boot,fixture,args.image,args.builder_image,args.builder_owner)
                else:
                    from firecracker_rootfs_prepared_contract import suite as prepared_suite
                    public = prepared_suite(tools[0],binary,images,boot,fixture,args.image,args.builder_image,args.builder_owner)
            else:
                public = public_suite(*tools, binary, boot, fixture, manager_recovery=args.manager_recovery_contract,
                                      memory_contract=args.memory_public_contract, rootfs_contract=args.rootfs_public_contract,
                                      inspector_image=args.builder_image, inspector_owner=args.builder_owner,
                                      task_contract=args.agent_task_contract, desktop_contract=args.desktop_contract,
                                      desktop_timings=desktop_timings)
            report['public'] = public
            guest_collected = public['cleanup'] == 'complete'
            report['cases'] += ['public:' + case for case in public['cases']]
            report['scope'] = 'actual basic native public API/SDK/CLI lifecycle; snapshots/templates and full M4 remain unaccepted'
            if args.desktop_contract or args.agent_task_contract or args.memory_public_contract or args.rootfs_public_contract or args.rootfs_prepared_contract or args.memory_prepared_contract or args.template_pins_contract or args.template_catalog_contract or args.template_allocation_contract or args.template_startup_contract:
                report['scope'] = public['scope']
            assert public['result'] == 'passed' and guest_collected, public.get('error', 'native public collection unconfirmed')
            if args.desktop_package_dir:
                version = tomllib.loads(Path('Cargo.toml').read_text(encoding='utf-8'))['workspace']['package']['version']
                subprocess.run([sys.executable, '-B', 'scripts/build_desktop_bundle.py', '--version', version,
                                '--revision', args.source_commit, '--output-dir', str(args.desktop_package_dir),
                                '--control', str(args.control), '--cli', str(args.cli), '--supervisor', str(binary),
                                '--firecracker', boot['firecracker']['path'], '--jailer', boot['jailer']['path'],
                                '--kernel', boot['kernel']['path'], '--rootfs', boot['rootfs']['path'],
                                '--viewer', os.environ['GH_DESKTOP_ASSETS']], check=True, timeout=900)
            report['runtime_capabilities_verified'] = True
            if args.manager_recovery_contract:
                report['scope'] = 'actual basic native public lifecycle and same-boot manager crash recovery; earlier unacknowledged allocation, snapshots/templates and full M4 remain unaccepted'
        if args.metadata_recovery_contract:
            report['scope'] = 'actual native/public/manager baseline and inode-bound interrupted metadata publication; earlier allocation effects, snapshots/templates and full M4 remain unaccepted'

        if args.cgroup_test_manifest:
            report['scope'] = 'actual cgroup inode receipt/descriptor/replacement/Drop fencing and retained 37-group metadata/KVM baseline; earlier VM-root/unacknowledged allocation effects, snapshots/templates and full M4 remain unaccepted'
        if args.root_recovery_contract:
            report['scope']='actual acknowledged VM root pre-marker/partial-deletion recovery and replacement/mount refusal plus retained41 groups; pre-ack production ownership remains Unknown, and snapshots/templates/full M4 remain unaccepted'

        if args.guest_barrier_contract:
            report['scope']='actual private guest admission/freeze/sync/thaw barrier plus retained root47; snapshots/restore/templates and complete M4-M6 remain unaccepted'
        if args.rootfs_barrier_contract:
            report['scope']='actual private ext4 freeze/thaw, independent fixture copy, source continuation and runsc disk inspection; production rootfs capture/storage/cold boot, public operations, templates and complete M4-M6 remain unverified'
        if args.rootfs_producer_contract:
            report['scope']='actual Rust manager-owned original-generation rootfs capture/source recovery, original-producer SIGKILL and independently stored disk checked inside runsc by a test parent; product isolated-inspector transport, cold boot, public operations, templates and complete M4-M6 remain unverified'
        if args.rootfs_inspector_parent_contract:
            report['scope']='actual Rust original-generation capture and durable runsc inspector parent, original inspector-producer SIGKILL, exact same-provider/host collection before Ready and original source continuation. Independent counter inspection remains an additional test fixture; cold boot, public operations, templates and complete M4-M6 remain unverified'
        if args.rootfs_coldboot_contract:
            report['scope']='actual Rust rootfs capture/isolated inspection, manager/supervisor SIGKILL at actual partial cold-boot disk copies, original same-supervisor handoff and unready-target collection, two fresh KVM boots with independent disks/writes after source-content GC, exact retry and native/reference collection. Acknowledged-result inspector death, public rootfs operations, templates and full M4-M6 remain unverified'
        if args.guest_authority_contract:
            report['scope']='actual generation-bound guest RPC and authority-transfer protocol on the same physical VMM plus retained barrier/root52; no memory capture, source termination, restore claim, new VMM or full M4-M6 acceptance'

        if args.prepared_image_placement:
            from firecracker_image_placement_contract import suite as placement_suite
            images=fixture/'goldenhoop-images'
            shutil.copyfile(args.images_binary.resolve(strict=True),images);images.chmod(0o500)
            report['images_binary_sha256']=digest(images)
            guest_collected=False
            placement=placement_suite(tools[0],binary,images,boot,fixture,args.image,args.builder_image,args.builder_owner)
            report['image_placement']=placement;guest_collected=placement['cleanup']=='complete'
            report['cases']+=['image:'+case for case in placement['cases']]
            assert placement['result']=='passed' and guest_collected,placement.get('error','image placement collection unconfirmed')
            report['scope']='actual public two-image native placement and selected-generation recovery plus retained root47; snapshots/restore/templates and complete M4-M6 remain unaccepted'

        if args.checkpoint_contract:
            from firecracker_checkpoint_contract import suite as checkpoint_suite
            guest_collected=False
            checkpoint=checkpoint_suite(binary,boot,fixture,continuation=args.continuation_contract)
            report['checkpoint_capture']=checkpoint;guest_collected=checkpoint['cleanup']=='complete'
            report['cases']+=['capture:'+case for case in checkpoint['cases']]
            assert checkpoint['result']=='passed' and guest_collected,checkpoint.get('error','capture collection unconfirmed')
            report['scope']='actual private paused full capture and persistent RAM/drive content after source collection plus retained authority55; no fresh target load, host restore claim, public snapshot integration or complete M4-M6 acceptance'
        if args.managed_checkpoint_contract:
            report['scope']='actual manager-owned capture after submitting client disconnect, persisted source hold across manager SIGKILL/reconnect, independent VM operation and retained private capture60; no fresh target load, host restore claim, public snapshot integration or complete M4-M6 acceptance'
        if args.continuation_contract:
            report['scope']='actual private source-absent single-use fresh-VMM continuation, frozen authority transfer and explicit thaw with retained execution RAM/disk state plus retained managed capture64; no native-manager/public restore, target crash reconnect, templates or complete M4-M6 acceptance'
        if args.managed_restore_contract:
            report['scope']='targeted actual native manager/supervisor single-use restoration, original execution RAM continuation, actual manager and restored-supervisor SIGKILL recovery, exact quota and object collection. No missing-writer-cut hardware, public snapshot/session integration, prepared image restoration, full retained stage or M4-M6 acceptance.'
        if args.managed_restore_cut_contract:
            report['scope']='targeted actual native restore supervisor SIGKILL after live UID10000 VMM launch without durable/pending writer acknowledgement, original native cgroup/root/process collection, Unconfirmed closure with typed receipts, exact retry and object GC. No completed guest continuation, public snapshot/session integration, full retained stage or M4-M6 acceptance.'

    except Exception as error:
        report['result'] = 'failed'
        report['error'] = str(error)
    finally:
        cleanup_errors = []
        if container:
            try:
                inspected = json.loads(run(['docker', 'inspect', container]))[0]
                assert inspected['Config']['Labels'].get('dev.goldenhoop.run') == args.owner
                assert inspected['Config']['Labels'].get('dev.goldenhoop.task') == 'm4-guest-export'
                assert inspected['State']['Status'] == 'created', 'export fixture was unexpectedly executed'
                run(['docker', 'rm', container])
                assert not run(['docker', 'ps', '-aq', '--filter', f'id={container}']).strip()
            except Exception as error:
                cleanup_errors.append(str(error))
        if owns_fixture and guest_collected:
            try:
                assert fixture.parent == Path('/var/lib') and re.fullmatch(r'ghf-[0-9a-f]{8}', fixture.name)
                assert fixture.lstat().st_uid == 0 and fixture.lstat().st_mode & 0o077 == 0
                shutil.rmtree(fixture)
                assert not fixture.exists()
            except Exception as error:
                cleanup_errors.append(str(error))
        elif owns_fixture:
            cleanup_errors.append('retained owned fixtures because VMM collection is unconfirmed')
        report['fixture_absent'] = not fixture.exists()
        try:
            report['export_container_absent'] = not container or not run(['docker', 'ps', '-aq', '--filter', f'id={container}']).strip()
        except Exception as error:
            report['export_container_absent'] = None
            cleanup_errors.append(str(error))
        report['cleanup'] = 'complete' if not cleanup_errors and guest_collected else 'unknown'
        if cleanup_errors:
            report['cleanup_errors'] = cleanup_errors
            report['result'] = 'failed'
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(json.dumps(report, indent=2) + '\n', encoding='utf-8', newline='\n')
    if args.desktop_contract and report['result'] == 'passed':
        from acceptance_metrics import publish
        publish('desktop', desktop_timings, args.output)
    print(json.dumps({key: report[key] for key in ['result', 'cleanup', 'guest_started', 'runtime_capabilities_verified']}))
    return 0 if report['result'] == 'passed' else 1


if __name__ == '__main__':
    raise SystemExit(main())
