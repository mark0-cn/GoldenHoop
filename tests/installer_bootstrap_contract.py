"""Run the online installer against real runtimes on a disposable Linux VM."""

import argparse
from contextlib import ExitStack, contextmanager
import hashlib
import json
import os
import platform
from pathlib import Path
import re
import signal
import socket
import shutil
import subprocess
import sys
import tempfile
import time
import xml.etree.ElementTree as ET
from uuid import UUID, uuid4
sys.path.insert(0, str(Path(__file__).resolve().parent))
from kubernetes_runtime_policy_contract import DIAL, pod


ROOT = Path("/var/lib/goldenhoop-installer")
NODE_SOCKET = "/run/k3s/containerd/containerd.sock"
K3S = ROOT / "k3s"


def run(*args, data=None, timeout=40, env=None, check=True):
    return subprocess.run(args, input=data, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                          timeout=timeout, env=env, check=check)


def output(*args, **kw):
    return run(*args, **kw).stdout.decode().strip()


def install_keys(keys):
    # An existing local record opens the management center first. Drive the
    # same Add installation choice a returning administrator uses.
    installed = any((ROOT / name).is_file() for name in (
        "docker/receipt", "k3s/owner.json", "k3s-agent/owner.json")) or any(ROOT.glob("cluster-*/installed.json"))
    if installed and keys[0] in (1, 3, 4):
        return [9, 1, *keys]
    return keys


def menu(assets, keys):
    keys = install_keys(keys)
    assert all("\n" not in str(x) for x in keys)
    result = subprocess.run(["bash", assets / "goldenhoop-install.sh", "--menu-v4", "--cached-release", assets],
                            input="".join(f"{x}\n" for x in keys).encode(), timeout=1350)
    assert result.returncode == 0, "installer did not complete the selected menu"


def packet(assets, bits):
    checksum = hashlib.sha256()
    for piece in bits:
        with (assets / piece).open("rb") as file:
            for data in iter(lambda: file.read(1024**2), b""):
                checksum.update(data)
    return checksum.hexdigest()


def bucket_objects(store):
    document = ET.fromstring(store.admin("GET", query={"list-type": "2"}))
    return {element.text for element in document.iter() if element.tag.rsplit("}", 1)[-1] == "Key"}


def workload(cli, live, check_restart, profile, image, *, pids, external_s3=None, timings=None):
    started = time.perf_counter()
    created = json.loads(cli("create", "--profile", profile, "--image", image, "--ttl", "1200",
                             "--memory-bytes", str(384 * 1024**2), "--cpu-millis", "250", "--pids", str(pids),
                             "--idempotency-key", str(uuid4())))
    sandbox = str(UUID(created["sandbox"]["id"]))
    witness = None
    try:
        if timings is not None:
            timings["target_create_ms"] = round((time.perf_counter() - started) * 1000, 3)
        witness = live(sandbox)
        with tempfile.TemporaryDirectory(prefix="gh-install-probe-") as temp:
            root = Path(temp)
            original = root / "input"
            content = f"install-proof:{sandbox}\n".encode()
            original.write_bytes(content)
            cli("file-put", sandbox, str(original), "proof.txt")
            restart = time.perf_counter()
            check_restart()
            command = time.perf_counter()
            assert cli("exec", sandbox, "--", "/bin/cat", "/workspace/proof.txt") == content
            if timings is not None:
                timings["target_reinstall_ms"] = round((command - restart) * 1000, 3)
                timings["target_command_ms"] = round((time.perf_counter() - command) * 1000, 3)
            target = root / "received"
            cli("file-get", sandbox, "proof.txt", str(target))
            assert target.read_bytes() == content
            if external_s3 is not None:
                before = bucket_objects(external_s3)
                response = json.loads(cli("artifact-capture", sandbox, "proof.txt", "--name", "external-proof.txt"))
                artifact = str(UUID(response["id"]))
                try:
                    exported = root / "artifact"
                    cli("artifact-download", artifact, str(exported))
                    assert exported.read_bytes() == content
                    assert before < bucket_objects(external_s3), "configured external bucket did not receive the artifact"
                finally:
                    result = json.loads(cli("artifact-delete", artifact))
                    assert result["state"] == "deleted" and result["cleanup"] == "complete"
                assert bucket_objects(external_s3) == before
    finally:
        cleanup = time.perf_counter()
        cli("delete", sandbox)
    result = json.loads(cli("get", sandbox))
    assert (result["id"], result["state"], result["cleanup"]) == (sandbox, "terminated", "complete")
    if timings is not None:
        timings["target_cleanup_ms"] = round((time.perf_counter() - cleanup) * 1000, 3)
    return sandbox, witness


def compose(*args, data=None):
    return run("docker", "compose", "--project-directory", str(ROOT / "docker"), "-p", "goldenhoop-managed",
               "--env-file", str(ROOT / "docker/.env"), "-f", str(ROOT / "docker/compose.yaml"),
               *args, timeout=150, data=data).stdout


def docker_cli(*args):
    if args[0] == "file-put":
        action, sandbox, source, name = args
        return compose("exec", "-T", "api", "goldenhoop", action, sandbox, "/dev/stdin", name,
                       data=Path(source).read_bytes())
    if args[0] == "file-get":
        _, sandbox, name, dest = args
        payload = compose("exec", "-T", "api", "sh", "-ec",
                          """d=$(mktemp -d); trap 'rm -rf -- "$d"' EXIT
goldenhoop file-get "$1" "$2" "$d/payload"; cat "$d/payload" """, "proof", sandbox, name)
        with Path(dest).open("xb") as output:
            output.write(payload)
        return b""
    return compose("exec", "-T", "api", "goldenhoop", *args)


def cold_docker():
    assert not ROOT.exists()
    existing = output("docker", "ps", "-aq") if shutil.which("docker") else ""
    assert not existing, "use an empty disposable VM"
    packages = ["docker-ce", "docker-ce-cli", "docker-ce-rootless-extras", "docker-buildx-plugin",
                "docker-compose-plugin", "docker.io", "docker-compose-v2", "containerd.io"]
    installed = [p for p in packages if run("dpkg-query", "-W", "-f=${db:Status-Status}", p, check=False).stdout == b"installed"]
    if installed:
        run("systemctl", "stop", "docker.socket", "docker.service", check=False)
        run("apt-get", "-qy", "purge", *installed, timeout=300)
        run("systemctl", "daemon-reload")
    sock = Path("/run/docker.sock")
    if sock.is_socket():
        assert sock.lstat().st_uid == 0 and not any("/run/docker.sock" in line
               for line in output("ss", "-Hxl").splitlines())
        sock.unlink()
    if Path("/etc/docker/daemon.json").exists():
        # This lifecycle is limited to the recognized hosted VM with no workloads.
        target = Path("/etc/docker/daemon.json.pre-goldenhoop-contract")
        assert not target.exists()
        Path("/etc/docker/daemon.json").rename(target)
    assert not shutil.which("docker") and not Path("/run/docker.sock").is_socket()
    assert output("systemctl", "show", "docker.service", "-p", "LoadState", "--value") == "not-found"


def interrupt_docker_reload(assets):
    # Interpose an owned systemd drop-in on the disposable VM. The installer
    # writes its real configuration and hits ExecReload before we stop it.
    name = uuid4().hex[:10]
    marker = Path(f"/run/gh-reload-{name}")
    folder = Path("/etc/systemd/system/docker.service.d")
    directory_created = not folder.exists()
    folder.mkdir(exist_ok=True)
    config = folder / f"99-goldenhoop-contract-{name}.conf"
    snapshot = set(Path("/var/tmp").glob("goldenhoop-wizard.*"))
    proc = None
    with config.open("x") as file:
        file.write(f"[Service]\nExecReload=\nExecReload=/bin/sh -c 'touch {marker}; sleep 8'\n")
    try:
        run("systemctl", "daemon-reload")
        proc = subprocess.Popen(["bash", assets / "goldenhoop-install.sh", "--menu-v4", "--cached-release", assets],
                                stdin=subprocess.PIPE, start_new_session=True)
        proc.stdin.write(b"1\n1\n0\n")
        proc.stdin.close()
        until = time.monotonic() + 800
        while not marker.is_file() and proc.poll() is None and time.monotonic() < until:
            time.sleep(.1)
        if proc.poll() is not None:
            raise AssertionError(f"installer exited with {proc.returncode} before Docker reload; see installer output")
        assert proc.poll() is None and marker.is_file(), "did not reach the interrupted reload"
        os.killpg(proc.pid, signal.SIGKILL)
        assert proc.wait(timeout=20) == -signal.SIGKILL
        pid = output("systemctl", "show", "docker.service", "-p", "MainPID", "--value")
        assert pid.isdigit() and int(pid) > 1
        raw = Path("/etc/docker/daemon.json").read_bytes()
        pending = json.loads((ROOT / "docker-runsc-pending.json").read_bytes())
        assert pending["target"] == hashlib.sha256(raw).hexdigest()
        assert "runsc" not in json.loads(output("docker", "info", "--format", "{{json .Runtimes}}"))
        return pid
    finally:
        if proc and proc.poll() is None:
            os.killpg(proc.pid, signal.SIGKILL)
            proc.wait(timeout=20)
        config.unlink()
        marker.unlink(missing_ok=True)
        if directory_created:
            folder.rmdir()
        until = time.monotonic() + 20
        while "docker.service" in output("systemctl", "list-jobs", "--no-legend"):
            assert time.monotonic() < until, "interposed reload did not end"
            time.sleep(.25)
        run("systemctl", "daemon-reload")
        created = set(Path("/var/tmp").glob("goldenhoop-wizard.*")) - snapshot
        assert len(created) <= 1
        for path in created:
            assert re.fullmatch(r"goldenhoop-wizard\.[a-zA-Z0-9]{8}", path.name) and path.resolve() == path
            assert path.stat().st_uid == 0 and path.stat().st_mode & 0o777 == 0o700
            shutil.rmtree(path)


def docker_contract(assets):
    before = output("systemctl", "--version").splitlines()[0]
    distro = dict(line.split("=", 1) for line in Path("/etc/os-release").read_text().splitlines() if "=" in line)
    version = distro["VERSION_ID"].strip('"')
    assert distro["ID"] == "ubuntu" and version in ("22.04", "24.04")
    status = output("bash", assets / "goldenhoop-install.sh", "--check")
    if version == "22.04":
        assert before.startswith("systemd 249 ") and "需要 systemd 254+" in status
    cold_docker()
    assert "单机沙箱：确认后可自动补齐" in output("bash", assets / "goldenhoop-install.sh", "--check")
    assert not ROOT.exists()
    menu(assets, [1, 0, 0])
    assert not shutil.which("docker"), "cancel started installation"
    try:
        pid_before_reload = interrupt_docker_reload(assets)
        preview = output("bash", assets / "goldenhoop-install.sh", "--menu-v4", "--cached-release", assets, data=b"0\n")
        assert "自动修复并继续安装" in preview and "资源配额" not in preview
        menu(assets, [1, 1, 0])
        assert output("docker", "compose", "version")
        assert "单机沙箱：可用" in output("bash", assets / "goldenhoop-install.sh", "--check")
        daemon = output("systemctl", "show", "docker.service", "-p", "MainPID", "--value")
        assert daemon == pid_before_reload and not (ROOT / "docker-runsc-pending.json").exists()
        receipt = json.loads((ROOT / "docker/receipt").read_bytes())
        credentials = hashlib.sha256((ROOT / "docker/.env").read_bytes()).hexdigest()
        health = json.loads(compose("exec", "-T", "api", "goldenhoop", "doctor", "--limit", "1"))["health"]
        assert health["worker_ready"] is True
        tags = json.loads(output("docker", "image", "inspect", receipt["workload_image"]))[0]["RepoTags"]
        image, = [tag for tag in tags if re.fullmatch(r"goldenhoop-host-install-agent:[0-9]+-[0-9]+", tag)]

        def live(sandbox):
            ident = output("docker", "ps", "-q", "--filter", f"label=dev.goldenhoop.sandbox={sandbox}",
                           "--filter", "label=dev.goldenhoop.role=sandbox").splitlines()
            assert len(ident) == 1 and output("docker", "inspect", "-f", "{{.HostConfig.Runtime}}", ident[0]) == "runsc"
            return ident[0]

        def restart():
            menu(assets, [1, 1, 0])
            assert output("systemctl", "show", "docker.service", "-p", "MainPID", "--value") == daemon
            assert hashlib.sha256((ROOT / "docker/.env").read_bytes()).hexdigest() == credentials
            again = json.loads(compose("exec", "-T", "api", "goldenhoop", "doctor", "--limit", "1"))["health"]
            assert again["installation_id"] == health["installation_id"] and again["worker_ready"] is True

        sandbox, ident = workload(docker_cli, live, restart, "local-gvisor", image, pids=128)
        assert not output("docker", "ps", "-aq", "--filter", f"label=dev.goldenhoop.sandbox={sandbox}")
        # Rehearse the configuration exchange without admitting a new writer.
        menu(assets, [6, 1, 1, 1, 0])
        backup, = (ROOT / "docker-backups").iterdir()
        assert json.loads((backup / "manifest.json").read_bytes())["installation"] == health["installation_id"]
        menu(assets, [6, 1, 2, backup.name, 0])
        menu(assets, [6, 1, 3, backup.name, 1, 0])
        candidate, = (ROOT / "docker-candidates").iterdir()
        assert (candidate / "prepared.json").is_file()
        proof = json.loads((candidate / "upgrade.json").read_bytes())
        assert proof["installation"] == health["installation_id"]
        assert proof["backup_sha256"] == proof["source_sha256"]
        menu(assets, [6, 1, 7, candidate.name, 1, 0])
        assert json.loads((ROOT / "docker/receipt").read_bytes())["volume_set"] == candidate.name
        menu(assets, [6, 1, 8, candidate.name, 1, 0])
        assert "volume_set" not in json.loads((ROOT / "docker/receipt").read_bytes())
        menu(assets, [6, 1, 6, candidate.name, 1, 0])
        assert not candidate.exists()
        restart()
        assert json.loads(docker_cli("get", sandbox))["cleanup"] == "complete"
        return {"ubuntu": version, "systemd": before, "docker_initially_absent": True, "runtime": "runsc", "installation_preserved": True,
                "verified_backup_and_prewrite_rollback": True,
                "reload_interruption_recovered_with_same_pid": True,
                "sandbox": sandbox, "container": ident, "workload": "passed", "cleanup": "complete"}
    finally:
        if (ROOT / "docker/receipt").is_file():
            assert json.loads((ROOT / "docker/receipt").read_bytes())["kind"] == "goldenhoop-managed-docker"
            compose("down", "--volumes", "--remove-orphans")
            assert not output("docker", "ps", "-aq", "--filter", "label=com.docker.compose.project=goldenhoop-managed")
            assert not output("docker", "volume", "ls", "-q", "--filter", "label=com.docker.compose.project=goldenhoop-managed")


def k(*args):
    return output(K3S / "kubectl", "--kubeconfig", K3S / "installation-kubeconfig.json", "--context", "default", *args, timeout=90)


def selected_state(namespace):
    records = [p for p in ROOT.glob("cluster-*/installed.json")
               if json.loads((p.parent / "owner.json").read_bytes())["identity"]["namespace"] == namespace]
    path, = records
    return path.parent, json.loads(path.read_bytes())


def remove_cni_namespaces(owned):
    pending, failures = [], []
    for ns, uid in owned.items():
        try:
            actual = k("get", "ns", ns, "--ignore-not-found", "-o", "jsonpath={.metadata.uid}")
            if not actual:
                continue
            assert actual == uid, "probe namespace UID changed"
            k("delete", "namespace", ns, "--ignore-not-found", "--wait=false")
            pending.append(ns)
        except (AssertionError, OSError, subprocess.SubprocessError) as error:
            failures.append((ns, "request", error))
    for ns in pending:
        try:
            k("wait", "--for=delete", "--timeout=75s", "namespace/" + ns)
        except (OSError, subprocess.SubprocessError) as error:
            failures.append((ns, "confirm", error))
    return failures


def verify_cni(cluster, image):
    left, right = [f"gh-policy-{uuid4().hex[:10]}" for _ in range(2)]
    marker = uuid4().hex
    kubeconfig = K3S / "installation-kubeconfig.json"
    known = k("get", "ns", "kube-system", "-o", "jsonpath={.metadata.uid}")
    assert known == cluster
    created = {}

    def create(obj):
        assert k("get", "ns", "kube-system", "-o", "jsonpath={.metadata.uid}") == known
        return json.loads(output(K3S / "kubectl", "--kubeconfig", kubeconfig, "create", "-f", "-", "-o", "json",
                                 data=json.dumps(obj).encode()))

    def dial(src, dest, nonce):
        return k("-n", src, "exec", "probe", "--", "python3", "-c", DIAL, dest, nonce)

    try:
        for name, token in ((left, marker), (right, marker[::-1])):
            namespace = create({"apiVersion": "v1", "kind": "Namespace", "metadata": {
                "name": name, "labels": {"pod-security.kubernetes.io/enforce": "restricted"}}})
            created[name] = namespace["metadata"]["uid"]
            probe = pod(name, image, token)
            # The published agent's /workspace belongs to UID/GID 1000, not the probe user.
            probe["spec"]["containers"][0]["workingDir"] = "/"
            probe["spec"]["terminationGracePeriodSeconds"] = 5
            create(probe)
            k("-n", name, "wait", "--for=condition=Ready", "--timeout=55s", "pod/probe")
        before = {ns: json.loads(k("-n", ns, "get", "pod", "probe", "-o", "json")) for ns in (left, right)}
        ips = {ns: item["status"]["podIP"] for ns, item in before.items()}
        assert ips[left] != ips[right]
        def endpoints():
            return [dial(left, ips[right], marker[::-1]), dial(right, ips[left], marker)]

        assert endpoints() == ["connected", "connected"]
        applied = create({"apiVersion": "networking.k8s.io/v1", "kind": "NetworkPolicy",
                          "metadata": {"namespace": left, "name": "probe-default-deny"},
                          "spec": {"podSelector": {}, "policyTypes": ["Ingress", "Egress"]}})
        deadline = time.monotonic() + 30
        while endpoints() != ["blocked", "blocked"]:
            assert time.monotonic() < deadline, "K3s did not enforce both directions"
            time.sleep(.5)
        assert endpoints() == ["blocked", "blocked"]
        for namespace, token in ((left, marker), (right, marker[::-1])):
            assert dial(namespace, "127.0.0.1", token) == "connected"
            after = json.loads(k("-n", namespace, "get", "pod", "probe", "-o", "json"))
            assert after["metadata"]["uid"] == before[namespace]["metadata"]["uid"]
            assert after["status"]["containerStatuses"][0]["containerID"] == before[namespace]["status"]["containerStatuses"][0]["containerID"]
        print("CNI verified connectivity, isolation, and unchanged local listeners; confirming namespace cleanup.", flush=True)
        return {"policy_uid": applied["metadata"]["uid"], "before": ["connected", "connected"],
                "after": ["blocked", "blocked"], "same_pods_listening": True}
    finally:
        failed = sys.exc_info()[0] is not None
        failures = remove_cni_namespaces(created)
        if failures:
            detail = ", ".join(f"{ns} ({phase}: {type(exc).__name__})" for ns, phase, exc in failures)
            message = "CNI probe namespace cleanup failed: " + detail
            if not failed:
                raise AssertionError(message) from failures[0][2]
            print(message, file=sys.stderr, flush=True)


def wait_for_cri_collection(namespace, pod_uid):
    # Two kubelet GC periods plus a small allowance; stopped records still fail if left behind.
    deadline = time.monotonic() + 125
    observed = []
    while time.monotonic() < deadline:
        native = json.loads(output(K3S / "crictl", "pods", "--namespace", namespace, "-o", "json", timeout=5))["items"]
        states = {p["state"] for p in native if p["metadata"]["uid"] == pod_uid}
        assert states <= {"SANDBOX_READY", "SANDBOX_NOTREADY"}
        current = ",".join(sorted(states)) if states else "absent"
        if not observed or observed[-1] != current:
            observed.append(current)
        if not states:
            return observed
        time.sleep(1)
    raise AssertionError("the original sandbox's CRI record was not collected")


def cluster_workload(assets, ns, route, invoke_menu=menu, *, external_s3=None, observe_placement=None, timings=None):
    state, installed = selected_state(ns)
    pid_limit = json.loads((state / "worker.json").read_bytes())["podPidLimit"]
    assert type(pid_limit) is int and 0 < pid_limit <= 2**32 - 1
    probe = installed["public_workload_probe"]
    assert probe["cleanup"] == "complete" and probe["cri_runtime"] == "io.containerd.runsc.v1"
    assert probe["pod_pid_limit"] == pid_limit
    assert probe["cri_states"][0] == "SANDBOX_READY" and probe["cri_states"][-1] == "absent"
    scope = json.loads((state / "scope.json").read_bytes())
    token = Path(installed["token_file"]).read_bytes()
    credentials = {p.name: p.read_bytes() for p in state.glob("*.kubeconfig")}
    assert len(credentials) == (3 if external_s3 is not None else 4)
    api = [state / "bundle/bin/goldenhoop", "--endpoint", installed["endpoint"]]
    env = {k: v for k, v in os.environ.items() if not k.startswith("GOLDENHOOP_")}
    env["GOLDENHOOP_API_TOKEN"] = token.decode().strip()
    network = json.loads(k("get", "networkpolicy", "goldenhoop-default-deny", "-n", ns, "-o", "json"))
    assert network["metadata"]["namespace"] == ns
    assert set(network["spec"]["policyTypes"]) == {"Ingress", "Egress"} and network["spec"]["podSelector"] == {}
    assert not network["spec"].get("ingress") and not network["spec"].get("egress")
    for name in credentials:
        conf = state / name
        cmd = [K3S / "kubectl", "--kubeconfig", conf, "--request-timeout", "15s"]
        who = json.loads(output(*cmd, "auth", "whoami", "-o", "json"))["status"]["userInfo"]
        assert who["username"].startswith("system:serviceaccount:") and "system:masters" not in who.get("groups", [])
        denied = run(*cmd, "auth", "can-i", "get", "secrets", "-n", ns, check=False)
        assert denied.returncode == 1 and denied.stdout.strip() == b"no"

    def cli(*args):
        return run(*api, *args, env=env, timeout=180).stdout

    def live(sandbox):
        selector = "goldenhoop.io/sandbox=" + sandbox
        pods = json.loads(k("get", "pods", "-n", ns, "-l", selector, "-o", "json"))["items"]
        pod, = pods
        assert pod["spec"]["runtimeClassName"] == installed["runtime_class"]
        assert k("get", "runtimeclass", installed["runtime_class"], "-o", "jsonpath={.handler}") == "runsc-loopback"
        guard, = pod["status"]["initContainerStatuses"]
        assert guard["state"]["terminated"]["exitCode"] == 0
        assert cli("exec", sandbox, "--", "/bin/sh", "-ec",
                   "test -r /proc/gvisor/kernel_is_gvisor; test \"$(awk 'NR>2 {print $1}' /proc/net/dev)\" = 'lo:'") == b""
        witness = {"name": pod["metadata"]["name"], "uid": pod["metadata"]["uid"], "selector": selector}
        if observe_placement is not None:
            witness["placement"] = observe_placement(installed, pod)
        return witness

    def restart():
        invoke_menu(assets, route)
        _, later = selected_state(ns)
        assert {k: v for k, v in later.items() if k != "public_workload_probe"} == {
            k: v for k, v in installed.items() if k != "public_workload_probe"}
        assert later["public_workload_probe"]["cleanup"] == "complete" and Path(later["token_file"]).read_bytes() == token
        assert later["public_workload_probe"]["pod_pid_limit"] == pid_limit
        assert {p.name: p.read_bytes() for p in state.glob("*.kubeconfig")} == credentials

    sandbox, obj = workload(cli, live, restart, "kubernetes-gvisor", scope["agentImage"],
                            pids=pid_limit, external_s3=external_s3, timings=timings)
    assert not json.loads(k("get", "pods", "-n", ns, "-l", obj["selector"], "-o", "json"))["items"]
    cri_states = wait_for_cri_collection(ns, obj["uid"])
    proof = {"installation": installed["installation_id"], "namespace_uid": installed["namespace_uid"],
             "runtime": "runsc-loopback", "guest_marker": True, "loopback_only": True, "scoped_accounts": True,
             "default_deny": True, "installation_preserved": True, "sandbox": sandbox, "pod_pid_limit": pid_limit,
             "pod_uid": obj["uid"], "cri_states": cri_states, "workload": "passed", "cleanup": "complete"}
    if observe_placement is not None:
        proof["placement"] = obj["placement"]
    return proof


def stop_cluster(namespaces):
    if not ROOT.is_dir():
        return
    for state in ROOT.glob("cluster-*"):
        owner = state / "owner.json"
        if not owner.is_file():
            continue
        item = json.loads(owner.read_bytes())
        if item["identity"]["namespace"] not in namespaces:
            continue
        assert re.fullmatch(r"[0-9a-f]{16}", item["owner"])
        for role in ("service", "operator", "node", "postgres", "s3"):
            unit = f"goldenhoop-{item['owner']}-{role}.service"
            if Path("/etc/systemd/system", unit).is_file():
                run("systemctl", "stop", unit, timeout=95)
                assert run("systemctl", "is-active", unit, check=False).returncode != 0
    if (K3S / "installation-kubeconfig.json").is_file():
        for ns in namespaces:
            for name in (ns, ns + "-data"):
                k("delete", "namespace", name, "--ignore-not-found", "--wait=false")
    if Path("/etc/systemd/system/goldenhoop-k3s.service").is_file():
        run("systemctl", "stop", "goldenhoop-k3s.service", timeout=95)
        assert run("systemctl", "is-active", "goldenhoop-k3s.service", check=False).returncode != 0


def external_storage_contract(assets, route, namespace, resources):
    from artifact_contract import IMAGE as S3_IMAGE
    from installer_external_recovery_contract import recover_external
    from installer_external_recovery_fixture import ExternalBackends

    run("docker", "pull", "postgres:17-bookworm", timeout=240)
    run("docker", "pull", S3_IMAGE, timeout=240)
    backends = ExternalBackends(resources)
    metadata = backends.postgres("metadata")
    journal = backends.postgres("journal")
    assert metadata.url != journal.url
    metadata.query("CREATE TABLE gh_installer_fixture (value text NOT NULL);\n"
                   "INSERT INTO gh_installer_fixture VALUES ('keep');\n")

    store = backends.s3()
    sentinel = "fixture-keep.txt"
    content = b"preserve existing fixture content\n"
    store.admin("PUT", sentinel, data=content)

    config = Path(resources.enter_context(tempfile.TemporaryDirectory(prefix="gh-external-store-")))
    def private(name, value):
        path = config / name
        path.write_text(value + "\n", encoding="utf-8")
        assert path.stat().st_mode & 0o077 == 0
        return str(path)

    settings = private("storage.json", json.dumps({
        "metadataUrlFile": private("metadata.url", metadata.url),
        "journalUrlFile": private("journal.url", journal.url),
        "s3Endpoint": store.endpoint,
        "s3Bucket": store.bucket,
        "s3Region": "us-east-1",
        "s3AccessKeyFile": private("s3-access", store.access),
        "s3SecretKeyFile": private("s3-secret", store.secret),
    }))
    selected = [*route, 2, settings, namespace, 1, 0]
    menu(assets, selected)
    proof = cluster_workload(assets, namespace, selected, external_s3=store)
    assert not k("get", "namespace", namespace + "-data", "--ignore-not-found", "-o", "name")
    assert metadata.query("SELECT installation_id::text FROM goldenhoop_control.metadata WHERE singleton;") == proof["installation"]
    assert metadata.query("SELECT value FROM gh_installer_fixture;") == "keep"
    instance, sandbox = str(UUID(proof["installation"])), str(UUID(proof["sandbox"]))
    assert journal.query(
        f"SELECT EXISTS (SELECT 1 FROM goldenhoop_kube_allocations_v1 WHERE installation_id = '{instance}' "
        f"AND sandbox_id = '{sandbox}' AND receipt IS NOT NULL AND collection IS NOT NULL);"
    ) == "t"
    assert store.admin("GET", sentinel) == content
    assert bucket_objects(store) == {sentinel}
    proof.update(external_metadata=True, external_journal=True, external_s3_artifact=True,
                 existing_data_preserved=True, managed_storage_namespace_absent=True)
    proof["recovery"] = recover_external(namespace, backends, sentinel, content)
    return proof


@contextmanager
def unavailable_hub():
    """Limit the fault to the disposable installer job, including containerd."""
    assert os.environ["GH_TEST_RUNNER"] == "github-hosted" and os.environ["GITHUB_ACTIONS"] == "true"
    hosts = Path("/etc/hosts")
    original = hosts.read_bytes()
    domains = ("registry-1.docker.io", "auth.docker.io", "index.docker.io")
    blocked = original + b"\n127.0.0.1 " + " ".join(domains).encode() + b"\n"
    try:
        hosts.write_bytes(blocked)
        for domain in domains:
            assert {x[4][0] for x in socket.getaddrinfo(domain, 443)} == {"127.0.0.1"}
            with socket.socket() as probe:
                assert probe.connect_ex((domain, 443)) != 0
        yield
    finally:
        assert hosts.read_bytes() == blocked, "unexpected change in disposable runner hosts file"
        hosts.write_bytes(original)
        assert hosts.read_bytes() == original


def resume_beta4(assets, namespace):
    assert output("getconf", "GNU_LIBC_VERSION") == "glibc 2.35"
    pins = {
        "goldenhoop-install.sh": "9b224e1f82d9db97ec91ebc70bba34cea298e009b27ceec2d1d045b1d47bc3c8",
        "goldenhoop-kubernetes-linux-amd64.tar.gz": "6d75a71f39c26c84fb2ab66fb35434620815138711aa4891be78f22dcf1a26dd",
        "goldenhoop-agent-linux-amd64.tar.gz": "31a01b014f5672fdff0579ce8ee04ec9d72192e123aa0afa05d3b05d747e32f6",
        "GOLDENHOOP-DISTRIBUTION.json": "f20cf3ef8d58c57153fdb37c71338c0b6a0d07839fd123f2ea4c7cb03b7568fd",
    }
    with tempfile.TemporaryDirectory() as directory:
        old = Path(directory)
        for name, digest in pins.items():
            url = "https://github.com/mark0-cn/GoldenHoop/releases/download/v0.1.0-beta.4/" + name
            subprocess.run(["curl", "-q", "-fsSL", "--retry", "3", "--proto", "=https", "--proto-redir", "=https",
                            "--connect-timeout", "15", url, "-o", old / name], check=True, timeout=300)
            assert packet(old, [name]) == digest
        failed = run("bash", old / "goldenhoop-install.sh", "--menu-v4", "--cached-release", old,
                     data=f"3\n1\n{namespace}\n1\n".encode(), timeout=1350, check=False)
        assert failed.returncode and b"goldenhoop-kube-operator crd" in failed.stderr, "expected beta.4 loader failure"
    state, = ROOT.glob("cluster-*/owner.json")
    state = state.parent
    owner = (state / "owner.json").read_bytes()
    original = json.loads(owner)
    assert original["identity"]["version"] == "0.1.0-beta.4" and not (state / "installed.json").exists()
    failure = run(state / "bundle/bin/goldenhoop-kube-operator", "crd", check=False)
    assert failure.returncode != 0 and b"GLIBC_2.38" in failure.stderr
    node_uid = k("get", "node", original["identity"]["node"], "-o", "jsonpath={.metadata.uid}")
    namespace_uid = k("get", "namespace", namespace, "-o", "jsonpath={.metadata.uid}")
    before = output("systemctl", "show", "goldenhoop-k3s", "-p", "MainPID", "--value")
    command = ["bash", assets / "goldenhoop-install.sh", "--menu-v4", "--cached-release", assets]
    preview = output(*command, data=b"1\n0\n0\n", timeout=100)
    assert "上次安装未完成" in preview and "资源配额" not in preview
    assert (state / "owner.json").read_bytes() == owner and not (state / "previous").exists()
    subprocess.run(command, input=b"1\n1\n0\n", timeout=1350, check=True)
    current, installed = selected_state(namespace)
    assert current == state and installed["namespace_uid"] == namespace_uid
    assert (state / "previous/owner.json").read_bytes() == owner
    assert (state / "previous/bundle/SHA256SUMS").is_file()
    final = json.loads((state / "owner.json").read_bytes())
    assert (final["owner"], final["ports"]) == (original["owner"], original["ports"])
    assert final["identity"]["version"] == json.loads((assets / "GOLDENHOOP-DISTRIBUTION.json").read_bytes())["version"]
    assert not (state / "progress.json").exists()
    assert k("get", "node", installed["node"], "-o", "jsonpath={.metadata.uid}") == node_uid
    assert before != "0" and output("systemctl", "show", "goldenhoop-k3s", "-p", "MainPID", "--value") == before
    return {"from": "0.1.0-beta.4", "failure": "GLIBC_2.38", "owner_and_ports_preserved": True,
            "node_uid": node_uid, "namespace_uid": namespace_uid, "backup_verified": True, "cancel_preserved": True}


def cluster_contract(assets, *, timings=None):
    assert not ROOT.exists() and not Path(NODE_SOCKET).exists()
    assert "新建 K3s：确认后可自动补齐" in output("bash", assets / "goldenhoop-install.sh", "--check")
    assert not ROOT.exists()
    suffix = uuid4().hex[:8]
    first, second, third = (prefix + suffix for prefix in ("gh-k3s-", "gh-existing-", "gh-external-"))
    new = [3, 1, first, 1, 0]
    with ExitStack() as stores:
        try:
            menu(assets, [3, 1, first, 0, 0])
            assert not ROOT.exists(), "cancel created a cluster"
            os_info = platform.freedesktop_os_release()
            ubuntu = os_info["VERSION_ID"]
            assert os_info["ID"] == "ubuntu" and ubuntu in ("22.04", "24.04")
            recovery = {}
            with unavailable_hub():
                if ubuntu == "22.04":
                    recovery = resume_beta4(assets, first)
                else:
                    menu(assets, new)
                for name in ("postgres", "s3"):
                    pod_info = json.loads(k("get", "pod", name + "-0", "-n", first + "-data", "-o", "json"))
                    container, = pod_info["spec"]["containers"]
                    assert container["imagePullPolicy"] == "Never" and "@sha256:" in container["image"]
                    assert pod_info["status"]["containerStatuses"][0]["ready"] is True
            assert "新建 K3s：可用" in output("bash", assets / "goldenhoop-install.sh", "--check")
            managed = cluster_workload(assets, first, new)
            _, found = selected_state(first)
            cni = verify_cni(found["cluster"]["cluster_uid"], found["agent"])
            kubeconf = K3S / "installation-kubeconfig.json"
            node = found["node"]
            select = [3, 3, str(kubeconf), "default", node, found["runtime_class"], NODE_SOCKET]
            reattach = [*select, 1, "local-path", second, 1, 0]
            menu(assets, reattach)
            existing = cluster_workload(assets, second, reattach)
            external = external_storage_contract(assets, select, third, stores)
            from helm_failover import exercise
            helm = exercise(assets, first, timings=timings)
            placements = (managed, existing, external)
            assert len({item["installation"] for item in placements}) == len(placements)
            assert len({item["namespace_uid"] for item in placements}) == len(placements)
            # An in-place beta.4 repair deliberately retains its validated 1.36 server.
            release = "v1.36.7+k3s1" if recovery else "v1.37.3+k3s1"
            assert k("get", "node", node, "-o", "jsonpath={.status.nodeInfo.kubeletVersion}") == release
            assert json.loads(k("get", "--raw", "/version"))["gitVersion"] == release
            if not recovery:
                kubelet = json.loads(k("get", "--raw", f"/api/v1/nodes/{node}/proxy/configz"))["kubeletconfig"]
                assert kubelet["featureGates"]["InPlacePodVerticalScalingMemoryBackedVolumes"] is True
            return {"ubuntu": ubuntu, "hub_unavailable": True, "storage_preloaded": True, "recovery": recovery,
                    "k3s": managed, "existing": existing, "external": external, "cni": cni, "helm": helm,
                    "k3s_version": release,
                    "same_live_cluster_independent_installations": True}
        finally:
            stop_cluster((first, second, third))


def main():
    # These receipts check the original Chinese onboarding and recovery prompts.
    os.environ["GOLDENHOOP_LANG"] = "zh-CN"
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("case", choices=("docker", "cluster"))
    p.add_argument("assets", type=Path)
    p.add_argument("report", type=Path)
    args = p.parse_args()
    assert os.geteuid() == 0 and os.environ["GITHUB_ACTIONS"] == "true" and os.environ["GH_TEST_RUNNER"] == "github-hosted"
    assert re.fullmatch(r"[0-9a-f]{40}", os.environ["GITHUB_SHA"])
    os.umask(0o077)
    receipt = json.loads((args.assets / "GOLDENHOOP-DISTRIBUTION.json").read_bytes())
    assert receipt["source_commit"] == os.environ["GITHUB_SHA"]
    timings = {}
    report = {"case": args.case, "source_commit": receipt["source_commit"], "result": "failed",
              "run_id": os.environ["GITHUB_RUN_ID"], "run_attempt": int(os.environ["GITHUB_RUN_ATTEMPT"]),
              "distribution_sha256": packet(args.assets, ["GOLDENHOOP-DISTRIBUTION.json"]),
              "entry_sha256": packet(args.assets, ["goldenhoop-install.sh"])}
    try:
        if args.case == "docker":
            report.update(docker_contract(args.assets))
        else:
            chart = f"goldenhoop-{receipt['version']}.tgz"
            report["chart_sha256"] = packet(args.assets, [chart])
            assert report["chart_sha256"] == receipt["files"][chart]
            report.update(cluster_contract(args.assets, timings=timings))
        report["result"] = "passed"
    finally:
        args.report.write_text(json.dumps(report, indent=2) + "\n")
        args.report.chmod(0o644)
    if args.case == "cluster":
        from acceptance_metrics import publish
        publish("helm", [timings], args.report)


if __name__ == "__main__":
    main()
