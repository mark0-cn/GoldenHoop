"""Verify the public writer's Kata admission fence on a disposable API server."""
import argparse
from datetime import datetime, timedelta, timezone
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from uuid import uuid4

from kubernetes_kata_contract import Cluster, LABEL, NODE_IMAGE, call, run, until


RECEIPT = "goldenhoop.io/control-collection-receipt"
RESERVATION = "goldenhoop.io/pod-reservation"
GUARD = "GoldenHoop control allocation requires its original receipt hold"


def verify(cluster, operator):
    k = cluster.kubectl
    k("create", "-f", "-", stdin=run(str(operator), "crd"))
    k("wait", "--for=condition=Established", "--timeout=30s", "crd/podallocations.goldenhoop.io")
    namespace = cluster.create({"apiVersion": "v1", "kind": "Namespace",
                                "metadata": {"name": "gh-kata-control"}})
    install = uuid4()
    class_ids = {}
    for name, handler in (("gh-gvisor", "runsc-loopback"), ("gh-kata", "kata-qemu-runtime-rs")):
        resource = cluster.create({"apiVersion": "node.k8s.io/v1", "kind": "RuntimeClass",
                                    "metadata": {"name": name}, "handler": handler})
        class_ids[name] = resource["metadata"]["uid"]
    image = "example.invalid/agent@sha256:" + "23" * 32
    guard = "example.invalid/guard@sha256:" + "42" * 32
    scope = cluster.scratch / "scope.json"
    scope.write_text(json.dumps({
        "namespace": namespace["metadata"]["name"],
        "namespaceUid": namespace["metadata"]["uid"],
        "installationId": str(install), "runtimeClasses": class_ids,
        "gvisorLoopback": {"runtimeClass": "gh-gvisor", "guardImage": guard},
        "kataDetached": {"runtimeClass": "gh-kata", "guardImage": guard,
                         "agent": {"image": image, "guestTaskLimit": 96}},
        "agentImage": image,
    }), encoding="utf-8")
    for command in ("control-admission", "control-rbac"):
        k("create", "-f", "-", stdin=run(str(operator), command, "--scope", str(scope)))
    ns = namespace["metadata"]["name"]
    writer = f"system:serviceaccount:{ns}:goldenhoop-control-{install.hex}"
    policy = f"goldenhoop-control-receipt-{install.hex}"

    def request(*args, body=None, impersonate=True):
        actor = ["--as", writer] if impersonate else []
        return call("kubectl", "--kubeconfig", str(cluster.kubeconfig),
                    "--context", f"kind-{cluster.owner}", "--request-timeout=10s",
                    "-n", ns, *actor, *args, stdin=json.dumps(body) if body is not None else None)

    def allocation(*, finalizers=(RESERVATION, RECEIPT), isolation="kata", **changes):
        uid = uuid4()
        kata = isolation == "kata"
        return {
            "apiVersion": "goldenhoop.io/v1alpha1", "kind": "PodAllocation",
            "metadata": {"name": f"ghp-{uid.hex}", "namespace": ns, "finalizers": list(finalizers)},
            "spec": {
                "installationId": str(install), "sandboxId": str(uid), "submissionId": str(uuid4()),
                "generation": 1, "expiresAt": (datetime.now(timezone.utc) + timedelta(minutes=3)).isoformat(),
                "isolation": isolation, "activate": True, "confirmNativeExit": True, "supervisedAgent": True,
                "runtimeClass": f"gh-{isolation}", "runtimeClassUid": class_ids[f"gh-{isolation}"],
                "loopbackGuardImage": guard, "image": image, "cpuMillis": 250, "memoryMib": 128,
                **({"guestTaskLimit": 96} if kata else {"hostTaskLimit": 96}), **changes,
            },
        }

    def rejected(body, impersonate=True):
        result = request("create", "--dry-run=server", "-f", "-", body=body, impersonate=impersonate)
        return result.returncode != 0 and policy in result.stderr and GUARD in result.stderr

    # Prove that the exact policy has reached the API server before creating anything.
    until(lambda: rejected(allocation(finalizers=(RESERVATION,))), 30, "receipt admission was not active")
    for overrides in (
        {"guestTaskLimit": 128}, {"hostTaskLimit": 96}, {"runtimeClassUid": str(uuid4())},
        {"image": "example.invalid/other@sha256:" + "82" * 32}, {"confirmNativeExit": False},
        {"supervisedAgent": False},
    ):
        assert rejected(allocation(**overrides)), overrides
    assert rejected(allocation(), impersonate=False)
    correct = allocation()
    created = request("create", "-f", "-", "-o", "json", body=correct)
    assert created.returncode == 0, created.stderr
    original = json.loads(created.stdout)
    assert original["spec"] == correct["spec"] and original["metadata"]["uid"]
    name = original["metadata"]["name"]
    read = request("get", "podallocation", name, "-o", "json")
    assert read.returncode == 0 and json.loads(read.stdout)["metadata"]["uid"] == original["metadata"]["uid"]
    cleared = request("patch", "podallocation", name, "--dry-run=server", "--type=merge",
                      "-p", json.dumps({"metadata": {"finalizers": [RESERVATION]}}))
    assert cleared.returncode and policy in cleared.stderr and "only after original collection" in cleared.stderr
    gvisor = request("create", "--dry-run=server", "-f", "-", body=allocation(isolation="gvisor"))
    assert gvisor.returncode == 0, gvisor.stderr
    assert not json.loads(k("-n", ns, "get", "pods", "-o", "json"))["items"]
    return {"originalKataAllocationUid": original["metadata"]["uid"], "refusedChangedKataPolicy": True,
            "refusedUnregisteredWriter": True, "refusedEarlyReceiptRelease": True,
            "gvisorStillAdmitted": True, "noPodsCreated": True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kind", required=True, type=Path)
    parser.add_argument("--operator", required=True, type=Path)
    parser.add_argument("--work-dir", required=True, type=Path)
    args = parser.parse_args()
    workspace = args.work_dir.resolve(strict=True)
    with TemporaryDirectory(prefix="gh-kata-control-", dir=workspace) as name:
        scratch = Path(name).resolve(strict=True)
        assert scratch.parent == workspace
        cluster = Cluster(args.kind.resolve(strict=True), scratch)
        try:
            cluster.network_id = run("docker", "network", "create", "--label",
                                     f"{LABEL}={cluster.owner}", cluster.owner)
            assert cluster.owner not in cluster.kind_call("get", "clusters").splitlines()
            cluster.cluster_started = True
            cluster.kind_call("create", "cluster", "--name", cluster.owner, "--image", NODE_IMAGE,
                              "--kubeconfig", str(cluster.kubeconfig), "--wait", "100s", "--retain", timeout=220)
            result = verify(cluster, args.operator.resolve(strict=True))
        finally:
            cleanup = cluster.close()
    assert not scratch.exists()
    print(json.dumps({**result, "fixtureCleanup": cleanup, "scratchAbsent": True}))


if __name__ == "__main__":
    main()
