"""Check menu 3 -> 3 on the target of a disposable, prepared two-node K3s fixture."""

import argparse
import hashlib
from ipaddress import IPv4Address, IPv4Network
import json
import os
from pathlib import Path
import re
import stat
import sys
import time
from uuid import UUID, uuid4

sys.path.insert(0, str(Path(__file__).resolve().parent))
from installer_bootstrap_contract import K3S, NODE_SOCKET, ROOT, cluster_workload, install_keys, k, output, run, selected_state


READY = "SANDBOX_READY"
RUNSC = "io.containerd.runsc.v1"
HOSTNAME = "kubernetes.io/hostname"
OWNER = "goldenhoop.io/bootstrap-id"
NODE_REFUSAL = "请在目标集群中已 Ready 的本机 Linux x86-64 节点上运行向导。"
# Copy this set to the target guest when running outside the checkout.
SOURCES = ("installer_multinode_contract.py", "installer_bootstrap_contract.py",
           "kubernetes_runtime_policy_contract.py")


def kube_json(*args):
    return json.loads(k(*args, "-o", "json"))


def local_cri(*args):
    # inspectp already defaults to JSON. Its positional ID follows all flags.
    arguments = [*args, "-o", "json"] if args[0] == "pods" else args
    return json.loads(output(K3S / "crictl", "--runtime-endpoint=unix://" + NODE_SOCKET,
                             *arguments, timeout=5))


def namespace_uid(name):
    return kube_json("get", "namespace", name)["metadata"]["uid"]


def topology(fixture, local_machine):
    assert namespace_uid("kube-system") == str(UUID(fixture["cluster_uid"])), "fixture cluster UID changed"
    target, peer = fixture["target"], fixture["peer"]
    nodes = kube_json("get", "nodes")["items"]
    assert len(nodes) == 2 and target["name"] != peer["name"], "exactly two fixture nodes required"
    result, machines, labels, addresses = {}, {}, set(), set()
    for role, expected in (("target", target), ("peer", peer)):
        relevant = [n for n in nodes if n["metadata"]["name"] == expected["name"]]
        assert len(relevant) == 1, f"fixture {role} is missing"
        node, = relevant
        meta, status = node["metadata"], node["status"]
        uid = str(UUID(expected["uid"]))
        assert meta["uid"] == uid and not meta.get("deletionTimestamp"), f"fixture {role} identity changed"
        assert any(c["type"] == "Ready" and c["status"] == "True" for c in status["conditions"]), f"fixture {role} not Ready"
        assert meta["labels"]["kubernetes.io/os"] == "linux" and meta["labels"]["kubernetes.io/arch"] == "amd64"
        hostname = meta["labels"][HOSTNAME]
        assert re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9._-]{0,62}", hostname) and hostname not in labels
        labels.add(hostname)
        machine = status["nodeInfo"]["machineID"]
        assert re.fullmatch(r"[0-9a-f]{32}", machine), f"missing machine ID on {role}"
        machines[role] = machine
        address, = [IPv4Address(a["address"]) for a in status["addresses"] if a["type"] == "InternalIP"]
        assert any(address in IPv4Network(prefix) for prefix in ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16"))
        assert address not in addresses, "fixture nodes share an address"
        addresses.add(address)
        result[role] = {"name": meta["name"], "node_uid": uid, "hostname": hostname,
                        "address": str(address), "kubelet_version": status["nodeInfo"]["kubeletVersion"]}
    assert result["target"]["node_uid"] != result["peer"]["node_uid"] and machines["target"] != machines["peer"]
    assert local_machine == machines["target"], "test must run on the prepared target node"
    return result


def peer_witness(expected):
    ns = expected["namespace"]
    assert namespace_uid(ns) == str(UUID(expected["namespace_uid"])), "peer witness namespace changed"
    pod = kube_json("get", "pod", expected["pod"], "-n", ns)
    meta, spec, status = pod["metadata"], pod["spec"], pod["status"]
    assert meta["uid"] == str(UUID(expected["pod_uid"])) and not meta.get("deletionTimestamp"), "peer witness Pod was replaced"
    assert spec["nodeName"] == expected["name"] and status["phase"] == "Running", "peer witness is not running on the peer"
    container, = status["containerStatuses"]
    assert container["ready"] and container["containerID"] and "running" in container["state"], "peer witness not ready"
    marker = k("exec", "-n", ns, expected["pod"], "-c", container["name"], "--", "/bin/cat", "/tmp/gh-peer-nonce")
    digest = hashlib.sha256(marker.encode()).hexdigest()
    assert len(marker) == 32 and re.fullmatch(r"[0-9a-f]{32}", marker) and digest == expected["marker_sha256"]
    return {"pod_uid": meta["uid"], "container_id": container["containerID"],
            "restart_count": container["restartCount"], "marker_sha256": digest}


def installation_surface():
    result = {}
    for kind in ("namespaces", "runtimeclasses", "clusterroles", "clusterrolebindings",
                 "validatingadmissionpolicies", "validatingadmissionpolicybindings"):
        items = kube_json("get", kind)["items"]
        result[kind] = sorted((row["metadata"]["name"], row["metadata"]["uid"]) for row in items)
    result["units"] = sorted(p.name for p in Path("/etc/systemd/system").glob("goldenhoop-*.service"))
    result["installation_paths"] = sorted(p.name for p in ROOT.glob("cluster-*"))
    return result


def launch_wizard(assets, route, *, timeout=1350, archive=None):
    command = ["bash", assets / "goldenhoop-install.sh", "--menu-v4", "--lang", "zh-CN"]
    route = install_keys(route)
    if archive is None:
        command.extend(["--cached-release", assets])
    else:
        route = ["S", archive, *route]
    assert all("\n" not in str(field) and "\r" not in str(field) for field in route)
    return run(*command, data="".join(f"{field}\n" for field in route).encode(), timeout=timeout, check=False)


def assert_wrong_node_refused(assets, route, namespace, launch=launch_wizard):
    before = installation_surface()
    assert not any(name in (namespace, namespace + "-data") for name, _ in before["namespaces"])
    result = launch(assets, route, timeout=120)
    after = installation_surface()
    assert after == before, "the wrong-node request changed the installation surface"
    assert not local_cri("pods", "--namespace", namespace)["items"], "the wrong node admitted a sandbox"
    transcript = result.stderr + result.stdout
    assert result.returncode > 0 and NODE_REFUSAL.encode() in transcript, (
        "the installer did not refuse the peer on the local machine identity check")
    assert "确认执行以上计划".encode() not in transcript, "the wrong node reached installation approval"
    return {"node": route[4], "exit_code": result.returncode, "reason": "not-the-local-node",
            "before_confirmation": True, "installation_surface_unchanged": True}


def placement(target, namespace, installed, pod):
    assert installed["node"] == target["name"] == pod["spec"]["nodeName"], "workload landed off the target node"
    klass = kube_json("get", "runtimeclass", installed["runtime_class"])
    assert klass["handler"] == "runsc-loopback" and klass["scheduling"]["nodeSelector"][HOSTNAME] == target["hostname"], (
        "RuntimeClass does not select the verified target")
    uid = str(UUID(pod["metadata"]["uid"]))
    native = local_cri("pods", "--namespace", namespace)["items"]
    matching = [entry for entry in native if entry["metadata"]["uid"] == uid]
    assert len(matching) == 1, "local CRI does not have exactly one record for the target Pod UID"
    entry, = matching
    assert entry["state"] == READY and re.fullmatch(r"[0-9a-f]{64}", entry["id"])
    detail = local_cri("inspectp", entry["id"])
    status = detail["status"]
    assert (status["id"], status["metadata"]["uid"], status["metadata"]["namespace"], status["state"]) == (
        entry["id"], uid, namespace, READY), "CRI inspect result does not identify the running target Pod"
    assert detail["info"]["runtimeType"] == RUNSC, "the target actually ran a different runtime"
    return {"node": target["name"], "node_uid": target["node_uid"], "hostname_selector": target["hostname"],
            "runtime_class_uid": str(UUID(klass["metadata"]["uid"])), "pod_uid": uid,
            "cri_state": READY, "cri_runtime": RUNSC}


def retire_trial(cluster_uid, namespace, proof):
    # Only the fresh 3 -> 3 installation is retired while the peer is still running.
    assert re.fullmatch(r"gh-multinode-[0-9a-f]{12}-target", namespace)
    assert namespace_uid("kube-system") == cluster_uid, "refusing cleanup in a different cluster"
    state, installed = selected_state(namespace)
    owner_file = json.loads((state / "owner.json").read_bytes())
    identity = owner_file["identity"]
    owner = owner_file["owner"]
    assert re.fullmatch(r"[0-9a-f]{16}", owner) and identity["mode"] == installed["mode"] == "existing"
    assert identity["identity"]["cluster_uid"] == cluster_uid and identity["namespace"] == namespace
    assert installed["installation_id"] == proof["installation"] and installed["namespace_uid"] == proof["namespace_uid"]
    prefix = "goldenhoop-" + owner
    assert installed["service"] == prefix + "-service.service" and installed["runtime_class"] == prefix

    resources = [("namespace", namespace, "/api/v1/namespaces/", proof["namespace_uid"]),
                 ("namespace", namespace + "-data", "/api/v1/namespaces/", None),
                 ("runtimeclass", prefix, "/apis/node.k8s.io/v1/runtimeclasses/", proof["placement"]["runtime_class_uid"])]
    owned = []
    for kind, name, path, expected_uid in resources:
        meta = kube_json("get", kind, name)["metadata"]
        assert meta["annotations"][OWNER] == owner and not meta.get("deletionTimestamp"), "trial ownership changed"
        uid = str(UUID(meta["uid"]))
        assert expected_uid is None or uid == expected_uid, "a trial resource UID changed"
        owned.append((kind, name, path, uid))
    units = [prefix + "-" + role + ".service" for role in ("service", "operator", "node", "postgres", "s3")]
    for unit in units:
        assert Path("/etc/systemd/system", unit).is_file(), "expected trial unit missing"
    for unit in units:
        run("systemctl", "stop", unit, timeout=95)
        assert output("systemctl", "show", "--property=ActiveState", "--value", unit) == "inactive"
    for kind, name, path, uid in owned:
        # The API must reject deletion if another object replaced this UID after the read.
        body = json.dumps({"apiVersion": "v1", "kind": "DeleteOptions", "preconditions": {"uid": uid}})
        run(K3S / "kubectl", "--kubeconfig", K3S / "installation-kubeconfig.json", "--context", "default",
            "--request-timeout=15s", "delete", "--raw", path + name, "-f", "-", data=body.encode())
    deadline = time.monotonic() + 90
    pending = [(kind, name) for kind, name, _, _ in owned]
    while pending:
        pending = [(kind, name) for kind, name in pending if k(
            "get", kind, name, "--ignore-not-found", "--request-timeout=5s", "-o", "name")]
        if pending:
            assert time.monotonic() < deadline, "trial namespace or RuntimeClass remains after deletion"
            time.sleep(1)
    return {"removed_uids": {name: uid for _, name, _, uid in owned}, "inactive_units": units}


def contract(assets, fixture, report, launch=launch_wizard, *, timings=None):
    report["stage"] = "verify_fixture"
    local_machine = Path("/etc/machine-id").read_text().strip()
    nodes = topology(fixture, local_machine)
    target = nodes["target"]
    _, seed = selected_state(fixture["seed_namespace"])
    assert seed["mode"] == "k3s" and seed["node"] == target["name"] and seed["worker_ready"]
    assert seed["cluster"]["cluster_uid"] == fixture["cluster_uid"]
    server = f"https://{target['address']}:6443"
    assert seed["cluster"]["server"] == server and seed["cluster"]["context"] == "default"
    cluster, = kube_json("config", "view", "--minify")["clusters"]
    assert cluster["cluster"]["server"] == server and not cluster["cluster"].get("insecure-skip-tls-verify")
    read_class = kube_json("get", "runtimeclass", seed["runtime_class"])
    assert read_class["handler"] == "runsc-loopback" and Path(NODE_SOCKET).is_socket()
    pre = peer_witness(fixture["peer"])
    report.update(cluster_uid=fixture["cluster_uid"], nodes=nodes, peer_before=pre)

    def route(node, ns):
        return [3, 3, str(K3S / "installation-kubeconfig.json"), "default", node, seed["runtime_class"],
                NODE_SOCKET, 1, "local-path", ns, 1, 0]

    report["stage"] = "refuse_peer"
    prefix = f"gh-multinode-{uuid4().hex[:12]}"
    wrong = prefix + "-wrong"
    report["wrong_target"] = assert_wrong_node_refused(assets, route(nodes["peer"]["name"], wrong), wrong, launch)
    assert peer_witness(fixture["peer"]) == pre, "peer changed during the wrong-node check"
    report["stage"] = "install_and_execute"
    namespace = prefix + "-target"
    selected = route(target["name"], namespace)
    def install(assets, keys):
        exit_code = launch(assets, keys).returncode
        assert exit_code == 0, f"3 -> 3 installer exited {exit_code}"

    install(assets, selected)
    proof = cluster_workload(assets, namespace, selected, invoke_menu=install, timings=timings,
                             observe_placement=lambda installed, pod: (
        placement(target, namespace, installed, pod)))
    assert proof["installation"] != seed["installation_id"] and proof["namespace_uid"] != seed["namespace_uid"]
    assert proof["pod_uid"] == proof["placement"]["pod_uid"] and proof["cri_states"][-1] == "absent"
    report.update(workload=proof, namespace=namespace)
    report["stage"] = "retire_target_trial"
    report["trial_retired"] = retire_trial(fixture["cluster_uid"], namespace, proof)
    report["stage"] = "confirm_peer_after_collection"
    assert topology(fixture, local_machine) == nodes, "fixture node identities changed"
    post = peer_witness(fixture["peer"])
    assert post == pre, "the original peer process did not survive"
    report.update(peer_after=post, stage="complete")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("assets", type=Path)
    parser.add_argument("fixture", type=Path, help="root-private topology descriptor from the isolated fixture owner")
    parser.add_argument("report", type=Path)
    args = parser.parse_args()
    if not (__debug__ and sys.platform == "linux" and os.geteuid() == 0 and os.environ.get("GITHUB_ACTIONS") == "true"
            and os.environ.get("GH_TEST_RUNNER") == "github-hosted"):
        parser.error("the contract requires an owned, GitHub-hosted Linux fixture and enabled assertions")
    fixture = args.fixture
    st = fixture.lstat()
    assert fixture.resolve(strict=True) == fixture.absolute() and stat.S_ISREG(st.st_mode)
    assert st.st_uid == 0 and st.st_mode & 0o077 == 0
    receipt = json.loads((args.assets / "GOLDENHOOP-DISTRIBUTION.json").read_bytes())
    source = os.environ["GITHUB_SHA"]
    assert re.fullmatch(r"[0-9a-f]{40}", source) and receipt["source_commit"] == source
    report = {"source_commit": source, "entry_sha256": hashlib.sha256(
              (args.assets / "goldenhoop-install.sh").read_bytes()).hexdigest(),
              "scope": "guest", "fixture_teardown": "awaiting_owner_receipt", "result": "failed"}
    os.umask(0o077)
    with args.report.open("x", encoding="utf-8") as handle:
        try:
            contract(args.assets, json.loads(fixture.read_bytes()), report)
            report["result"] = "passed"
        finally:
            json.dump(report, handle, indent=2)
            handle.write("\n")


if __name__ == "__main__":
    main()
