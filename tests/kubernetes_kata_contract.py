#!/usr/bin/env python3
"""Check the original QEMU/KVM epoch and its exit on a fresh, owned kind node."""

import argparse
from contextlib import nullcontext
from datetime import datetime, timedelta, timezone
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import subprocess
import tempfile
import time
import tomllib
from uuid import uuid4

from kubernetes_kata_network import CNI_DIR, SUBNET, install_dummy, net_pod, new_markers, verify_boundary
from kubernetes_kata_route import verify_routed_lifecycle
from kubernetes_kata_startup import (
    GUARD, POD_MEMORY_OVERHEAD_MIB, VM_MEMORY_OVERHEAD_MIB, guard_pod, import_agent, import_guard,
    wait_for_reservation_admission,
)


NODE_IMAGE = "kindest/node:v1.36.4@sha256:099e049362a1526b2db71494e1947aae99bd16290d7c895f2b7ea312e3cbfaed"
HANDLER = "kata-qemu-runtime-rs"
SHIM = "/opt/kata/runtime-rs/bin/containerd-shim-kata-v2"
KATA_CONFIG = "/opt/kata/share/defaults/kata-containers/runtime-rs/configuration-qemu-runtime-rs.toml"
NAMESPACE = "goldenhoop-kata-contract"
RUNTIME_CLASS = "goldenhoop-kata-contract"
SCOPE = "/run/goldenhoop-kata-contract-scope.json"
OBSERVER = "/usr/local/bin/goldenhoop-kube-node-route"
LABEL = "goldenhoop.check"
SHM = "/dev/shm"
SHM_SOURCE = "goldenhoop-kata-fixture-shm"


def call(*cmd, stdin=None, env=None, timeout=60):
    return subprocess.run(
        cmd, input=stdin, env=env, text=True, encoding="utf-8",
        capture_output=True, timeout=timeout, check=False,
    )


def run(*cmd, **kwargs):
    result = call(*cmd, **kwargs)
    if result.returncode:
        raise RuntimeError(f"{cmd[0]} exited {result.returncode}: {result.stderr.strip()}")
    return result.stdout.strip()


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def until(predicate, timeout, issue):
    deadline = time.monotonic() + timeout
    while not predicate():
        if time.monotonic() >= deadline:
            raise RuntimeError(issue)
        time.sleep(1)


class Cluster:
    def __init__(self, kind, scratch):
        self.kind = kind
        self.scratch = scratch
        self.owner = f"gh-kata-{uuid4().hex[:16]}"
        self.node_name = f"{self.owner}-control-plane"
        self.kubeconfig = scratch / "kubeconfig"
        self.env = {
            **os.environ, "KIND_EXPERIMENTAL_PROVIDER": "docker",
            "KIND_EXPERIMENTAL_DOCKER_NETWORK": self.owner,
        }
        self.network_id = None
        self.cluster_started = False

    def kind_call(self, *args, **kwargs):
        return run(str(self.kind), *args, env=self.env, **kwargs)

    def kubectl(self, *args, **kwargs):
        return run(
            "kubectl", "--kubeconfig", str(self.kubeconfig), "--context", f"kind-{self.owner}",
            "--request-timeout=60s", *args, **kwargs,
        )

    def node(self, *args, **kwargs):
        return run("docker", "exec", "-i", self.node_name, *args, **kwargs)

    def create(self, data):
        return json.loads(self.kubectl("create", "-f", "-", "-o", "json", stdin=json.dumps(data)))

    def start(self, install):
        self.network_id = run("docker", "network", "create", "--label", f"{LABEL}={self.owner}", self.owner)
        config = self.scratch / "kind.json"
        config.write_text(json.dumps({
            "kind": "Cluster",
            "apiVersion": "kind.x-k8s.io/v1alpha4",
            "nodes": [{
                "role": "control-plane",
                "extraMounts": [{"hostPath": str(install), "containerPath": "/opt/kata", "readOnly": True}],
            }],
        }), encoding="utf-8")
        assert self.owner not in self.kind_call("get", "clusters").splitlines()
        self.cluster_started = True
        self.kind_call(
            "create", "cluster", "--name", self.owner, "--image", NODE_IMAGE,
            "--config", str(config), "--kubeconfig", str(self.kubeconfig), "--wait", "160s",
            "--retain", timeout=320,
        )
        assert self.owned_nodes() == [self.node_name]
        self.node("test", "-c", "/dev/kvm")
        self.node("test", "-c", "/dev/vhost-vsock")

    def owned_nodes(self):
        reported = self.kind_call("get", "nodes", "--name", self.owner).splitlines()
        for name in reported:
            cluster_label = run(
                "docker", "inspect", "--format", '{{index .Config.Labels "io.x-k8s.kind.cluster"}}', name,
            )
            if name != self.node_name or cluster_label != self.owner:
                raise RuntimeError("unexpected cluster container identity")
        return reported

    def diagnostics(self):
        if not self.kubeconfig.is_file() or self.node_name not in run(
            "docker", "ps", "--filter", f"label=io.x-k8s.kind.cluster={self.owner}",
            "--format", "{{.Names}}",
        ).splitlines():
            return
        for cmd in (
            ["kubectl", "--kubeconfig", str(self.kubeconfig), "get", "events", "-n", NAMESPACE],
            ["docker", "exec", self.node_name, "journalctl", "-u", "containerd", "-n", "200", "--no-pager"],
            ["docker", "exec", self.node_name, "journalctl", "-t", "kata-runtime", "-n", "240", "--no-pager"],
        ):
            r = call(*cmd)
            print(r.stdout[-36000:], r.stderr[-2000:], flush=True)

    def close(self):
        volumes = []
        if self.cluster_started:
            for name in self.owned_nodes():
                mounts = json.loads(run("docker", "inspect", "--format", "{{json .Mounts}}", name))
                volumes.extend(m["Name"] for m in mounts if m["Type"] == "volume" and m["Destination"] == "/var")
            self.kind_call("delete", "cluster", "--name", self.owner, "--kubeconfig", str(self.kubeconfig), timeout=75)
            assert not run("docker", "ps", "-aq", "--filter", f"label=io.x-k8s.kind.cluster={self.owner}")
        for volume in volumes:
            assert re.fullmatch("[0-9a-f]{64}", volume), "only anonymous node volumes can be collected"
            if volume in run("docker", "volume", "ls", "-q").splitlines():
                assert not run("docker", "ps", "-aq", "--filter", f"volume={volume}")
                run("docker", "volume", "rm", volume)
            assert volume not in run("docker", "volume", "ls", "-q").splitlines()
        if self.network_id:
            (net,) = json.loads(run("docker", "network", "inspect", self.network_id))
            assert net["Name"] == self.owner and net["Labels"][LABEL] == self.owner and not net["Containers"]
            run("docker", "network", "rm", self.network_id)
            assert self.owner not in run("docker", "network", "ls", "--format", "{{.Name}}").splitlines()
        return {"cluster": self.owner, "nodeAbsent": True, "networkAbsent": True, "nodeVolumesAbsent": True}


def fixture_config(path):
    # Kata forwards QEMU kernel boot logs when hypervisor debug is enabled.
    # Leave the guest debug shell disabled. The bounded connection budget
    # allows for slow guest startup under nested virtualization.
    changes = {
        "hypervisor.qemu": {"enable_debug": "true", "overhead_memory": str(VM_MEMORY_OVERHEAD_MIB)},
        "agent.kata": {"reconnect_timeout_ms": "30000"},
        "runtime": {"enable_debug": "true", "log_level": '"debug"', "internetworking_model": '"none"'},
    }
    text = path.read_text(encoding="utf-8")
    output = []
    section = ""
    for line in text.splitlines():
        header = re.fullmatch(r"\[([a-z0-9_.-]+)\]", line.strip())
        if header:
            section = header.group(1)
            output.append(line)
            output.extend(f"{key} = {value}" for key, value in changes.get(section, {}).items())
            continue
        key = re.match(r"^\s*([a-z0-9_]+)\s*=", line)
        if not key or key.group(1) not in changes.get(section, {}):
            output.append(line)
    amended = "\n".join(output) + "\n"
    config = tomllib.loads(amended)
    assert config["hypervisor"]["qemu"]["enable_debug"] is True
    assert config["hypervisor"]["qemu"]["overhead_memory"] == VM_MEMORY_OVERHEAD_MIB
    assert config["agent"]["kata"]["reconnect_timeout_ms"] == 30000
    assert not config["agent"]["kata"].get("debug_console_enabled", False)
    assert config["runtime"]["enable_debug"] is True and config["runtime"]["log_level"] == "debug"
    assert config["runtime"]["internetworking_model"] == "none"
    path.write_text(amended, encoding="utf-8")
    return config["hypervisor"]["qemu"]["path"], config["hypervisor"]["qemu"]["image"]


def prepare_archive(archive, scratch):
    run("tar", "--zstd", "--no-same-owner", "-xf", str(archive), "-C", str(scratch), timeout=180)
    installation = (scratch / "opt/kata").resolve(strict=True)

    def local(node_path):
        return installation / PurePosixPath(node_path).relative_to("/opt/kata")

    config_path = local(KATA_CONFIG).resolve(strict=True)
    assert config_path.is_relative_to(installation) and config_path.is_file()
    qemu, guest_image = fixture_config(config_path)
    for executable in (qemu, SHIM):
        path = local(executable).resolve(strict=True)
        assert path.is_relative_to(installation) and path.is_file()
        run("sudo", "-n", "chown", "0:0", str(path))
        run("sudo", "-n", "chmod", "0755", str(path))
    path = local(guest_image).resolve(strict=True)
    assert path.is_relative_to(installation) and path.is_file()
    run("sudo", "-n", "chown", "0:0", str(path))
    run("sudo", "-n", "chmod", "0644", str(path))
    return installation, qemu, guest_image


def configure_runtime(cluster, base, kata, detached=True):
    version = tomllib.loads(base)["version"]
    plugin = {2: "io.containerd.grpc.v1.cri", 3: "io.containerd.cri.v1.runtime"}[version]
    table = f'[plugins."{plugin}".containerd.runtimes."{HANDLER}"'
    if kata:
        cni = f'cni_conf_dir = "{CNI_DIR}"\ncni_max_conf_num = 1\n' if detached else ""
        settings = (
            f'{table}]\nruntime_type = "io.containerd.{HANDLER}.v2"\n'
            f'runtime_path = "{SHIM}"\nprivileged_without_host_devices = true\n'
            f'{cni}'
            f'{table}.options]\nConfigPath = "{KATA_CONFIG}"\n'
        )
    else:
        # Only the inert fixture Pod is admitted under this deliberately wrong mapping.
        settings = (
            f'{table}]\nruntime_type = "io.containerd.runc.v2"\n'
            f'{table}.options]\nSystemdCgroup = true\n'
        )
    cluster.node("sh", "-ec", "cat > /etc/containerd/config.toml", stdin=f"{base}\n\n{settings}")
    cluster.node("systemctl", "restart", "containerd")
    cluster.node("crictl", "info")


def start_node_system_bus(cluster):
    # The pinned kind image runs systemd but does not ship a system bus.
    # Kata's systemd cgroup manager requires the owned node's real bus.
    cluster.node("sh", "-ec", """
        export DEBIAN_FRONTEND=noninteractive
        apt-get -qq -o Acquire::Retries=1 -o Acquire::http::Timeout=15 update
        apt-get -qq -y -o Acquire::Retries=1 -o Acquire::http::Timeout=15 --no-install-recommends install dbus
        systemctl start dbus.socket dbus.service
        apt-get clean
        test -S /run/dbus/system_bus_socket
    """, timeout=120)
    return cluster.node(
        "busctl", "--system", "get-property", "org.freedesktop.systemd1",
        "/org/freedesktop/systemd1", "org.freedesktop.systemd1.Manager", "Version",
    )


def guest_memory_backing(cluster):
    def backing():
        device = cluster.node("mountpoint", "-d", SHM)
        mounts = cluster.node(
            "findmnt", "-rn", "-T", SHM, "-o", "MAJ:MIN,ID,SOURCE,TARGET,FSTYPE,PROPAGATION",
        ).splitlines()
        ((_, identifier, source, target, filesystem, propagation),) = [
            fields for line in mounts if (fields := line.split()) and fields[0] == device
        ]
        assert (target, filesystem) == (SHM, "tmpfs"), (target, filesystem)
        fragment, blocks = map(int, cluster.node("stat", "-f", "-c", "%S %b", SHM).split())
        return identifier, source, fragment * blocks, propagation

    # The pinned Kata QEMU virtio-fs path hardcodes /dev/shm for the
    # shareable guest RAM file. Shadow only the owned node's private tmpfs.
    ipc = run("docker", "inspect", "--format", "{{.HostConfig.IpcMode}}", cluster.node_name)
    assert ipc in ("private", "shareable"), ipc
    original = backing()
    assert original[1] != SHM_SOURCE
    if original[3] != "private":
        # kind's entrypoint makes its mounts recursively shared. Isolate
        # this one mount inside the disposable node before stacking a tmpfs.
        cluster.node("mount", "--make-private", SHM)
    owned = backing()
    assert owned[:3] == original[:3] and owned[3] == "private", owned
    cluster.node(
        "mount", "-t", "tmpfs", "-o", "size=3G,nosuid,nodev,noexec,mode=1777",
        SHM_SOURCE, SHM,
    )
    fixture = backing()
    assert (
        fixture[0] != owned[0] and fixture[1] == SHM_SOURCE
        and fixture[2] >= 3 * 2**30 and fixture[3] == "private"
    ), fixture

    def restore():
        assert backing() == fixture
        cluster.node("umount", "--", SHM)
        assert backing() == owned

    return original[2], fixture[2], original[3], restore


def probe_pod(name, image):
    return {
        "apiVersion": "v1", "kind": "Pod", "metadata": {"name": name, "namespace": NAMESPACE},
        "spec": {
            "runtimeClassName": RUNTIME_CLASS, "restartPolicy": "Never",
            "automountServiceAccountToken": False, "enableServiceLinks": False,
            "securityContext": {
                "runAsNonRoot": True, "runAsUser": 65532, "runAsGroup": 65532,
                "seccompProfile": {"type": "RuntimeDefault"},
            },
            "containers": [{
                "name": "workload", "image": image, "imagePullPolicy": "Never",
                "securityContext": {
                    "readOnlyRootFilesystem": True, "allowPrivilegeEscalation": False,
                    "capabilities": {"drop": ["ALL"]},
                },
                "resources": {"requests": {"cpu": "100m", "memory": "64Mi"}},
            }],
        },
    }


def verify_guarded_reservation(cluster, operator, scope, guard_image, bundle=None):
    """Use the production controller identity and the real Kubernetes admission API."""
    k = cluster.kubectl
    namespace = "goldenhoop-kata-reservations"
    local_namespace = cluster.create({
        "apiVersion": "v1", "kind": "Namespace",
        "metadata": {"name": namespace, "labels": {"pod-security.kubernetes.io/enforce": "restricted"}},
    })
    installation = scope["installationId"].replace("-", "")
    actor = f"goldenhoop-reservations-{installation}"
    scope_path = cluster.scratch / "reservation-scope.json"
    credential_path = cluster.scratch / "reservation-kubeconfig.json"
    gvisor = cluster.create({
        "apiVersion": "node.k8s.io/v1", "kind": "RuntimeClass",
        "metadata": {"name": "goldenhoop-kata-unused-gvisor"}, "handler": "runsc-loopback",
    })["metadata"]
    scope = {
        **scope, "namespace": namespace, "namespaceUid": local_namespace["metadata"]["uid"],
        "runtimeClasses": {**scope["runtimeClasses"], gvisor["name"]: gvisor["uid"]},
        "kataDetached": {"runtimeClass": RUNTIME_CLASS, "guardImage": guard_image},
        # This makes the actual Operator's Pod patch permission available for
        # the negative test. Only the Kata reservation will be created.
        "gvisorLoopback": {"runtimeClass": gvisor["name"], "guardImage": guard_image},
    }
    scope_path.write_text(json.dumps(scope), encoding="utf-8")
    crd_op = ["apply", "--server-side"] if bundle else ["create"]
    k(*crd_op, "-f", "-", stdin=run(str(operator), "crd"))
    k("wait", "--for=condition=Established", "--timeout=30s", "crd/podallocations.goldenhoop.io")
    installed = {}
    if bundle:
        installed["bundleInstallation"] = bundle.apply_scope("pod", scope_path, cluster.kubeconfig,
                                                              f"kind-{cluster.owner}")
    else:
        for command in ("rbac", "admission", "network-policy"):
            k("create", "-f", "-", stdin=run(str(operator), command, "--scope", str(scope_path)))
    wait_for_reservation_admission(k, scope, RUNTIME_CLASS, until)
    original_context = json.loads(k("config", "view", "--minify", "--raw", "-o", "json"))
    cluster_record, = original_context["clusters"]
    # Do not pass the administrator credentials to the Operator.
    delegated = {
        "apiVersion": "v1", "kind": "Config", "clusters": [cluster_record],
        "contexts": [{"name": "operator", "context": {"cluster": cluster_record["name"], "user": actor}}],
        "current-context": "operator",
        "users": [{"name": actor, "user": {"token": k("-n", namespace, "create", "token", actor)}}],
    }
    with os.fdopen(os.open(credential_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "w", encoding="utf-8") as credentials:
        json.dump(delegated, credentials)
    with subprocess.Popen(
        [str(operator), "run", "--scope", str(scope_path), "--kubeconfig", str(credential_path)],
        stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True, encoding="utf-8",
    ) as controller:
        try:
            sandbox = uuid4()
            name = f"ghp-{sandbox.hex}"
            deadline = (datetime.now(timezone.utc) + timedelta(seconds=24)).isoformat()
            allocation = cluster.create({
                "apiVersion": "goldenhoop.io/v1alpha1", "kind": "PodAllocation",
                "metadata": {"namespace": namespace, "name": name},
                "spec": {
                    "installationId": scope["installationId"], "sandboxId": str(sandbox),
                    "generation": 1, "expiresAt": deadline, "isolation": "kata", "activate": True,
                    "runtimeClass": RUNTIME_CLASS, "runtimeClassUid": scope["runtimeClasses"][RUNTIME_CLASS],
                    "loopbackGuardImage": guard_image, "image": f"example.invalid/inert@sha256:{'42' * 32}",
                    "cpuMillis": 100, "memoryMib": 128,
                },
            })

            def read(resource):
                value = k("-n", namespace, "get", resource, name, "--ignore-not-found", "-o", "json")
                return json.loads(value) if value else {}

            def is_recorded():
                assert controller.poll() is None, "the reservation controller exited"
                return read("podallocation").get("status", {}).get("phase") == "recorded"

            until(is_recorded, 14, "the Operator did not record its original gated Kata Pod")
            pod = read("pod")
            uid = pod["metadata"]["uid"]
            spec = pod["spec"]
            assert read("podallocation")["status"]["podUid"] == uid
            assert pod["metadata"]["ownerReferences"][0]["uid"] == allocation["metadata"]["uid"]
            assert pod["metadata"]["annotations"]["goldenhoop.io/activation"] == "kata-detached"
            assert spec["runtimeClassName"] == RUNTIME_CLASS and not spec.get("nodeName")
            assert spec["schedulingGates"] == [{"name": "goldenhoop.io/runtime-verified"}]
            guard, = spec["initContainers"]
            assert guard["name"] == GUARD and guard["image"] == guard_image and guard["args"] == ["kata-hold"]
            try:
                k("-n", namespace, "--as", f"system:serviceaccount:{namespace}:{actor}",
                  "patch", "pod", name, "--dry-run=server", "--type=merge", "-p", json.dumps({
                      "metadata": {"annotations": {"goldenhoop.io/released-pod-uid": uid}},
                      "spec": {"schedulingGates": None},
                  }))
            except RuntimeError as error:
                assert f"goldenhoop-reservation-gate-{installation}" in str(error), error
                assert "must remain unbound with its scheduling gate" in str(error), error
            else:
                raise AssertionError("the API permitted early scheduling of the guarded Kata Pod")

            until(lambda: read("podallocation").get("status", {}).get("phase") == "collected",
                  45, "the Operator did not collect the expired Kata reservation")
            receipt = read("podallocation")["status"]
            assert receipt["podUid"] == uid and "nodeName" not in receipt and not read("pod")
            k("-n", namespace, "delete", "podallocation", name, "--timeout=20s")
            return {"originalPodUid": uid, "admissionReadyBeforeAllocation": True,
                    "earlySchedulingDenied": True, "expiredPodCollected": True, **installed}
        finally:
            if controller.poll() is None:
                controller.terminate()
            try:
                _, errors = controller.communicate(timeout=10)
            except subprocess.TimeoutExpired:
                controller.kill()
                _, errors = controller.communicate(timeout=10)
            credential_path.unlink()
            scope_path.unlink()
            if errors:
                print(errors[-3000:], flush=True)


def verify(cluster, binary, qemu, guest_image, operator, dummy, probe, start_guard, agent, report, gateway=None, bundle=None):
    node = cluster.node
    k = cluster.kubectl

    def copy_to_node(path, target):
        run("docker", "cp", str(path), f"{cluster.node_name}:{target}")
        assert node("sha256sum", target).split()[0] == sha256(path)

    copy_to_node(binary, OBSERVER)
    namespace = cluster.create({
        "apiVersion": "v1", "kind": "Namespace",
        "metadata": {"name": NAMESPACE, "labels": {"pod-security.kubernetes.io/enforce": "restricted"}},
    })
    runtime_class = cluster.create({
        "apiVersion": "node.k8s.io/v1", "kind": "RuntimeClass",
        "metadata": {"name": RUNTIME_CLASS}, "handler": HANDLER,
        "overhead": {"podFixed": {"memory": f"{POD_MEMORY_OVERHEAD_MIB}Mi"}},
        "scheduling": {"nodeSelector": {"kubernetes.io/hostname": cluster.node_name}},
    })
    assert runtime_class["overhead"]["podFixed"]["memory"] == f"{POD_MEMORY_OVERHEAD_MIB}Mi"
    report["guestMemoryOverheadMiB"] = VM_MEMORY_OVERHEAD_MIB
    report["podMemoryOverheadMiB"] = POD_MEMORY_OVERHEAD_MIB
    class_uid = runtime_class["metadata"]["uid"]
    scope = {
        "namespace": NAMESPACE, "namespaceUid": namespace["metadata"]["uid"],
        "installationId": str(uuid4()), "runtimeClasses": {RUNTIME_CLASS: class_uid},
    }
    node("sh", "-ec", 'umask 077; cat > "$1"', "scope", SCOPE, stdin=json.dumps(scope))
    image_records = json.loads(node("crictl", "images", "-o", "json"))["images"]
    ((image, image_id),) = [
        (tag, item["id"]) for item in image_records for tag in item.get("repoTags", [])
        if re.fullmatch(r"registry\.k8s\.io/pause:[0-9.]+", tag)
    ]
    report.update({"kindNodeImage": NODE_IMAGE, "fixturePauseImage": image, "fixturePauseImageId": image_id})

    def inventory(uid):
        label = f"io.kubernetes.pod.uid={uid}"
        sandboxes = json.loads(node("crictl", "pods", "--label", label, "-o", "json"))
        containers = json.loads(node("crictl", "ps", "-a", "--label", label, "-o", "json"))
        return sandboxes.get("items") or [], containers.get("containers") or []

    def ready(name, real, uid=None):
        if uid is None:
            uid = cluster.create(probe_pod(name, image))["metadata"]["uid"]
        k("-n", NAMESPACE, "wait", "--for=condition=Ready", "--timeout=55s", f"pod/{name}")
        current = json.loads(k("-n", NAMESPACE, "get", "pod", name, "-o", "json"))
        assert current["metadata"]["uid"] == uid
        assert current["spec"]["runtimeClassName"] == RUNTIME_CLASS and current["spec"]["nodeName"] == cluster.node_name
        ((sandbox,), containers) = inventory(uid)
        (workload,) = [value for value in containers if value["metadata"]["name"] == "workload"]
        assert sandbox["metadata"]["uid"] == uid
        status = json.loads(node("crictl", "inspectp", sandbox["id"]))
        assert status["status"]["state"] == "SANDBOX_READY"
        expected = f"io.containerd.{HANDLER}.v2" if real else "io.containerd.runc.v2"
        assert status["info"]["runtimeType"] == expected
        assert current["status"]["containerStatuses"][0]["containerID"] == f'containerd://{workload["id"]}'
        return uid, sandbox["id"], workload["id"]

    def observation(name, uid, guard_image=None, witness=None, collection=False):
        if collection:
            action = ["confirm-kata-collection"]
        elif guard_image is not None:
            action = ["prepare-kata-start" if witness is None else "authorize-kata-start",
                      "--guard-image", guard_image, "--guest-image", guest_image]
        else:
            action = ["observe-kata"]
        return call(
            "docker", "exec", "-i", cluster.node_name, OBSERVER, "--scope", SCOPE,
            "--kubeconfig", "/etc/kubernetes/admin.conf", *action,
            "--node", cluster.node_name, "--pod", name, "--pod-uid", uid,
            "--runtime-class", RUNTIME_CLASS, "--qemu-binary", qemu, "--shim-binary", SHIM,
            stdin=None if witness is None else json.dumps(witness),
        )

    def delete(name, uid):
        assert k("-n", NAMESPACE, "get", "pod", name, "-o", "jsonpath={.metadata.uid}") == uid
        k("-n", NAMESPACE, "delete", "pod", name, "--wait=true", "--timeout=55s")

    def held(name, uid):
        current = json.loads(k("-n", NAMESPACE, "get", "pod", name, "-o", "json"))
        assert current["metadata"]["uid"] == uid
        assert current.get("status", {}).get("phase") == "Pending", current["status"]
        init = current["status"].get("initContainerStatuses") or []
        for value in current["status"].get("containerStatuses") or []:
            assert value.get("containerID", "") == "" and "waiting" in value["state"], value
        if not init:
            return False
        (status,) = init
        assert "terminated" not in status["state"], status
        if "running" not in status["state"]:
            return False
        assert status["name"] == GUARD and status["restartCount"] == 0, status
        try:
            logs = k("-n", NAMESPACE, "logs", name, "-c", GUARD)
        except RuntimeError:
            return False
        return logs.splitlines() == ["kata-start-held"]

    def wait_guard(name, doc):
        uid = cluster.create(doc)["metadata"]["uid"]
        until(lambda: held(name, uid), 65, "the original Kata init never entered its held phase")
        sandboxes, containers = inventory(uid)
        (sandbox,), (guard,) = sandboxes, containers
        assert guard["metadata"]["name"] == GUARD
        return uid, sandbox["id"], guard["id"]

    base = node("cat", "/etc/containerd/config.toml")
    configure_runtime(cluster, base, False)
    uid, _, _ = ready("wrong-runtime", False)
    denied = observation("wrong-runtime", uid)
    assert denied.returncode != 0 and denied.stderr.strip() == "Error: Runtime", denied.stderr
    delete("wrong-runtime", uid)
    report["runcBehindIdenticalHandlerRefused"] = True

    report["fixtureSystemdBusVersion"] = start_node_system_bus(cluster)
    report["fixtureKernel"] = node("uname", "-r")
    report["fixtureVsockNamespace"] = node(
        "sh", "-ec",
        'for key in ns_mode child_ns_mode; do file="/proc/sys/net/vsock/$key"; '
        'if test -r "$file"; then printf "%s=" "$key"; cat "$file"; fi; done',
    ).splitlines()
    original_shm, fixture_shm, original_propagation, restore_shm = guest_memory_backing(cluster)
    report.update({
        "originalDevShmBytes": original_shm, "fixtureDevShmBytes": fixture_shm,
        "originalDevShmPropagation": original_propagation,
    })
    guard_image = import_guard(cluster, copy_to_node, start_guard)
    report["startupGuardImage"] = guard_image
    report["operatorGuardedReservation"] = verify_guarded_reservation(cluster, operator, scope, guard_image, bundle)

    # Same real handler, VM and trusted init; the node still refuses to
    # authorize if containerd attaches the ordinary CNI instead of the dummy.
    configure_runtime(cluster, base, True, detached=False)
    wrong_uid, wrong_sid, _ = wait_guard("wrong-cni", guard_pod(probe_pod("wrong-cni", image), guard_image))
    refused = observation("wrong-cni", wrong_uid, guard_image)
    assert refused.returncode != 0 and refused.stderr.strip() == "Error: Network", refused.stderr
    assert held("wrong-cni", wrong_uid)
    delete("wrong-cni", wrong_uid)
    until(lambda: inventory(wrong_uid) == ([], []) and node(
        "sh", "-ec", 'if ! test -e "/run/kata/$1" && ! test -e "/run/containerd/io.containerd.runtime.v2.task/k8s.io/$1"; then printf gone; fi',
        "state", wrong_sid,
    ) == "gone", 160, "refused Kata init or sandbox was not collected")
    report["wrongCniRefusedBeforeWorkload"] = True

    cni = json.loads(run(str(operator), "kata-detached-cni", "--subnet", str(SUBNET)))
    install_dummy(cluster, copy_to_node, dummy, probe, NAMESPACE, cni)
    markers = new_markers()
    controls = [("ordinary-a", markers[0]), ("ordinary-b", markers[1])]
    for name, marker in controls:
        cluster.create(net_pod(probe_pod(name, image), marker, isolated=False))
    for name, _ in controls:
        k("-n", NAMESPACE, "wait", "--for=condition=Ready", "--timeout=55s", f"pod/{name}")
    configure_runtime(cluster, base, True)
    positive = net_pod(probe_pod("kata", image), markers[2], isolated=True)
    uid, sid, guard_id = wait_guard("kata", guard_pod(positive, guard_image))
    refused = observation("kata", uid, guard_image.rsplit(":", 1)[0] + ":" + "0" * 64)
    assert refused.returncode != 0 and refused.stderr.strip() == "Error: Placement", refused.stderr
    assert held("kata", uid)
    report["wrongGuardImageRefusedBeforeWorkload"] = True
    prepared = observation("kata", uid, guard_image)
    assert prepared.returncode == 0, prepared.stderr
    original = json.loads(prepared.stdout)
    assert not original["startupGuardAuthorized"] and original["containerId"] == guard_id
    assert original["sandboxId"] == sid and held("kata", uid)
    witness = original["witness"]
    assert witness["podUid"] == uid and witness["sandboxId"] == sid and witness["initContainerId"] == guard_id
    report["startupPreparation"] = original
    premature = observation("kata", uid, witness=witness, collection=True)
    assert premature.returncode != 0 and premature.stderr.strip() == "Error: CollectionPending", premature.stderr
    report["liveVmCollectionRefused"] = True
    wrong = observation("kata", uid, guard_image, witness={**witness, "qemuStartTicks": witness["qemuStartTicks"] + 1})
    assert wrong.returncode != 0 and wrong.stderr.strip() == "Error: Witness", wrong.stderr
    assert held("kata", uid)
    report["changedWitnessRefusedBeforeWorkload"] = True
    started = observation("kata", uid, guard_image, witness=witness)
    assert started.returncode == 0, started.stderr
    approval = json.loads(started.stdout)
    assert approval["witness"] == witness
    assert approval["startupGuardAuthorized"] and approval["sandboxId"] == sid and approval["containerId"] == guard_id
    report["startupAuthorization"] = approval
    ready_uid, ready_sid, cid = ready("kata", True, uid)
    assert (ready_uid, ready_sid) == (uid, sid)
    pod_after = json.loads(k("-n", NAMESPACE, "get", "pod", "kata", "-o", "json"))
    (finished,) = pod_after["status"]["initContainerStatuses"]
    assert finished["containerID"] == f"containerd://{guard_id}" and finished["state"]["terminated"]["exitCode"] == 0
    observed = observation("kata", uid)
    assert observed.returncode == 0, observed.stderr
    evidence = json.loads(observed.stdout)
    assert evidence["podUid"] == uid and evidence["runtimeClassUid"] == class_uid
    assert evidence["sandboxId"] == sid and evidence["containerId"] == cid
    assert evidence["node"] == cluster.node_name and evidence["runtimeHandler"] == HANDLER
    assert evidence["kvmVmOpen"] is True and evidence["qemuPid"] != evidence["shimPid"]
    assert not evidence["startupGuardAuthorized"]
    for key in ("qemuPid", "qemuStartTicks", "shimPid", "shimStartTicks", "runtimeId"):
        assert approval[key] == evidence[key]
    report["originalVmStartedWorkloadAfterAuthorization"] = True
    node("grep", "-Fq", f"{SHM}/", f'/proc/{evidence["qemuPid"]}/maps')
    report["originalVmUsesFixtureDevShm"] = True
    report["originalNativeVm"] = evidence
    denied = observation("kata", str(uuid4()))
    assert denied.returncode != 0 and denied.stderr.strip() == "Error: Placement", denied.stderr
    report["wrongPodUidRefused"] = True
    report["networkBoundary"], netns, ipam = verify_boundary(
        cluster, NAMESPACE, "kata", sid, evidence, *controls, markers[2],
    )
    assert witness["network"]["address"] == report["networkBoundary"]["cniDummyAddress"]
    assert netns.endswith(f'cni-{witness["network"]["namespace"]}')

    def same_epoch(pid, started):
        raw = node("sh", "-ec", 'if test -e "/proc/$1/stat"; then cat "/proc/$1/stat"; fi', "stat", str(pid))
        return bool(raw) and int(raw.rsplit(") ", 1)[1].split()[19]) == started

    assert same_epoch(evidence["qemuPid"], evidence["qemuStartTicks"])
    assert same_epoch(evidence["shimPid"], evidence["shimStartTicks"])
    delete("kata", uid)

    def gone():
        return (
            inventory(uid) == ([], [])
            and not same_epoch(evidence["qemuPid"], evidence["qemuStartTicks"])
            and not same_epoch(evidence["shimPid"], evidence["shimStartTicks"])
            and node(
                "sh", "-ec",
                'for path in "$@"; do if test -e "$path" || test -L "$path"; then exit 0; fi; done; printf gone',
                "state", f"/run/kata/{sid}", f"/run/containerd/io.containerd.runtime.v2.task/k8s.io/{sid}",
                netns, ipam,
            ) == "gone"
        )

    def collect():
        result = observation("kata", uid, witness=witness, collection=True)
        if result.returncode != 0:
            assert result.stderr.strip() == "Error: CollectionPending", result.stderr
            return False
        receipt = json.loads(result.stdout)
        assert receipt == {key: witness[key] for key in ("podUid", "node", "sandboxId", "runtimeId")}
        report["nativeCollectionReceipt"] = receipt
        return True

    until(collect, 160, "the node did not issue a collection receipt for the original VM")
    assert gone(), "independent inventory disagrees with the node receipt"
    wrong_collection = observation("kata", str(uuid4()), witness=witness, collection=True)
    assert wrong_collection.returncode != 0 and wrong_collection.stderr.strip() == "Error: Witness", wrong_collection.stderr
    report["differentPodCollectionRefused"] = True
    report["originalPodVmCriAndStateCollected"] = True
    report["originalCniAndIpamCollected"] = True
    workload_image = import_agent(cluster, copy_to_node, agent, probe)
    report["supervisedAgentImage"] = workload_image
    context = nullcontext()
    if gateway:
        from kubernetes_kata_gateway import KataGateway
        context = KataGateway(gateway, cluster.scratch, bundle=bundle)
    with context as public:
        routed = verify_routed_lifecycle(
            cluster, operator, binary, OBSERVER, copy_to_node, RUNTIME_CLASS, class_uid, qemu, SHIM,
            guest_image, guard_image, workload_image, run, until, gateway=public, bundle=bundle,
        )
        if gateway:
            # Keep the actual workload observations if backend cleanup fails;
            # only the successful context exit can attest to backend absence.
            report["publicGateway"] = {**routed.pop("publicGateway"), "ownedBackendsAbsent": False}
            if bundle:
                assert public.applied_journal_sha256 == bundle.file_hashes["sql/allocation-journal-v1.sql"]
                report["publicGateway"]["appliedJournalSha256"] = public.applied_journal_sha256
    if gateway:
        report["publicGateway"]["ownedBackendsAbsent"] = True
    report["operatorRoutedKata"] = routed
    restore_shm()
    report["originalDevShmRestored"] = True


def main():
    if not __debug__:
        raise RuntimeError("fixture assertions must be enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-commit", required=True)
    parser.add_argument("--kind", required=True, type=Path)
    parser.add_argument("--archive", required=True, type=Path)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--operator", required=True, type=Path)
    parser.add_argument("--cni-dummy", required=True, type=Path)
    parser.add_argument("--net-probe", required=True, type=Path)
    parser.add_argument("--start-guard", required=True, type=Path)
    parser.add_argument("--agent", required=True, type=Path)
    parser.add_argument("--gateway", type=Path)
    parser.add_argument("--bundle-archive", type=Path)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    assert args.source_commit == run("git", "rev-parse", "HEAD")
    paths = run(
        "git", "ls-files", "-z", "--", "Cargo.toml", "Cargo.lock", "crates", "tests/kubernetes_kata_*.py",
        "tests/kubernetes_kata_net_probe.rs", "tests/kubernetes_cri.py", "tests/artifact_contract.py", "tests/api_contract.py",
        "tests/postgres_metadata_contract.py", "tests/kubernetes_bundle.py",
        ".github/actions/ci-cluster/action.yml", ".github/actions/ci-installation/action.yml",
    ).split("\0")
    report = {
        "sourceCommit": args.source_commit, "binarySha256": sha256(args.binary),
        "source_files_sha256": {path: sha256(Path(path)) for path in paths if path},
        "operatorBinarySha256": sha256(args.operator),
        "cniDummySha256": sha256(args.cni_dummy), "networkProbeSha256": sha256(args.net_probe),
        "startGuardSha256": sha256(args.start_guard),
        "agentSha256": sha256(args.agent),
        "result": "failed",
    }
    if args.gateway:
        report["publicGatewayBinarySha256"] = sha256(args.gateway)
    scratch = None
    try:
        bundle = None
        if args.bundle_archive:
            from kubernetes_bundle import Bundle
            bundle = Bundle.verify(args.bundle_archive, args.operator.parent.parent, args.source_commit)
            bundle.require_paths(goldenhoop_kube_operator=args.operator, goldenhoop_kube_node_route=args.binary,
                                 goldenhoopd=args.gateway, goldenhoop_kube_guard=args.start_guard, goldenhoop_agent=args.agent)
            report["bundle"] = bundle.receipt()
        with tempfile.TemporaryDirectory(prefix="fixture-", dir=args.archive.resolve().parent) as name:
            scratch = Path(name)
            cluster = Cluster(args.kind.resolve(strict=True), scratch)
            try:
                install, qemu, guest_image = prepare_archive(args.archive, scratch)
                cluster.start(install)
                verify(
                    cluster, args.binary.resolve(strict=True), qemu, guest_image, args.operator.resolve(strict=True),
                    args.cni_dummy.resolve(strict=True), args.net_probe.resolve(strict=True),
                    args.start_guard.resolve(strict=True), args.agent.resolve(strict=True), report,
                    gateway=args.gateway.resolve(strict=True) if args.gateway else None, bundle=bundle,
                )
            except Exception:
                try:
                    cluster.diagnostics()
                except Exception as error:
                    print(f"fixture diagnostics unavailable: {error}", flush=True)
                raise
            finally:
                report["fixtureCleanup"] = cluster.close()
        assert scratch is not None and not scratch.exists()
        report["result"] = "passed"
    finally:
        if scratch is not None and "fixtureCleanup" in report:
            report["fixtureCleanup"]["fixtureDirectoryAbsent"] = not scratch.exists()
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
