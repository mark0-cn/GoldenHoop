"""Set up the nodes and run the installer contract inside the private QEMU pair."""

import argparse
from functools import partial
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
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
IMAGES = "k3s-airgap-images-amd64.tar.zst"
WITNESS_IMAGE = "docker.io/rancher/mirrored-library-busybox:1.38.0"
RECEIPT = "/var/log/goldenhoop-multinode-{}.json"
DISTRIBUTION = "GOLDENHOOP-DISTRIBUTION.json"


def copy_k3s(archive, destination):
    # Only these two roles from the verified dependency pack reach the agent.
    members = {"k3s": destination / "k3s", IMAGES: destination / "data/agent/images" / IMAGES}
    with tarfile.open(archive, "r|gz") as tar:
        for item in tar:
            if item.name in members:
                assert item.isfile() and 0 < item.size < 2**31
                path = members.pop(item.name)
                with tar.extractfile(item) as source, path.open("xb") as target:
                    shutil.copyfileobj(source, target, length=1024**2)
            elif item.name in ("k3s", IMAGES):
                raise AssertionError("duplicate K3s file in dependency archive")
    assert not members, "dependency archive did not contain both K3s inputs"
    (destination / "k3s").chmod(0o700)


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


def seed(release, report):
    report["stage"] = "seed_6_1"
    result = launch_wizard(MEDIA, [6, 1, SEED, 1, 0], archive=release)
    assert result.returncode == 0, f"6 -> 1 installer exited {result.returncode}"
    _, installed = selected_state(SEED)
    assert installed["node"] == NODES["target"][0] and installed["worker_ready"]
    report.update(stage="seed_ready", cluster_uid=installed["cluster"]["cluster_uid"], seed_installation=installed["installation_id"])


def join(pack, report):
    token = sys.stdin.buffer.read(512).strip()
    assert re.fullmatch(rb"K10[a-f0-9]{64}::[a-z0-9]{6}\.[a-z0-9]{16}", token), "invalid scoped bootstrap token"
    report["stage"] = "join_peer"
    (PEER_STATE / "data/agent/images").mkdir(parents=True)
    copy_k3s(pack, PEER_STATE)
    token_file = PEER_STATE / "join-token"
    with token_file.open("xb") as file:
        file.write(token + b"\n")
    run("systemd-run", "--quiet", "--unit=gh-multinode-peer", "--property=Type=exec", "--property=Delegate=yes",
        "--property=UMask=0022", PEER_STATE / "k3s", "agent", "--data-dir", PEER_STATE / "data",
        "--server", f"https://{NODES['target'][1]}:6443", "--token-file", token_file, "--node-name", NODES["peer"][0],
        "--node-ip", NODES["peer"][1], "--flannel-iface", "ghnet0", timeout=25)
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
    parser.add_argument("step", choices=("seed", "token", "join", "contract"))
    step = parser.parse_args().step
    assert __debug__ and os.geteuid() == 0
    assert output("systemd-detect-virt", "--vm") in ("kvm", "qemu")
    os.umask(0o077)
    if step == "token":
        assert output("hostname") == NODES["target"][0]
        print(output(K3S / "k3s", "token", "create", "--data-dir", K3S / "data", "--kubeconfig",
                     K3S / "installation-kubeconfig.json", "--ttl", "1h"))
    elif step == "seed":
        def seed_step(report):
            _, release = read_inputs("target", report)
            seed(release, report)
        record(step, seed_step)
    elif step == "join":
        def join_step(report):
            pack, _ = read_inputs("peer", report)
            join(pack, report)
        record(step, join_step)
    else:
        def execute(report):
            # The seed was run with the verified read-only ISO attached to this guest.
            previous = json.loads(Path(RECEIPT.format("seed")).read_bytes())
            assert previous["stage"] == "seed_ready" and previous["result"] == "passed"
            report.update(json.loads((MEDIA / "inputs.json").read_bytes()), scope="guest",
                          fixture_teardown="awaiting_owner_receipt", stage="wait_for_peer")
            fixture = create_witness(wait_nodes())
            assert fixture["cluster_uid"] == previous["cluster_uid"]
            contract(MEDIA, fixture, report, launch=partial(launch_wizard, archive=MEDIA / "release.tar.gz"))
        record(step, execute)


if __name__ == "__main__":
    main()
