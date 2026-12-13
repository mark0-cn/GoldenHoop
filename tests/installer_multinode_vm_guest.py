"""Set up the nodes and run the installer contract inside the private QEMU pair."""

import argparse
from functools import partial
import hashlib
import json
import os
from pathlib import Path
import re
import sys
import tarfile
import time
from uuid import uuid4

sys.path.insert(0, str(Path(__file__).resolve().parent))
from installer_bootstrap_contract import K3S, k, output, run, selected_state
from installer_multinode_contract import HOSTNAME, contract, kube_json, launch_wizard, namespace_uid
from installer_offline_vm_guest import offline_host


MEDIA = Path("/srv/gh-multinode")
GATEWAY = "192.168.62.1"
NODES = {"target": ("gh-test-target", "192.168.62.10", "52:54:00:62:00:10"),
         "peer": ("gh-test-peer", "192.168.62.11", "52:54:00:62:00:11")}
SEED = "gh-multinode-seed"
PEER_STATE = Path("/var/lib/gh-multinode-peer")
WITNESS_IMAGE = "docker.io/rancher/mirrored-library-busybox:1.38.0"
RECEIPT = "/var/log/goldenhoop-multinode-{}.json"
DISTRIBUTION = "GOLDENHOOP-DISTRIBUTION.json"


def release_revision(release):
    revision = None
    with tarfile.open(release, "r|gz") as tar:
        # A lookup by name scans to the end before extraction tries to seek back.
        for item in tar:
            if item.name != DISTRIBUTION:
                continue
            assert revision is None and item.isfile() and 0 < item.size <= 1024**2, "invalid distribution receipt"
            with tar.extractfile(item) as file:
                receipt = json.load(file)
            revision = receipt["source_commit"]
            assert isinstance(revision, str) and re.fullmatch(r"[0-9a-f]{40}", revision)
    assert revision is not None, "missing distribution receipt"
    return revision


def read_inputs(role, report):
    identity = json.loads((MEDIA / "inputs.json").read_bytes())
    assert re.fullmatch(r"[0-9a-f]{40}", identity["source_commit"])
    assert re.fullmatch(r"[0-9a-f]{32}", identity["fixture_id"])
    dependencies = identity["dependency_name"]
    assert re.fullmatch(r"goldenhoop-deps-ubuntu-24\.04-amd64-k3s-[0-9a-z.-]+\.tar\.gz", dependencies)
    pack, release = MEDIA / dependencies, MEDIA / "release.tar.gz"
    for path, field in ((MEDIA / "goldenhoop-install.sh", "entry_sha256"), (pack, "dependency_sha256"),
                        (release, "release_sha256")):
        with path.open("rb") as file:
            assert hashlib.file_digest(file, "sha256").hexdigest() == identity[field], f"wrong {field}"
    assert release_revision(release) == identity["source_commit"], "release receipt has wrong source"
    assert output("hostname") == NODES[role][0]
    assert offline_host() == GATEWAY
    report.update(identity, role=role, cold_and_offline=True, private_gateway=GATEWAY)
    return pack, release


def seed(release, report, machine):
    report["stage"] = "seed_3_2"
    result = launch_wizard(MEDIA, [3, 2, SEED, 1, 1, NODES["peer"][0], machine, NODES["peer"][1], 1, 0],
                           archive=release)
    assert result.returncode == 0, f"3 -> 2 installer exited {result.returncode}"
    _, installed = selected_state(SEED)
    assert installed["node"] == NODES["target"][0] and installed["worker_ready"]
    directory = K3S / "join-tokens"
    journal, = [path for path in directory.glob("*.json") if not path.name.endswith(".join.json")]
    bundle = json.loads((directory / (journal.stem + ".join.json")).read_bytes())
    assert all(bundle[field].encode() not in result.stdout + result.stderr for field in ("token", "management_key"))
    report.update(stage="seed_ready", cluster_uid=installed["cluster"]["cluster_uid"],
                  seed_installation=installed["installation_id"], join_request=journal.stem)


def join(pack, report):
    bundle = sys.stdin.buffer.read(16385)
    assert 0 < len(bundle) <= 16384, "invalid private join file size"
    report["stage"] = "join_peer"
    assert pack.is_file() and pack.parent == MEDIA
    PEER_STATE.mkdir(mode=0o700)
    join_file = PEER_STATE / "join.json"
    with join_file.open("xb") as file:
        file.write(bundle)
    result = launch_wizard(MEDIA, [3, 4, 1, join_file, 1, 0], archive=MEDIA / "release.tar.gz")
    secrets = [json.loads(bundle)[field].encode() for field in ("token", "management_key")]
    assert all(secret not in result.stdout + result.stderr for secret in secrets), "join secret leaked"
    if result.returncode:
        logs = run("journalctl", "-u", "goldenhoop-k3s-agent.service", "--no-pager", "-o", "cat",
                   timeout=30, check=False)
        assert logs is None or all(secret not in logs.stdout + logs.stderr for secret in secrets), "join secret leaked on failure"
        raise AssertionError("agent installer failed")
    journal = run("journalctl", "-u", "goldenhoop-k3s-agent.service", "--no-pager", "-o", "cat", timeout=30).stdout
    service = run("systemctl", "cat", "goldenhoop-k3s-agent.service", timeout=30).stdout
    pid = int(output("systemctl", "show", "goldenhoop-k3s-agent.service", "-p", "MainPID", "--value"))
    assert pid > 0
    argv = Path(f"/proc/{pid}/cmdline").read_bytes()
    environment = Path(f"/proc/{pid}/environ").read_bytes()
    assert all(secret not in result.stdout + result.stderr + journal + service + argv + environment for secret in secrets), "join secret leaked"
    report["stage"] = "agent_started"


def wait_nodes():
    expected = {spec[0] for spec in NODES.values()}
    end = time.monotonic() + 240
    while time.monotonic() < end:
        nodes = kube_json("get", "nodes", "--request-timeout=5s")["items"]
        assert {n["metadata"]["name"] for n in nodes} <= expected, "an unexpected node joined the fixture"
        ready = {n["metadata"]["name"]: n for n in nodes if any(
            c["type"] == "Ready" and c["status"] == "True" for c in n["status"]["conditions"])}
        if ready.keys() == expected:
            versions = {n["status"]["nodeInfo"]["kubeletVersion"] for n in ready.values()}
            assert len(versions) == 1 and "+k3s" in next(iter(versions))
            return {role: {"name": spec[0], "uid": ready[spec[0]]["metadata"]["uid"]} for role, spec in NODES.items()}
        time.sleep(2)
    raise AssertionError("both owned K3s nodes did not become Ready")


def create_witness(nodes):
    nonce = uuid4().hex
    ns = "gh-peer-" + nonce[:12]
    pod = "witness"
    def create(obj):
        return json.loads(output(K3S / "kubectl", "--kubeconfig", K3S / "installation-kubeconfig.json",
                                 "--context", "default", "create", "-f", "-", "-o", "json",
                                 data=json.dumps(obj).encode()))
    namespace = create({"apiVersion": "v1", "kind": "Namespace", "metadata": {"name": ns}})
    probe = create({"apiVersion": "v1", "kind": "Pod", "metadata": {"name": pod, "namespace": ns},
                    "spec": {"restartPolicy": "Never", "nodeSelector": {HOSTNAME: nodes["peer"]["name"]},
                             "automountServiceAccountToken": False,
                             "securityContext": {"runAsNonRoot": True, "runAsUser": 65532,
                                                 "seccompProfile": {"type": "RuntimeDefault"}},
                             "containers": [{"name": "witness", "image": WITNESS_IMAGE, "imagePullPolicy": "Never",
                                             "securityContext": {"allowPrivilegeEscalation": False,
                                                                 "capabilities": {"drop": ["ALL"]}},
                                             "command": ["/bin/sh", "-ec",
                                                         'umask 077; printf %s "$1" >/tmp/gh-peer-nonce; exec sleep 7200',
                                                         "fixture", nonce]}]}})
    k("wait", "-n", ns, "--for=condition=Ready", "--timeout=65s", "pod/" + pod)
    return {"cluster_uid": namespace_uid("kube-system"), "seed_namespace": SEED, "target": nodes["target"],
            "peer": {**nodes["peer"], "namespace": ns, "namespace_uid": namespace["metadata"]["uid"], "pod": pod,
                     "pod_uid": probe["metadata"]["uid"], "marker_sha256": hashlib.sha256(nonce.encode()).hexdigest()}}


def maintenance_probe(request):
    """Exercise PDB-aware eviction on one fixture-owned Deployment."""
    nodes = wait_nodes()
    namespace = "gh-maintenance-" + uuid4().hex[:12]
    kubectl = [K3S / "kubectl", "--kubeconfig", K3S / "installation-kubeconfig.json", "--context", "default"]
    def create(value):
        return json.loads(output(*kubectl, "create", "-f", "-", "-o", "json", data=json.dumps(value).encode()))
    ns = create({"apiVersion": "v1", "kind": "Namespace", "metadata": {"name": namespace}})
    uid = str(ns["metadata"]["uid"])
    labels = {"app": "gh-maintenance"}
    pod_spec = {"nodeSelector": {HOSTNAME: nodes["peer"]["name"]}, "automountServiceAccountToken": False,
                "securityContext": {"runAsNonRoot": True, "runAsUser": 65532,
                                    "seccompProfile": {"type": "RuntimeDefault"}},
                "containers": [{"name": "probe", "image": WITNESS_IMAGE, "imagePullPolicy": "Never",
                                "securityContext": {"allowPrivilegeEscalation": False,
                                                    "capabilities": {"drop": ["ALL"]}},
                                "command": ["/bin/sh", "-ec", "exec sleep 3600"]}]}
    create({"apiVersion": "apps/v1", "kind": "Deployment", "metadata": {"name": "probe", "namespace": namespace},
            "spec": {"replicas": 1, "selector": {"matchLabels": labels},
                     "template": {"metadata": {"labels": labels}, "spec": pod_spec}}})
    create({"apiVersion": "policy/v1", "kind": "PodDisruptionBudget", "metadata": {"name": "probe", "namespace": namespace},
            "spec": {"minAvailable": 1, "selector": {"matchLabels": labels}}})
    k("rollout", "status", "deployment/probe", "-n", namespace, "--timeout=90s")
    def budget(expected):
        deadline = time.monotonic() + 90
        while time.monotonic() < deadline:
            row = kube_json("get", "pdb", "probe", "-n", namespace)
            status = row.get("status", {})
            if status.get("observedGeneration") == row["metadata"]["generation"] and status.get("disruptionsAllowed") == expected:
                return
            time.sleep(2)
        raise AssertionError("PDB did not reach the requested policy")
    budget(0)
    pods = kube_json("get", "pods", "-n", namespace, "-l", "app=gh-maintenance")["items"]
    original, = pods
    original_uid = original["metadata"]["uid"]
    assert original["spec"]["nodeName"] == nodes["peer"]["name"]
    release = MEDIA / "release.tar.gz"
    cordon = launch_wizard(MEDIA, [5, 1, 7, request, 1, 0], archive=release)
    assert cordon.returncode == 0, "managed node cordon failed"
    refused = launch_wizard(MEDIA, [5, 1, 8, request, 1, 0], archive=release)
    assert refused.returncode != 0, "PDB-protected eviction unexpectedly succeeded"
    same = kube_json("get", "pod", original["metadata"]["name"], "-n", namespace)
    assert same["metadata"]["uid"] == original_uid and not same["metadata"].get("deletionTimestamp")
    journal = json.loads((K3S / "join-tokens" / (request + ".json")).read_bytes())
    assert journal["maintenance"]["state"] == "drain_incomplete"
    k("patch", "pdb", "probe", "-n", namespace, "--type=merge", "-p", '{"spec":{"minAvailable":0}}')
    budget(1)
    drained = launch_wizard(MEDIA, [5, 1, 8, request, 1, 0], archive=release)
    assert drained.returncode == 0, "PDB-permitted drain failed"
    resumed = launch_wizard(MEDIA, [5, 1, 9, request, 1, 0], archive=release)
    assert resumed.returncode == 0, "managed node resume failed"
    live = kube_json("get", "node", nodes["peer"]["name"])
    assert live["metadata"]["uid"] == nodes["peer"]["uid"] and not live.get("spec", {}).get("unschedulable", False)
    options = {"apiVersion": "v1", "kind": "DeleteOptions", "preconditions": {"uid": uid}}
    run(*kubectl, "delete", "--raw", "/api/v1/namespaces/" + namespace, "-f", "-", data=json.dumps(options).encode())
    deadline = time.monotonic() + 90
    while time.monotonic() < deadline:
        if not k("get", "namespace", namespace, "--ignore-not-found", "-o", "name"):
            break
        time.sleep(2)
    else:
        raise AssertionError("fixture maintenance namespace did not clean up")
    return {"node_uid": nodes["peer"]["uid"], "pdb_refused": True, "original_pod_uid": original_uid,
            "eviction_after_pdb_change": True, "scheduling_resumed": True, "namespace_uid": uid}


def record(stage, verify):
    report = {"result": "failed", "stage": "verify_inputs"}
    try:
        verify(report)
        report["result"] = "passed"
    except AssertionError as failure:
        report["failure"] = str(failure)[:250]
        raise
    except Exception as failure:
        report["failure_type"] = type(failure).__name__
        raise
    finally:
        path = Path(RECEIPT.format(stage))
        with path.open("x", encoding="utf-8") as file:
            json.dump(report, file, indent=2)
            file.write("\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("step", choices=("seed", "identity", "token", "join", "confirm", "restart", "maintenance",
                                         "contract", "retire-prepare", "retire-local", "retire-confirm"))
    step = parser.parse_args().step
    assert __debug__ and os.geteuid() == 0
    assert output("systemd-detect-virt", "--vm") in ("kvm", "qemu")
    os.umask(0o077)
    if step == "identity":
        assert output("hostname") == NODES["peer"][0]
        machine = Path("/etc/machine-id").read_text().strip()
        assert re.fullmatch(r"[0-9a-f]{32}", machine)
        print(machine)
    elif step == "token":
        assert output("hostname") == NODES["target"][0]
        directory = K3S / "join-tokens"
        previous = json.loads(Path(RECEIPT.format("seed")).read_bytes())
        bundle = directory / (previous["join_request"] + ".join.json")
        assert bundle.stat().st_mode & 0o777 == 0o600
        sys.stdout.buffer.write(bundle.read_bytes())
    elif step == "seed":
        def seed_step(report):
            _, release = read_inputs("target", report)
            machine = sys.stdin.buffer.read(64).decode("ascii").strip()
            assert re.fullmatch(r"[0-9a-f]{32}", machine), "invalid target machine identity"
            seed(release, report, machine)
        record(step, seed_step)
    elif step == "join":
        def join_step(report):
            pack, _ = read_inputs("peer", report)
            join(pack, report)
        record(step, join_step)
    elif step == "confirm":
        assert output("hostname") == NODES["target"][0]
        request = sys.stdin.buffer.read(64).decode("ascii").strip()
        assert re.fullmatch(r"[0-9a-f]{32}", request), "invalid join request"
        nodes = wait_nodes()
        result = launch_wizard(MEDIA, [5, 1, 6, request, 1, 0], archive=MEDIA / "release.tar.gz")
        assert result.returncode == 0, "join confirmation or token revocation failed"
        directory = K3S / "join-tokens"
        data = json.loads((directory / (request + ".json")).read_bytes())
        assert data["status"] == "joined" and data["node_uid"] == nodes["peer"]["uid"]
        assert not (directory / (request + ".token")).exists() and not (directory / (request + ".join.json")).exists()
        assert not k("get", "secret", "bootstrap-token-" + data["token_id"], "-n", "kube-system",
                     "--ignore-not-found", "-o", "name"), "bootstrap token remains"
        print(json.dumps({"request": request, "node_uid": data["node_uid"], "token_id": data["token_id"]}))
    elif step == "restart":
        assert output("hostname") == NODES["peer"][0]
        service = "goldenhoop-k3s-agent.service"
        before = int(output("systemctl", "show", service, "-p", "MainPID", "--value"))
        run("systemctl", "restart", service, timeout=120)
        after = int(output("systemctl", "show", service, "-p", "MainPID", "--value"))
        assert before > 0 and after > 0 and before != after
        bundle = json.loads((PEER_STATE / "join.json").read_bytes())
        secrets = [bundle[field].encode() for field in ("token", "management_key")]
        journal = run("journalctl", "-u", service, "--no-pager", "-o", "cat", timeout=30).stdout
        assert all(secret not in journal for secret in secrets), "join secret leaked after restart"
        print(json.dumps({"before_pid": before, "after_pid": after}))
    elif step == "maintenance":
        assert output("hostname") == NODES["target"][0]
        request = sys.stdin.buffer.read(64).decode("ascii").strip()
        assert re.fullmatch(r"[0-9a-f]{32}", request)
        print(json.dumps(maintenance_probe(request)))
    elif step == "retire-prepare":
        assert output("hostname") == NODES["target"][0]
        request = sys.stdin.buffer.read(64).decode("ascii").strip()
        assert re.fullmatch(r"[0-9a-f]{32}", request)
        previous = json.loads(Path(RECEIPT.format("contract")).read_bytes())
        assert previous["result"] == "passed" and previous["agent_join"]["request"] == request
        fixture = previous["peer_fixture"]
        namespace, uid = fixture["namespace"], fixture["namespace_uid"]
        assert re.fullmatch(r"gh-peer-[0-9a-f]{12}", namespace)
        assert namespace_uid(namespace) == uid
        options = {"apiVersion": "v1", "kind": "DeleteOptions", "preconditions": {"uid": uid}}
        run(K3S / "kubectl", "--kubeconfig", K3S / "installation-kubeconfig.json", "--context", "default",
            "delete", "--raw", "/api/v1/namespaces/" + namespace, "-f", "-", data=json.dumps(options).encode())
        deadline = time.monotonic() + 90
        while time.monotonic() < deadline:
            if not k("get", "namespace", namespace, "--ignore-not-found", "-o", "name"):
                break
            time.sleep(2)
        else:
            raise AssertionError("peer witness namespace did not clean up")
        for action in (7, 8, 10):
            result = launch_wizard(MEDIA, [5, 1, action, request, 1, 0], archive=MEDIA / "release.tar.gz")
            assert result.returncode == 0, f"retirement preparation step {action} failed"
        challenge = K3S / "join-tokens" / (request + ".retire.json")
        assert challenge.stat().st_mode & 0o777 == 0o600
        sys.stdout.buffer.write(challenge.read_bytes())
    elif step == "retire-local":
        assert output("hostname") == NODES["peer"][0]
        challenge = sys.stdin.buffer.read(16385)
        assert 0 < len(challenge) <= 16384
        path, receipt = PEER_STATE / "retire-request.json", PEER_STATE / "retire-receipt.json"
        with path.open("xb") as file:
            file.write(challenge)
        binary = Path("/var/lib/goldenhoop-installer/k3s-agent/k3s")
        env = {"PATH": "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
               "K3S_DATA_DIR": "/var/lib/goldenhoop-installer/k3s-agent/data"}
        base = [binary, "crictl", "--runtime-endpoint", "unix:///run/k3s/containerd/containerd.sock",
                "--image-endpoint", "unix:///run/k3s/containerd/containerd.sock"]
        deadline = time.monotonic() + 180
        while time.monotonic() < deadline:
            pods = json.loads(output(*base, "pods", "-o", "json", env=env, timeout=15))
            containers = json.loads(output(*base, "ps", "-a", "-o", "json", env=env, timeout=15))
            if pods.get("items") == [] and containers.get("containers") == []:
                break
            time.sleep(2)
        else:
            raise AssertionError("peer CRI retained sandboxes or containers")
        result = launch_wizard(MEDIA, [5, 2, path, receipt, 1, 0], archive=MEDIA / "release.tar.gz")
        assert result.returncode == 0, "local agent retirement failed"
        secrets = json.loads((PEER_STATE / "join.json").read_bytes())
        assert all(secrets[field].encode() not in result.stdout + result.stderr for field in ("token", "management_key"))
        assert receipt.stat().st_mode & 0o777 == 0o600
        sys.stdout.buffer.write(receipt.read_bytes())
    elif step == "retire-confirm":
        assert output("hostname") == NODES["target"][0]
        receipt = sys.stdin.buffer.read(32769)
        assert 0 < len(receipt) <= 32768
        parsed = json.loads(receipt)
        request = parsed["challenge"]["request"]
        assert re.fullmatch(r"[0-9a-f]{32}", request)
        path = K3S / "join-tokens" / (request + ".receipt")
        with path.open("xb") as file:
            file.write(receipt)
        result = launch_wizard(MEDIA, [5, 1, 11, request, path, 1, 0], archive=MEDIA / "release.tar.gz")
        assert result.returncode == 0, "controller retirement confirmation failed"
        journal = json.loads((K3S / "join-tokens" / (request + ".json")).read_bytes())
        assert journal["status"] == "retired" and not k("get", "node", NODES["peer"][0], "--ignore-not-found", "-o", "name")
        seed_receipt = json.loads(Path(RECEIPT.format("seed")).read_bytes())
        _, installed = selected_state(SEED)
        assert installed["installation_id"] == seed_receipt["seed_installation"]
        assert installed["cluster"]["cluster_uid"] == seed_receipt["cluster_uid"]
        controller = kube_json("get", "node", NODES["target"][0])
        assert any(c.get("type") == "Ready" and c.get("status") == "True" for c in controller["status"]["conditions"])
        print(json.dumps({"node_uid": journal["node_uid"], "node_absent": True, "agent_stopped": True,
                          "control_node_ready": True, "seed_installation_preserved": True}))
    else:
        timings = {}
        def execute(report):
            join = json.loads(sys.stdin.buffer.read(4096))
            assert re.fullmatch(r"[0-9a-f]{32}", join["request"])
            assert join["restart"]["before_pid"] > 0 and join["restart"]["after_pid"] > 0
            assert join["restart"]["before_pid"] != join["restart"]["after_pid"]
            assert join["maintenance"]["node_uid"] == join["node_uid"] and join["maintenance"]["pdb_refused"]
            assert join["maintenance"]["eviction_after_pdb_change"] and join["maintenance"]["scheduling_resumed"]
            journal = json.loads((K3S / "join-tokens" / (join["request"] + ".json")).read_bytes())
            assert journal["status"] == "joined" and journal["node_uid"] == join["node_uid"]
            assert journal["token_id"] == join["token_id"] and re.fullmatch(r"[a-z0-9]{6}", join["token_id"])
            assert not k("get", "secret", "bootstrap-token-" + join["token_id"], "-n", "kube-system",
                         "--ignore-not-found", "-o", "name"), "bootstrap token reappeared"
            # The seed was run with the verified read-only ISO attached to this guest.
            previous = json.loads(Path(RECEIPT.format("seed")).read_bytes())
            assert previous["stage"] == "seed_ready" and previous["result"] == "passed"
            assert previous["join_request"] == join["request"]
            report.update(json.loads((MEDIA / "inputs.json").read_bytes()), scope="guest",
                          fixture_teardown="awaiting_owner_receipt", stage="wait_for_peer")
            fixture = create_witness(wait_nodes())
            assert fixture["cluster_uid"] == previous["cluster_uid"]
            assert fixture["peer"]["uid"] == join["node_uid"]
            report["peer_fixture"] = {"namespace": fixture["peer"]["namespace"],
                                      "namespace_uid": fixture["peer"]["namespace_uid"]}
            report["agent_join"] = {"request": join["request"], "node_uid": join["node_uid"], "token_id": join["token_id"], "token_revoked": True,
                                    "restart": join["restart"]}
            report["agent_maintenance"] = join["maintenance"]
            contract(MEDIA, fixture, report, launch=partial(launch_wizard, archive=MEDIA / "release.tar.gz"),
                     timings=timings)
        record(step, execute)
        # The owner verifies the guest's immutable disk receipt independently.
        # Only numeric durations travel back over the private control channel.
        print(json.dumps(timings, allow_nan=False))


if __name__ == "__main__":
    main()
