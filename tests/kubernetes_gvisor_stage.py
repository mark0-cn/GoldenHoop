"""Run the real gVisor integration contracts in fresh, owned kind clusters."""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import socket
import subprocess
import tarfile
import tempfile
from types import SimpleNamespace
from uuid import uuid4

from artifact_contract import IMAGE as RUSTFS_IMAGE
from kubernetes_cri import inspect_pin
from kubernetes_postgres_contract import Contract, PUBLIC, SOURCE
from kubernetes_bundle import Bundle


NODE_IMAGE = "kindest/node:v1.37.0@sha256:a1ed56cfb0e7b93589bdf97c8cd566405a265939e3620fc4f5de89adff580ae5"
GVISOR_SHA512 = "bd0c27a0ad9489d5df82bce740512311db01755e2bc5be66564bbdf8febddf8eec46881a1d02fc79f7b2d167b6a320dc7596259df4d20f2e8dcf36db2273e967"
GVISOR_RELEASE = "release-20261123.2"
RUNTIME_CONFIG = """
[plugins."io.containerd.grpc.v1.cri".containerd.runtimes.runsc-loopback]
  runtime_type = "io.containerd.runsc.v1"
  [plugins."io.containerd.grpc.v1.cri".containerd.runtimes.runsc-loopback.options]
    ConfigPath = "/etc/containerd/goldenhoop-runsc.toml"
"""
RUNSC_CONFIG = '[runsc_config]\n  network = "none"\n  gvisor-marker-file = "true"\n'


def call(args, *, timeout=30, env=None, data=None):
    result = subprocess.run([str(value) for value in args], input=data, env=env,
                            capture_output=True, timeout=timeout, check=False)
    if result.returncode:
        message = result.stderr.decode("utf-8", errors="replace").strip()[-1900:]
        raise RuntimeError(f"{Path(args[0]).name} exited {result.returncode}: {message}")
    return result.stdout.decode("utf-8").strip()


def digest_file(path, algorithm="sha256"):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, algorithm).hexdigest()


def installed_agent_sha(image, cluster):
    # Read the fixture image's shipped binary without starting the container.
    label = f"goldenhoop.check={cluster}"
    container = call(["docker", "create", "--network", "none", "--label", label, image])
    assert re.fullmatch(r"[a-f0-9]{64}", container)
    try:
        raw = subprocess.check_output(["docker", "cp", f"{container}:/usr/local/bin/goldenhoop-agent", "-"], timeout=40)
        with tarfile.open(fileobj=io.BytesIO(raw), mode="r:") as archive:
            member, = archive.getmembers()
            assert member.isfile() and member.name == "goldenhoop-agent"
            with archive.extractfile(member) as file:
                return hashlib.file_digest(file, "sha256").hexdigest()
    finally:
        observed, = json.loads(call(["docker", "inspect", container]))
        assert observed["Config"]["Labels"]["goldenhoop.check"] == cluster
        assert observed["State"]["Status"] == "created"
        call(["docker", "rm", container])
        assert not call(["docker", "ps", "-aq", "--filter", f"id={container}"])


def unpack_gvisor(archive, folder):
    assert digest_file(archive, "sha512") == GVISOR_SHA512, "gVisor archive fingerprint differs"
    assert not folder.exists()
    folder.mkdir()
    (folder / "gvisor-bin").mkdir()
    with tarfile.open(archive, "r:bz2") as source:
        for member in source:
            name = member.name.rstrip("/")
            if name == "gvisor-bin" and member.isdir():
                continue
            assert member.isfile() and (name in ("runsc", "containerd-shim-runsc-v1")
                                        or re.fullmatch(r"gvisor-bin/[a-zA-Z0-9_-]+", name))
            assert 0 < member.size <= 128 * 1024 * 1024
            with source.extractfile(member) as stream, (folder / name).open("xb") as destination:
                shutil.copyfileobj(stream, destination)
            (folder / name).chmod(0o755)
    assert (folder / "runsc").is_file() and (folder / "containerd-shim-runsc-v1").is_file()


class KindFixture:
    def __init__(self, root, kind):
        self.root, self.kind = root, kind
        self.name = "gh-m5-res-pg-" + uuid4().hex[:12]
        self.node = self.name + "-control-plane"
        self.kubeconfig = root / "owned.kubeconfig"
        self.context = "kind-" + self.name
        self.env = {**os.environ, "KIND_EXPERIMENTAL_DOCKER_NETWORK": self.name}
        self.filter = f"label=io.x-k8s.kind.cluster={self.name}"
        self.network = None
        self.node_volumes = set()

    def kubectl(self, *args, timeout=30, data=None):
        return call(["kubectl", "--kubeconfig", self.kubeconfig, "--context", self.context, *args],
                    timeout=timeout, data=data)

    def on_node(self, *args, timeout=30, data=None):
        return call(["docker", "exec", "-i", self.node, *args], timeout=timeout, data=data)

    def nodes(self):
        return call(["docker", "ps", "-aq", "--filter", self.filter]).splitlines()

    def remember_volumes(self):
        nodes = self.nodes()
        if not nodes:
            return
        records = json.loads(call(["docker", "inspect", *nodes]))
        assert len(records) == 1, "fixture owns exactly one kind node"
        record, = records
        assert (record["Name"] == f"/{self.node}"
                and record["Config"]["Labels"]["io.x-k8s.kind.cluster"] == self.name)
        self.node_volumes.update(m["Name"] for m in record["Mounts"] if m["Type"] == "volume")

    def start(self):
        assert not self.nodes() and not self.kubeconfig.exists()
        assert not call(["docker", "network", "ls", "-q", "--filter", f"name=^{self.name}$"])
        self.network = call(["docker", "network", "create", "--label",
                             f"goldenhoop.check={self.name}", self.name])
        assert re.fullmatch(r"[0-9a-f]{64}", self.network)
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            artifact_port = listener.getsockname()[1]
        cfg = self.root / "kind.yaml"
        cfg.write_text(f"""kind: Cluster
apiVersion: kind.x-k8s.io/v1alpha4
featureGates:
  InPlacePodVerticalScalingMemoryBackedVolumes: true
nodes:
  - role: control-plane
    extraPortMappings:
      - containerPort: 9000
        hostPort: {artifact_port}
        listenAddress: "127.0.0.1"
    kubeadmConfigPatches:
      - |
        kind: KubeletConfiguration
        podPidsLimit: 256
""", encoding="utf-8")
        call([self.kind, "create", "cluster", "--name", self.name, "--config", cfg, "--image", NODE_IMAGE,
              "--kubeconfig", self.kubeconfig, "--wait", "90s"], env=self.env, timeout=195)
        self.remember_volumes()
        assert len(self.nodes()) == 1
        assert self.kubectl("get", "nodes", "-o", "name") == f"node/{self.node}"
        observed = self.on_node("grep", "-E", "^podPidsLimit: 256$", "/var/lib/kubelet/config.yaml")
        assert observed == "podPidsLimit: 256"
        assert call(["docker", "port", self.node, "9000/tcp"]) == f"127.0.0.1:{artifact_port}"

    def enable_gvisor(self, archive):
        binaries = self.root / "runsc-release"
        unpack_gvisor(archive, binaries)
        for name in ("runsc", "containerd-shim-runsc-v1", "gvisor-bin"):
            path = f"/usr/local/bin/{name}"
            self.on_node("test", "!", "-e", path)
            call(["docker", "cp", binaries / name, f"{self.node}:{path}"], timeout=70)
        self.on_node("chmod", "0755", "/usr/local/bin/runsc", "/usr/local/bin/containerd-shim-runsc-v1")
        self.on_node("chmod", "-R", "a+rx", "/usr/local/bin/gvisor-bin")
        info = self.on_node("/usr/local/bin/runsc", "--version")
        assert f"runsc version {GVISOR_RELEASE}" in info
        original = self.on_node("cat", "/etc/containerd/config.toml")
        assert re.search(r"(?m)^version\s*=\s*2\s*$", original) and "runsc-loopback" not in original
        self.on_node("sh", "-ec", 'umask 022; cat > "$1"', "fixture",
                     "/etc/containerd/goldenhoop-runsc.toml", data=RUNSC_CONFIG.encode())
        self.on_node("sh", "-ec", 'cat >> "$1"', "fixture", "/etc/containerd/config.toml",
                     data=RUNTIME_CONFIG.encode())
        self.on_node("systemctl", "restart", "containerd", timeout=60)
        running = json.loads(self.on_node("crictl", "info"))
        runtime = running["config"]["containerd"]["runtimes"]["runsc-loopback"]
        assert runtime["runtimeType"] == "io.containerd.runsc.v1", runtime
        self.kubectl("wait", f"node/{self.node}", "--for=condition=Ready", "--timeout=65s", timeout=72)
        return {"release": GVISOR_RELEASE, "archiveSha512": GVISOR_SHA512,
                "containerd": self.on_node("containerd", "--version"), "podPidLimit": 256,
                "runtimeHandler": "runsc-loopback"}

    def load_images(self, *images):
        call([self.kind, "load", "docker-image", "--name", self.name, *images],
             env=self.env, timeout=240)

    def load_image_archive(self, path):
        call([self.kind, "load", "image-archive", "--name", self.name, path], env=self.env, timeout=120)

    def pin(self, local_tag):
        name = local_tag.split(":", 1)[0]
        assert re.fullmatch(r"goldenhoop-m5-[a-z-]+", name)
        normalized = "docker.io/library/" + local_tag
        ctr = ("ctr", "--namespace", "k8s.io", "images")
        rows = self.on_node(*ctr, "list").splitlines()
        (target,) = [fields[2] for line in rows if (fields := line.split()) and fields[0] == normalized]
        assert re.fullmatch(r"sha256:[0-9a-f]{64}", target)
        pinned = "docker.io/library/" + name + "@" + target
        assert self.on_node(*ctr, "tag", normalized, pinned) == pinned
        observed = inspect_pin(self.on_node, pinned)["id"]
        expected = json.loads(self.on_node("crictl", "inspecti", normalized))["status"]["id"]
        assert observed == expected
        return pinned

    def confirm_workloads_gone(self, cases):
        allocations = json.loads(self.kubectl("get", "podallocations", "-A", "-o", "json"))["items"]
        assert not allocations
        pods = json.loads(self.kubectl("get", "pods", "-A", "-o", "json"))["items"]
        assert not [p for p in pods if p["metadata"]["name"].startswith("ghp-")]
        if cases == "volumes":
            owned_class = "gh-fixture-mount-immediate"
            volumes = json.loads(self.kubectl("get", "persistentvolumes", "-o", "json"))["items"]
            assert not [pv for pv in volumes if pv["spec"].get("storageClassName") == owned_class]
            claims = json.loads(self.kubectl("get", "persistentvolumeclaims", "-A", "-o", "json"))["items"]
            assert not [pvc for pvc in claims if pvc["spec"].get("storageClassName") == owned_class]
        self.on_node("test", "!", "-e", PUBLIC)

    def close(self):
        try:
            self.remember_volumes()
            if self.nodes():
                call([self.kind, "delete", "cluster", "--name", self.name, "--kubeconfig", self.kubeconfig],
                     env=self.env, timeout=90)
            assert not self.nodes()
            assert not self.node_volumes.intersection(call(["docker", "volume", "ls", "-q"]).splitlines())
        finally:
            if self.network:
                info, = json.loads(call(["docker", "network", "inspect", self.network]))
                assert info["Name"] == self.name and info["Labels"]["goldenhoop.check"] == self.name
                call(["docker", "network", "rm", self.network])
                assert not call(["docker", "network", "ls", "-q", "--filter", f"id={self.network}"])


def tracked_sources():
    args = ["git", "ls-files", "-z", "--", "Cargo.toml", "Cargo.lock", "crates", "images/agent/Dockerfile",
            "tests/api_contract.py", "tests/artifact_contract.py", "tests/postgres_metadata_contract.py",
            "tests/kubernetes_postgres_contract.py", "tests/kubernetes_gvisor_stage.py",
            "tests/kubernetes_stage_csi.py", "tests/kubernetes_bundle.py", "tests/kubernetes_cri.py",
            "tests/cluster_installer_gateway.py", "tests/installer_combined_menu.py", "packaging/installer/cluster.py",
            "packaging/installer/cluster_service.py",
            ".github/actions/ci-cluster/action.yml", ".github/actions/ci-installation/action.yml"]
    names = call(args, timeout=60).split("\0")
    return {name: digest_file(SOURCE / name) for name in names if name}


def verify(args):
    assert Path.cwd() == SOURCE, "run from the GoldenHoop checkout"
    assert re.fullmatch(r"[0-9a-f]{40}", args.source_commit)
    assert call(["git", "rev-parse", "HEAD"]) == args.source_commit
    report = {"source_commit": args.source_commit, "source_files_sha256": tracked_sources(),
              "suite": "kubernetes-gvisor-" + args.cases, "result": "failed", "cleanup": "unknown",
              "node_image": NODE_IMAGE, "phase": "preflight"}
    bundle = None
    if args.bundle_archive:
        bundle = Bundle.verify(args.bundle_archive, args.linux_bin_dir.parent, args.source_commit)
        assert args.linux_bin_dir.resolve(strict=True) == bundle.root / "bin"
        guard = bundle.file("bin/goldenhoop-kube-guard")
        assert digest_file(guard) == digest_file(args.guard_staged_binary)
        report["bundle"] = bundle.receipt()
    with tempfile.TemporaryDirectory(prefix="gh-m5-gvisor-", dir=args.work_dir) as temporary:
        root = Path(temporary).resolve()
        assert root.is_relative_to(args.work_dir.resolve(strict=True))
        fixture = KindFixture(root, args.kind.resolve(strict=True))
        report["cluster"] = fixture.name
        try:
            if bundle:
                assert installed_agent_sha(args.agent_image, fixture.name) == bundle.file_hashes["bin/goldenhoop-agent"]
                report["bundle"]["image_agent_sha256"] = bundle.file_hashes["bin/goldenhoop-agent"]
                report["bundle"]["image_export_container_absent"] = True
            report["phase"] = "kind"
            fixture.start()
            report["phase"] = "native runtime"
            report["gvisor"] = fixture.enable_gvisor(args.gvisor.resolve(strict=True))
            report["phase"] = "preload"
            fixture.load_images(args.agent_image, args.guard_image)
            agent, guard = fixture.pin(args.agent_image), fixture.pin(args.guard_image)
            report["images"] = {"agent": agent, "guard": guard}
            if args.cases == "volumes":
                from kubernetes_stage_csi import install
                report["phase"] = "CSI deployment"
                report["csi_driver"] = install(fixture, args.csi_assets)
            report["phase"] = "public contract"
            report["backend_image_ids"] = {
                image: call(["docker", "image", "inspect", "--format", "{{.Id}}", image])
                for image in ("postgres:17-bookworm", RUSTFS_IMAGE)
            }
            report["public"] = Contract(SimpleNamespace(
                cluster=fixture.name, kubeconfig=fixture.kubeconfig, linux_bin_dir=args.linux_bin_dir,
                test_binary=args.test_binary, agent_image=agent, guard_image=guard, cases=args.cases, bundle=bundle,
                installer_menu_driver=args.installer_menu_driver,
            )).run()
            fixture.confirm_workloads_gone(args.cases)
            report["owned_workloads_absent_before_cluster_removal"] = True
            report["result"] = "passed"
        except Exception as error:
            report["error"] = f"{type(error).__name__}: {str(error)[-8000:]}"
        finally:
            try:
                fixture.close()
                report["owned_cluster_absent"] = True
                report["owned_volumes_absent"] = True
                report["owned_network_absent"] = True
            except Exception as error:
                report.update(result="failed", cleanup_error=f"{type(error).__name__}: {error}")
    report["temporary_directory_absent"] = not root.exists()
    if all(report.get(field) is True for field in ("owned_cluster_absent", "owned_volumes_absent",
                                                   "owned_network_absent", "temporary_directory_absent")):
        report["cleanup"] = "complete"
    else:
        report["result"] = "failed"
    return report


def main():
    if not __debug__:
        raise RuntimeError("fixture assertions must be enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("kind", "gvisor", "linux-bin-dir", "test-binary", "output", "work-dir"):
        parser.add_argument("--" + name, type=Path, required=True)
    for name in ("source-commit", "agent-image", "guard-image"):
        parser.add_argument("--" + name, required=True)
    parser.add_argument("--cases", choices=("lifecycle", "volumes"), required=True)
    parser.add_argument("--csi-assets", type=Path)
    parser.add_argument("--bundle-archive", type=Path)
    parser.add_argument("--guard-staged-binary", type=Path)
    parser.add_argument("--installer-menu-driver", type=Path, help="Exercise the local + Kubernetes menu in the bundle lifecycle fixture")
    args = parser.parse_args()
    if args.installer_menu_driver:
        assert args.cases == "lifecycle" and args.bundle_archive
        args.installer_menu_driver = args.installer_menu_driver.resolve(strict=True)
    if (args.cases == "volumes") != (args.csi_assets is not None):
        parser.error("only the volumes case requires --csi-assets")
    if bool(args.bundle_archive) != bool(args.guard_staged_binary):
        parser.error("the original bundle and the staged guard binary must be specified together")
    report = verify(args)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open("x", encoding="utf-8", newline="\n") as file:
        json.dump(report, file, indent=2, sort_keys=True)
        file.write("\n")
    print(f"{report['suite']}: {report['result']} ({report['phase']}), cleanup: {report['cleanup']}")
    for key in ("error", "cleanup_error"):
        if key in report:
            print(report[key])
    return 0 if report["result"] == "passed" else 1


if __name__ == "__main__":
    raise SystemExit(main())
