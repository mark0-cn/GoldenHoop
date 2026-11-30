#!/usr/bin/env python3
"""Exercise real runsc Pod execution and CNI policy in a disposable kind cluster."""

import argparse
import json
from pathlib import Path
import subprocess
import tempfile
import time
from urllib.parse import urlsplit
from uuid import uuid4


SERVER = r"""
import socketserver, sys
class Server(socketserver.TCPServer):
    allow_reuse_address = True
class Handler(socketserver.BaseRequestHandler):
    def handle(self):
        self.request.sendall(sys.argv[1].encode("ascii") + b"\n")
with Server(("0.0.0.0", 8080), Handler) as server:
    server.serve_forever()
"""

DIAL = r"""
import errno, socket, sys
try:
    connection = socket.create_connection((sys.argv[1], 8080), timeout=2)
except TimeoutError:
    print("blocked")
except OSError as error:
    if error.errno not in (errno.ECONNREFUSED, errno.EHOSTUNREACH, errno.ENETUNREACH,
                          errno.EACCES, errno.EPERM):
        raise
    print("blocked")
else:
    with connection, connection.makefile("rb") as stream:
        assert stream.readline() == sys.argv[2].encode("ascii") + b"\n"
    print("connected")
"""


def run(*args, stdin=None):
    result = subprocess.run(
        args, input=stdin, encoding="utf-8", capture_output=True, timeout=55, check=False
    )
    if result.returncode:
        raise RuntimeError(f"{args[0]} exited {result.returncode}: {result.stderr.strip()}")
    return result.stdout.strip()


def pod(namespace, image, marker, runtime_class=None):
    spec = {
        "restartPolicy": "Never",
        "automountServiceAccountToken": False,
        "enableServiceLinks": False,
        "securityContext": {
            "runAsNonRoot": True,
            "runAsUser": 65532,
            "runAsGroup": 65532,
            "seccompProfile": {"type": "RuntimeDefault"},
        },
        "containers": [{
            "name": "probe",
            "image": image,
            "imagePullPolicy": "Never",
            "command": ["python3", "-u", "-c", SERVER, marker],
            "readinessProbe": {"tcpSocket": {"port": 8080}, "periodSeconds": 1},
            "securityContext": {
                "allowPrivilegeEscalation": False,
                "readOnlyRootFilesystem": True,
                "capabilities": {"drop": ["ALL"]},
            },
            "resources": {
                "requests": {"cpu": "100m", "memory": "64Mi"},
                "limits": {"cpu": "500m", "memory": "128Mi"},
            },
        }],
    }
    if runtime_class:
        spec["runtimeClassName"] = runtime_class
    return {
        "apiVersion": "v1",
        "kind": "Pod",
        "metadata": {"namespace": namespace, "name": "probe"},
        "spec": spec,
    }


def verify(args):
    def k(*cmd, stdin=None):
        return run(
            "kubectl", "--kubeconfig", str(args.kubeconfig), "--context",
            args.context, "--request-timeout=45s", *cmd, stdin=stdin
        )

    def create(document):
        return json.loads(k("create", "-f", "-", "-o", "json", stdin=json.dumps(document)))

    def namespace(name):
        return create({
            "kind": "Namespace",
            "apiVersion": "v1",
            "metadata": {
                "name": name,
                "labels": {"pod-security.kubernetes.io/enforce": "restricted"},
            },
        })["metadata"]["uid"]

    def wait_for_probe(ns):
        k("-n", ns, "wait", "--for=condition=Ready", "--timeout=40s", "pod/probe")
        return json.loads(k("-n", ns, "get", "pod", "probe", "-o", "json"))

    def dial(ns, address, marker):
        return k("-n", ns, "exec", "probe", "--", "python3", "-c", DIAL, address, marker)

    if not args.context.startswith("kind-gh-m5-res-"):
        raise ValueError("expected a dedicated gh-m5-res-* kind test cluster")
    cluster = args.context.removeprefix("kind-")
    node = f"{cluster}-control-plane"
    assert k("config", "get-contexts", "-o", "name") == args.context
    server = k("config", "view", "--minify", "-o", "jsonpath={.clusters[0].cluster.server}")
    assert urlsplit(server).hostname == "127.0.0.1"
    node_labels = json.loads(run("docker", "inspect", "--format", "{{json .Config.Labels}}", node))
    assert node_labels["io.x-k8s.kind.cluster"] == cluster
    cluster_uid = k("get", "ns", "kube-system", "-o", "jsonpath={.metadata.uid}")
    assert cluster_uid and cluster_uid == run(
        "docker", "exec", node, "kubectl", "--kubeconfig", "/etc/kubernetes/admin.conf",
        "get", "ns", "kube-system", "-o", "jsonpath={.metadata.uid}",
    )

    nonce = uuid4().hex
    subject, peer = f"gh-net-{nonce[:12]}", f"gh-peer-{nonce[:12]}"
    class_name = f"gh-probe-{nonce[:12]}"
    class_uid = create({
        "apiVersion": "node.k8s.io/v1",
        "kind": "RuntimeClass",
        "metadata": {"name": class_name},
        "handler": "runsc",
    })["metadata"]["uid"]
    namespace_uid = namespace(subject)
    namespace(peer)
    probe_object = create(pod(subject, args.image, nonce, class_name))
    peer_object = create(pod(peer, args.image, nonce[::-1]))
    probe, observer = wait_for_probe(subject), wait_for_probe(peer)
    probe_uid = probe["metadata"]["uid"]
    assert probe_uid == probe_object["metadata"]["uid"]
    assert observer["metadata"]["uid"] == peer_object["metadata"]["uid"]
    assert probe["spec"]["runtimeClassName"] == class_name
    assert probe["spec"]["nodeName"] == node
    probe_ip, peer_ip = probe["status"]["podIP"], observer["status"]["podIP"]
    assert probe_ip != peer_ip
    cri_items = json.loads(
        run("docker", "exec", node, "crictl", "pods", "--namespace", subject, "-o", "json")
    )["items"]
    (sandbox,) = [item for item in cri_items if item["metadata"]["uid"] == probe_uid]
    sandbox_status = json.loads(run("docker", "exec", node, "crictl", "inspectp", sandbox["id"]))
    assert sandbox_status["status"]["state"] == "SANDBOX_READY"
    assert sandbox_status["info"]["runtimeType"] == "io.containerd.runsc.v1"

    def endpoints():
        return [dial(subject, peer_ip, nonce[::-1]), dial(peer, probe_ip, nonce)]

    assert endpoints() == ["connected", "connected"]
    with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", delete=False) as scope:
        scope_path = Path(scope.name)
        json.dump({
            "namespace": subject,
            "namespaceUid": namespace_uid,
            "installationId": str(uuid4()),
            "runtimeClasses": {class_name: class_uid},
        }, scope)
    try:
        policy = create(json.loads(run(str(args.operator), "network-policy", "--scope", str(scope_path))))
    finally:
        scope_path.unlink()
    timer = time.monotonic()
    while endpoints() != ["blocked", "blocked"]:
        if time.monotonic() - timer > 20:
            raise RuntimeError("network policy did not converge on both directions")
        time.sleep(0.2)
    for _ in range(2):
        assert endpoints() == ["blocked", "blocked"]
    assert dial(subject, "127.0.0.1", nonce) == "connected"
    assert dial(peer, "127.0.0.1", nonce[::-1]) == "connected"
    for ns, original in [(subject, probe), (peer, observer)]:
        current = json.loads(k("-n", ns, "get", "pod", "probe", "-o", "json"))
        assert current["metadata"]["uid"] == original["metadata"]["uid"]
        assert current["status"]["containerStatuses"][0]["containerID"] == (
            original["status"]["containerStatuses"][0]["containerID"]
        )
    return {
        "result": "passed",
        "kubernetes": json.loads(k("version", "-o", "json"))["serverVersion"]["gitVersion"],
        "node": node,
        "runtime_class": class_name,
        "pod_uid": probe_uid,
        "pod_image_id": probe["status"]["containerStatuses"][0]["imageID"],
        "cri_runtime_type": sandbox_status["info"]["runtimeType"],
        "policy_uid": policy["metadata"]["uid"],
        "bidirectional_pod_tcp_before": ["connected", "connected"],
        "bidirectional_pod_tcp_after_convergence": ["blocked", "blocked"],
        "both_local_listeners_and_original_container_uids_after": True,
    }


def main():
    if not __debug__:
        raise RuntimeError("fixture assertions must be enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kubeconfig", type=Path, required=True)
    parser.add_argument("--context", required=True)
    parser.add_argument("--operator", type=Path, required=True)
    parser.add_argument("--image", required=True, help="preloaded trusted fixture image with Python 3")
    args = parser.parse_args()
    print(json.dumps(verify(args), indent=2))


if __name__ == "__main__":
    main()
