"""Upgrade an isolated K3s installation originally written by the public beta.3 roles."""

import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
import traceback
from uuid import uuid4

from artifact_contract import IMAGE as S3_IMAGE
from installer_bootstrap_contract import K3S, NODE_SOCKET, ROOT, k, output, run, selected_state
from installer_external_recovery_contract import recover_external
from installer_external_recovery_fixture import ExternalBackends
from installer_upgrade_inputs import BASELINE, binary_version, checksum, read_projection, read_published, write_json
from single_host_benchmark_contract import process_start
from single_host_version_upgrade_contract import replace

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "packaging/installer"))
import cluster_bootstrap as fixture


PROGRAMS = {"goldenhoopd", "goldenhoop", "goldenhoop-kube-operator", "goldenhoop-kube-node-route",
            "goldenhoop-cluster.py", "goldenhoop-cluster-service.py"}
SYSTEM_UNITS = Path("/etc/systemd/system")


def state_of(unit, property_name):
    return output("systemctl", "show", "--property=" + property_name, "--value", unit)


def private_store(directory, stores):
    metadata = stores.postgres("metadata")
    journal = stores.postgres("journal")
    assert metadata.url != journal.url
    metadata.query("CREATE TABLE gh_installer_fixture (value text NOT NULL); "
                   "INSERT INTO gh_installer_fixture VALUES ('keep');")
    s3 = stores.s3()
    sentinel, content = "published-version-sentinel.txt", b"data predating both control installations\n"
    s3.admin("PUT", sentinel, data=content)

    def keep(name, value):
        path = directory / name
        fixture.keep(path, (value + "\n").encode())
        return str(path)

    settings = {"metadataUrlFile": keep("metadata.url", metadata.url), "journalUrlFile": keep("journal.url", journal.url),
                "s3Endpoint": s3.endpoint, "s3Bucket": s3.bucket, "s3Region": "us-east-1",
                "s3AccessKeyFile": keep("s3.access", s3.access), "s3SecretKeyFile": keep("s3.secret", s3.secret)}
    return keep("external.json", json.dumps(settings)), sentinel, content


def pid_file(pid, expected):
    ticks = process_start(pid)
    live = Path(f"/proc/{pid}/exe").stat()
    disk = expected.stat()
    assert ticks is not None and (live.st_dev, live.st_ino) == (disk.st_dev, disk.st_ino)
    return {"pid": pid, "start_ticks": ticks, "sha256": checksum(expected)}


class VersionSwitch:
    def __init__(self, kube, config, state, installed, bundle, version, report):
        self.kube, self.config, self.state, self.installed = kube, config, state, installed
        self.bundle, self.version, self.report = bundle, version, report
        self.old = state / "bundle/bin"
        self.original_plan, self.next_plan = state / "service", state / "candidate-service"
        self.candidate = False
        self.roles = {
            "node": (installed["service"].removesuffix("-service.service") + "-node.service", "goldenhoop-kube-node-route"),
            "operator": (installed["service"].removesuffix("-service.service") + "-operator.service", "goldenhoop-kube-operator"),
            "service": (installed["service"], "goldenhoop-cluster.py"),
        }
        self.original = {}
        self.inodes = {}
        for unit, _ in self.roles.values():
            path = SYSTEM_UNITS / unit
            self.original[unit] = path.read_bytes()
            self.inodes[unit] = path.lstat().st_ino
        self.original_scope = self.scope()

    @property
    def cli(self):
        return (self.bundle if self.candidate else self.old) / "goldenhoop"

    def scope(self):
        runtime_class, node = (self.installed[x] for x in ("runtime_class", "node"))
        found = self.kube.get("runtimeclass", runtime_class)
        assert found["handler"] == "runsc-loopback"
        return {"namespace_uid": self.kube.get("namespace", self.namespace)["metadata"]["uid"],
                "node_uid": self.kube.get("node", node)["metadata"]["uid"],
                "runtime_class_uid": found["metadata"]["uid"],
                "scope_sha256": checksum(self.state / "scope.json"),
                "cluster_uid": self.kube.identity()["cluster_uid"]}

    @property
    def namespace(self):
        return fixture.read(self.state / "scope.json")["namespace"]

    def observe(self, label):
        expected = self.version if self.candidate else BASELINE
        root = self.bundle if self.candidate else self.old
        component = self.next_plan if self.candidate else self.original_plan
        assert self.scope() == self.original_scope
        assert self.original_scope["namespace_uid"] == self.installed["namespace_uid"]
        binary = component / "component/goldenhoopd"
        binary_version(binary, "goldenhoopd", expected)
        binary_version(self.cli, "goldenhoop", expected)
        binary_version(root / "goldenhoop-kube-operator", "goldenhoop-kube-operator", expected)
        observed = {}
        for role in ("node", "operator"):
            unit, exe = self.roles[role]
            observed[role] = pid_file(int(state_of(unit, "MainPID")), root / exe)
        supervisor = int(state_of(self.installed["service"], "MainPID"))
        ticks = process_start(supervisor)
        assert supervisor > 1 and ticks is not None
        children = Path(f"/proc/{supervisor}/task/{supervisor}/children").read_text().split()
        for pid in map(int, children):
            args = Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")
            matching = [command for command in ("api", "worker") if command.encode() in args]
            if matching:
                [role] = matching
                assert role not in observed
                observed[role] = pid_file(pid, binary)
        assert set(observed) == {"api", "worker", "node", "operator"}
        self.last_processes = [*observed.values(), {"pid": supervisor, "start_ticks": ticks}]
        self.report[label] = {"version": expected, "roles": observed, "cli_sha256": checksum(self.cli),
                              "scope": self.original_scope}

    def assert_stopped(self, units):
        assert set(units) == {unit for unit, _ in self.roles.values()}
        assert all(state_of(unit, "MainPID") == "0" and state_of(unit, "ActiveState") == "inactive" for unit in units)
        assert all(process_start(item["pid"]) != item["start_ticks"] for item in self.last_processes)

    def stage(self):
        units = [unit for unit, _ in self.roles.values()]
        self.assert_stopped(units)
        assert not self.candidate
        node, executable = self.roles["node"]
        path = SYSTEM_UNITS / node
        assert path.lstat().st_ino == self.inodes[node] and path.read_bytes() == self.original[node]

        def assert_writers_fenced():
            assert all(state_of(unit, "MainPID") == "0" and state_of(unit, "ActiveState") == "inactive"
                       for unit in units if unit != node)
            assert all(process_start(item["pid"]) != item["start_ticks"] for item in self.last_processes)

        probe = None
        try:
            # Plan inspection authenticates the existing mTLS route. Bring
            # back only the scoped old node reader, after storage recovery.
            run("systemctl", "start", node, timeout=95)
            probe = pid_file(int(state_of(node, "MainPID")), self.old / executable)
            assert_writers_fenced()
            fixture.install_type(self.bundle / "goldenhoop-cluster.py")
            worker = fixture.read(self.state / "worker.json")
            scope = fixture.read(self.state / "scope.json")

            def route_ready():
                assert_writers_fenced()
                assert pid_file(int(state_of(node, "MainPID")), self.old / executable) == probe
                try:
                    return fixture.services.node_routes(fixture.rules, worker, scope) == 1
                except OSError:
                    return False

            fixture.wait(route_ready, 25, "the published node reader did not prove its pinned mTLS route")
            self.stage_plan()
            assert_writers_fenced()
            assert pid_file(int(state_of(node, "MainPID")), self.old / executable) == probe
        finally:
            run("systemctl", "stop", node, timeout=95)
            self.assert_stopped(units)
            if probe:
                assert process_start(probe["pid"]) != probe["start_ticks"]
        self.report["candidate_plan_node_reader"] = {
            **probe, "authenticated_mtls_routes": 1, "writers_remained_stopped": True, "stopped_before_switch": True,
        }

    def stage_plan(self):
        rules = fixture.rules
        scope_path = self.state / "scope.json"
        wizard = rules.Wizard("gvisor", self.config, self.kube.context, self.namespace,
                              self.bundle / "goldenhoop-kube-operator", role="service",
                              service_files=self.state / "service.json")
        plan, manifest = wizard.plan(scope_path)
        old = fixture.read(self.original_plan / "receipt.json")
        assert {a["object"]: a["uid"] for a in plan["actions"]} == old["objects"]
        assert all(a["action"] == "keep" for a in plan["actions"])
        fixture.private_root(self.next_plan)
        for name, value in (("plan.json", plan), ("scope.json", fixture.read(scope_path)), ("manifest.json", manifest)):
            fixture.record(self.next_plan / name, value)
        approved = rules.digest(plan)
        observed = wizard.apply(approved, scope_path, self.next_plan)
        assert (observed["installation_id"], observed["namespace_uid"], observed["objects"]) == (
            old["installation_id"], old["namespace_uid"], old["objects"])
        assert observed["component"]["sha256"] == checksum(self.bundle / "goldenhoopd")
        assert plan["service"]["authenticated_node_routes"] == 1
        self.report["candidate_plan_sha256"] = approved

    def switch(self, *, candidate):
        self.assert_stopped([unit for unit, _ in self.roles.values()])
        for role, (unit, exe) in self.roles.items():
            path = SYSTEM_UNITS / unit
            contents = self.original[unit]
            if candidate:
                previous, next_path = str(self.old / exe).encode(), str(self.bundle / exe).encode()
                assert contents.count(previous) == 1
                contents = contents.replace(previous, next_path)
                if role == "service":
                    old, new = (f" --serve-from {p} ".encode() for p in (self.original_plan, self.next_plan))
                    assert contents.count(old) == 1
                    contents = contents.replace(old, new)
            self.inodes[unit] = replace(path, self.inodes[unit], contents)
            assert path.read_bytes() == contents
        run("systemctl", "daemon-reload")
        self.assert_stopped([unit for unit, _ in self.roles.values()])
        self.candidate = candidate
        self.report.setdefault("stopped_bundle_switches", []).append("candidate" if candidate else "public-beta.3")


def run_upgrade(args, report, owner, namespace, work, resources):
    report["phase"] = "input_verification"
    report["published"] = read_published(args.published, "kubernetes")
    projection = report["projection"] = read_projection(args.projection, args.source_commit)
    version = projection["test_version"]
    assert {item.name for item in args.candidate.iterdir()} == PROGRAMS
    assert all(item.is_file() and not item.is_symlink() for item in args.candidate.iterdir())
    report["candidate_files_sha256"] = {name: checksum(args.candidate / name) for name in sorted(PROGRAMS)}
    for name in ("goldenhoop-cluster.py", "goldenhoop-cluster-service.py"):
        source = Path("packaging/installer") / name.removeprefix("goldenhoop-").replace("-", "_")
        assert checksum(source) == report["candidate_files_sha256"][name]
    assert binary_version(args.candidate / "goldenhoopd", "goldenhoopd", version)
    assert binary_version(args.published / "bundle/bin/goldenhoopd", "goldenhoopd", BASELINE)
    assert report["candidate_files_sha256"]["goldenhoopd"] != report["published"]["files"]["bin/goldenhoopd"]
    report["phase"] = "fixture_provisioning"
    run("docker", "pull", "postgres:17-bookworm", timeout=240)
    run("docker", "pull", S3_IMAGE, timeout=240)
    stores = ExternalBackends(resources)
    settings, sentinel, payload = private_store(work, stores)
    packages = [name for cmd, name in (("openssl", "openssl"), ("psql", "postgresql-client")) if not shutil.which(cmd)]
    fixture.install_packages(packages)
    host = fixture.k3s_preflight()
    kube, config = fixture.bootstrap_k3s(host)
    os.environ["PATH"] = str(K3S) + ":" + os.environ["PATH"]
    node = fixture.node_details(kube, host["node"])
    ports = {}
    for role, port in (("api", 17893), ("node", 18443)):
        fixture.port_available(port)
        ports[role] = port
    state = ROOT / ("cluster-" + owner)
    fixture.owned_directory(state, {"owner": owner, "identity": {"namespace": namespace, "mode": "existing"},
                                    "ports": ports})
    plan = {"mode": "existing", "namespace": namespace, "node": node["name"], "node_receipt": node,
            "external_storage": settings, "cri_socket": NODE_SOCKET, "ports": ports}
    report["phase"] = "published_role_installation"
    fixture.install_service(kube, config, plan, state, args.published / "bundle", args.published / "runtime",
                            owner, None)
    observed_state, installed = selected_state(namespace)
    assert observed_state == state and installed["worker_ready"]
    assert installed["public_workload_probe"]["cri_states"][-1] == "absent"
    report["baseline_installation_probe"] = installed["public_workload_probe"]
    runtime = fixture.Runtime("existing", NODE_SOCKET)
    manifest = runtime.target(installed["agent"])
    assert manifest and installed["agent"].endswith("@" + manifest)
    assert runtime.config_digest(manifest) == report["published"]["runtime"]["image_id"]
    report["agent_reference"] = installed["agent"]
    transition = VersionSwitch(kube, config, state, installed, args.candidate, version, {})
    report["version_transition"] = transition.report
    transition.observe("published")
    report["phase"] = "recovery_and_upgrade"
    report["recovery"] = recover_external(namespace, stores, sentinel, payload, upgrade=transition)
    assert transition.report["stopped_bundle_switches"] == ["candidate", "public-beta.3", "candidate"]
    assert not json.loads(k("get", "pods", "-n", namespace, "-l", "goldenhoop.io/sandbox", "-o", "json"))["items"]
    report["phase"] = "complete"


def cleanup_fixture(owned_units, root_inode):
    if root_inode is None:
        return
    assert ROOT.lstat().st_ino == root_inode and not ROOT.is_symlink()
    for name in owned_units:
        unit = SYSTEM_UNITS / name
        if not unit.exists():
            continue
        assert not unit.is_symlink() and unit.read_text().startswith(f"[Unit]\nDescription=GoldenHoop {name}\n")
        inode = unit.lstat().st_ino
        run("systemctl", "disable", "--now", name, timeout=110)
        assert state_of(name, "MainPID") == "0" and unit.lstat().st_ino == inode
        unit.unlink()
        assert not unit.exists()
    run("systemctl", "daemon-reload")
    for line in Path("/proc/self/mountinfo").read_text().splitlines():
        mount = Path(line.split()[4])
        assert not mount.is_relative_to(ROOT), "a mounted path still belongs to the disposable K3s fixture"
    assert ROOT.lstat().st_ino == root_inode
    shutil.rmtree(ROOT)
    assert not ROOT.exists()


def main():
    p = argparse.ArgumentParser(description=__doc__)
    for name in ("candidate", "projection", "published", "scratch", "output"):
        p.add_argument("--" + name, required=True, type=Path)
    p.add_argument("--source-commit", required=True)
    args = p.parse_args()
    assert __debug__ and os.geteuid() == 0 and os.environ.get("GITHUB_ACTIONS") == "true"
    assert os.environ.get("GH_TEST_RUNNER") == "github-hosted" and re.fullmatch(r"[0-9a-f]{40}", args.source_commit)
    assert Path("/proc/1/comm").read_text().strip() == "systemd"
    os.umask(0o077)
    owner = uuid4().hex[:16]
    namespace = "gh-kube-version-" + owner
    units = [f"goldenhoop-{owner}-{role}.service" for role in ("service", "operator", "node")] + [fixture.K3S_UNIT]
    assert not ROOT.exists() and not Path(NODE_SOCKET).exists()
    assert all(state_of(name, "LoadState") == "not-found" for name in units)
    report = {"result": "failed", "cleanup": "unknown", "source_commit": args.source_commit,
              "run_id": int(os.environ["GITHUB_RUN_ID"]), "run_attempt": int(os.environ["GITHUB_RUN_ATTEMPT"]),
              "scope": "isolated K3s gVisor; public beta.3 Kubernetes roles, external PostgreSQL and S3"}
    root_inode = None
    try:
        ROOT.mkdir(mode=0o700)
        root_inode = ROOT.lstat().st_ino
        with ExitStack() as stack:
            work = Path(stack.enter_context(TemporaryDirectory(prefix="gh-published-roles-", dir=args.scratch)))
            try:
                run_upgrade(args, report, owner, namespace, work, stack)
            finally:
                for name in units[:-1]:
                    if (SYSTEM_UNITS / name).is_file():
                        run("systemctl", "stop", name, timeout=95)
                        assert state_of(name, "MainPID") == "0"
        assert not work.exists()
        report["result"] = "passed"
    except Exception as error:
        # Child commands only receive paths to private files. Keep their logs and environment out of evidence.
        report["error_type"] = type(error).__name__
        report["failure_site"] = [{"file": Path(f.filename).name, "line": f.lineno, "function": f.name}
                                  for f in traceback.extract_tb(error.__traceback__)[-6:]]
        if isinstance(error, subprocess.CalledProcessError):
            report["child_exit_code"] = error.returncode
    finally:
        try:
            cleanup_fixture(units, root_inode)
            report["cleanup"] = "complete"
        except Exception as error:
            report.update(result="failed", cleanup_error_type=type(error).__name__)
    write_json(args.output, report)
    args.output.chmod(0o644)
    print(json.dumps(report, sort_keys=True))
    return int(report["result"] != "passed" or report["cleanup"] != "complete")


if __name__ == "__main__":
    raise SystemExit(main())
