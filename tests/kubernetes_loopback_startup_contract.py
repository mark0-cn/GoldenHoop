#!/usr/bin/env python3
"""Run a GoldenHoop init container and a first-process probe in disposable kind."""

import argparse
import json
from pathlib import Path
from urllib.parse import urlsplit
from uuid import uuid4

from kubernetes_runtime_policy_contract import DIAL, pod, run


FIRST_PROCESS = r"""
import errno, json, socket, sys
try:
    with socket.create_connection((sys.argv[1], 8080), timeout=2):
        raise RuntimeError("the first workload process reached the peer")
except OSError as error:
    assert error.errno in (errno.ENETUNREACH, errno.EHOSTUNREACH), error
    failure = error.errno
with open("/proc/net/dev", encoding="ascii") as devices:
    interfaces = [row.split(":", 1)[0].strip() for row in devices.read().splitlines()[2:]]
assert interfaces == ["lo"], interfaces
with socket.socket() as local:
    local.bind(("127.0.0.1", 0))
    local.listen(1)
    local.settimeout(2)
    with socket.create_connection(local.getsockname(), timeout=2) as client:
        client.sendall(b"local")
        server, _ = local.accept()
        with server:
            assert server.makefile("rb").read(5) == b"local"
print(json.dumps({"first_dial_errno": failure, "interfaces": interfaces, "loopback": "passed"}))
"""


def verify(args):
    def kube(*cmd, stdin=None):
        return run(
            "kubectl", "--kubeconfig", str(args.kubeconfig), "--context",
            args.context, "--request-timeout=45s", *cmd, stdin=stdin,
        )

    def create(document):
        return json.loads(kube("create", "-f", "-", "-o", "json", stdin=json.dumps(document)))

    def read_probe(name):
        return json.loads(kube("-n", namespace, "get", "pod", name, "-o", "json"))

    def await_phase(name, phase):
        kube("-n", namespace, "wait", f"--for=jsonpath={{.status.phase}}={phase}",
             "--timeout=40s", f"pod/{name}")
        return read_probe(name)

    def sandbox_pods():
        return json.loads(run(
            "docker", "exec", node, "crictl", "pods", "--namespace", namespace, "-o", "json",
        ))["items"]

    def observe_cri(object_uid, runtime, containers):
        (row,) = [row for row in sandbox_pods() if row["metadata"]["uid"] == object_uid]
        sandbox_id = row["id"]
        observed = json.loads(run("docker", "exec", node, "crictl", "inspectp", sandbox_id))
        assert observed["info"]["runtimeType"] == runtime
        records = json.loads(run(
            "docker", "exec", node, "crictl", "ps", "-a", "--pod", sandbox_id, "-o", "json",
        ))["containers"]
        names = {record["metadata"]["name"] for record in records}
        assert names == set(containers) and len(records) == len(names), names
        return {"runtime_type": runtime, "containers": sorted(names)}

    if not args.context.startswith("kind-gh-m5-res-loop-"):
        raise ValueError("expected a disposable gh-m5-res-loop-* kind fixture")
    cluster = args.context.removeprefix("kind-")
    node = f"{cluster}-control-plane"
    assert kube("config", "get-contexts", "-o", "name") == args.context
    endpoint = kube("config", "view", "--minify", "-o", "jsonpath={.clusters[0].cluster.server}")
    assert urlsplit(endpoint).hostname == "127.0.0.1"
    labels = json.loads(run("docker", "inspect", "--format", "{{json .Config.Labels}}", node))
    assert labels["io.x-k8s.kind.cluster"] == cluster
    identity = kube("get", "ns", "kube-system", "-o", "jsonpath={.metadata.uid}")
    assert identity and identity == run(
        "docker", "exec", node, "kubectl", "--kubeconfig", "/etc/kubernetes/admin.conf",
        "get", "ns", "kube-system", "-o", "jsonpath={.metadata.uid}",
    )
    guard = json.loads(args.guard_json.read_bytes())
    guard_name = guard["name"]
    assert guard_name == "goldenhoop-runtime-guard"
    assert "@sha256:" in guard["image"]
    runtime_class = json.loads(kube("get", "runtimeclass", args.runtime_class, "-o", "json"))
    assert runtime_class["handler"] == "runsc-loopback"
    nonce = uuid4().hex
    namespace, connected_class = f"gh-start-{nonce[:12]}", f"gh-connected-{nonce[:12]}"
    create({
        "kind": "Namespace",
        "apiVersion": "v1",
        "metadata": {
            "name": namespace,
            "labels": {"pod-security.kubernetes.io/enforce": "restricted"},
        },
    })
    create({
        "kind": "RuntimeClass",
        "apiVersion": "node.k8s.io/v1",
        "metadata": {"name": connected_class},
        "handler": "runsc",
    })
    peer = pod(namespace, args.image, nonce, connected_class)
    peer["metadata"]["name"] = "peer"
    create(peer)
    kube("-n", namespace, "wait", "--for=condition=Ready", "--timeout=40s", "pod/peer")
    peer_ip = read_probe("peer")["status"]["podIP"]
    assert kube("-n", namespace, "exec", "peer", "--", "python3", "-c",
                DIAL, peer_ip, nonce) == "connected"
    assert not json.loads(kube("-n", namespace, "get", "networkpolicies", "-o", "json"))["items"]

    def workload(name, runtime, command, init):
        document = pod(namespace, args.image, nonce, runtime)
        document["metadata"]["name"] = name
        container = document["spec"]["containers"][0]
        container.pop("readinessProbe")
        container["command"] = ["python3", "-c", *command]
        if init:
            document["spec"]["initContainers"] = [guard]
        return create(document)["metadata"]["uid"]

    def guarded_outcome(name, runtime, exit_code, cri, expectation):
        uid = workload(name, runtime, [FIRST_PROCESS, peer_ip], True)
        observed = await_phase(name, expectation)
        assert observed["metadata"]["uid"] == uid
        assert observed["spec"]["initContainers"] == [guard]
        status = observed["status"]
        (init,) = status["initContainerStatuses"]
        assert init["name"] == guard_name
        terminated = init["state"]["terminated"]
        assert terminated["exitCode"] == exit_code
        state = {"pod_uid": uid, "init_exit": exit_code, "workload_started": False}
        if exit_code == 0:
            (application,) = status["containerStatuses"]
            task = application["state"]["terminated"]
            assert terminated["finishedAt"] <= task["startedAt"]
            assert task["exitCode"] == 0
            state["workload_started"] = True
            state["workload_exit"] = task["exitCode"]
            state["workload"] = json.loads(
                kube("-n", namespace, "logs", name, "-c", "probe")
            )
            state["cri"] = observe_cri(uid, cri, [guard_name, "probe"])
        else:
            assert all(not status.get("containerID") for status in status.get("containerStatuses", []))
            state["cri"] = observe_cri(uid, cri, [guard_name])
        return state

    connected_uid = workload("connected", connected_class, [DIAL, peer_ip, nonce], False)
    assert await_phase("connected", "Succeeded")["metadata"]["uid"] == connected_uid
    assert kube("-n", namespace, "logs", "connected", "-c", "probe") == "connected"
    connected = observe_cri(connected_uid, "io.containerd.runsc.v1", ["probe"])
    loopback = guarded_outcome("isolated", args.runtime_class, 0, "io.containerd.runsc.v1", "Succeeded")
    miswired = guarded_outcome("wrong-network", connected_class, 42, "io.containerd.runsc.v1", "Failed")
    non_gvisor = guarded_outcome("wrong-runtime", None, 41, "io.containerd.runc.v2", "Failed")
    assert not json.loads(kube("-n", namespace, "get", "networkpolicies", "-o", "json"))["items"]
    return {
        "result": "passed",
        "kubernetes": json.loads(kube("version", "-o", "json"))["serverVersion"]["gitVersion"],
        "node": node,
        "runtime_class_uid": runtime_class["metadata"]["uid"],
        "guard_image": guard["image"],
        "network_policy_count": 0,
        "connected_gvisor_reached_peer": connected,
        "isolated": loopback,
        "connected_gvisor_guard_failed_before_workload": miswired,
        "non_gvisor_guard_failed_before_workload": non_gvisor,
    }


def main():
    if not __debug__:
        raise RuntimeError("fixture assertions must be enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kubeconfig", type=Path, required=True)
    parser.add_argument("--context", required=True)
    parser.add_argument("--guard-json", type=Path, required=True,
                        help="init container JSON read back from the real reservation")
    parser.add_argument("--runtime-class", required=True)
    parser.add_argument("--image", required=True, help="preloaded trusted fixture with Python 3")
    print(json.dumps(verify(parser.parse_args()), indent=2))


if __name__ == "__main__":
    main()
