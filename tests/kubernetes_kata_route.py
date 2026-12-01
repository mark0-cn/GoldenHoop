"""Exercise the real Kata lifecycle with a restricted Operator and pinned node."""
from base64 import b64decode, b64encode
from contextlib import contextmanager
from datetime import datetime, timedelta, timezone
from hashlib import sha256
import json
from pathlib import Path
import re
import socket
import subprocess
from tempfile import TemporaryDirectory
from uuid import UUID, uuid4

from kubernetes_kata_startup import POD_MEMORY_OVERHEAD_MIB, VM_MEMORY_OVERHEAD_MIB, wait_for_reservation_admission


NAMESPACE = "goldenhoop-kata-routed"
TLS_NAME = "kata-worker.fixture"
PORT = 57443
TASK_LIMIT = 96
WORKLOAD_MEMORY_MIB = 128
RECEIPT = "goldenhoop.io/control-collection-receipt"
RESERVATION = "goldenhoop.io/pod-reservation"


def verify_guest_supervisor(kubectl, name, workload):
    probe = workload["spec"]["containers"][0]["readinessProbe"]
    assert probe["exec"]["command"] == ["/usr/local/bin/goldenhoop-agent", "ready"]
    kubectl("-n", NAMESPACE, "exec", name, "-c", "workload", "--",
            "/usr/local/bin/goldenhoop-agent", "ready")
    limits = kubectl("-n", NAMESPACE, "exec", name, "-c", "workload", "--",
                     "/usr/local/bin/kata-fixture-probe", "supervisor-limits")
    assert limits == f"{TASK_LIMIT} {TASK_LIMIT}", limits
    return {"kubeletReadinessConfirmed": True, "softGuestTaskLimit": TASK_LIMIT,
            "hardGuestTaskLimit": TASK_LIMIT, "noNewPrivileges": True}


def verify_agent_exchange(route, uid, until):
    def reply(request, kind):
        response = route(uid, request)
        assert response["status"] == "success" and response["data"]["kind"] == kind, response
        return response["data"].get("value")

    route(str(uuid4()), {"method": "ping"}, rejected="Placement")
    route(uid, {"method": "ping"}, wrong_controller=True, rejected="Denied")
    route(uid, {"method": "ping"}, kata=False, rejected="Placement")
    route(uid, {"method": "task_ownership"}, rejected="Denied")
    assert reply({"method": "ping"}, "pong")["version"]
    path = "routed-kata.bin"
    payload = bytes(range(256)) * 512
    reply({"method": "write_file", "path": path, "data_base64": b64encode(payload).decode()}, "ok")
    restored = reply({"method": "read_file", "path": path, "max_bytes": len(payload)}, "file")
    assert b64decode(restored["data_base64"], validate=True) == payload
    reply({"method": "remove_file", "path": path}, "ok")

    identity = str(uuid4())
    started = reply({"method": "start", "id": identity, "command": {
        "argv": ["/usr/local/bin/kata-fixture-probe", "workload-limits"],
        "timeout_seconds": 10,
    }}, "execution")
    assert started["id"] == identity

    def completed():
        execution = reply({"method": "inspect", "id": identity}, "execution")
        if execution["state"] in ("pending", "running"):
            return False
        assert execution["id"] == identity and execution["state"] == "succeeded", execution
        assert execution["exit_code"] == 0 and execution["cleanup"] == "complete", execution
        return True

    until(completed, 25, "routed Kata command did not complete")
    events = reply({"method": "events", "id": identity, "after": 0}, "events")
    output = b"".join(b64decode(event["data"]["data"], validate=True)
                      for event in events if event["kind"] == "stdout")
    assert output.strip() == f"{TASK_LIMIT} {TASK_LIMIT}".encode(), events
    assert sum(event["kind"] == "completed" for event in events) == 1
    return {"binaryFileBytes": len(payload), "originalCommandId": identity, "exitCode": 0,
            "guestTaskLimitFromRoutedCommand": TASK_LIMIT, "workloadIdentityVerified": True,
            "differentPodUidRefused": True,
            "unregisteredControllerRefused": True, "gvisorRouteRefused": True,
            "unsupportedMethodRefused": True}



def certificate(root, name, purpose, run):
    key = root / f"{name}.key"
    csr = root / f"{name}.csr"
    cert = root / f"{name}.crt"
    extension = root / f"{name}.cfg"
    extension.write_text(
        f"extendedKeyUsage={purpose}\n" + (f"subjectAltName=DNS:{TLS_NAME}\n" if purpose == "serverAuth" else ""),
        encoding="utf-8",
    )
    run("openssl", "req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
        "-nodes", "-subj", f"/CN={name}", "-keyout", str(key), "-out", str(csr))
    run("openssl", "x509", "-req", "-in", str(csr), "-CA", str(root / "ca.crt"),
        "-CAkey", str(root / "ca.key"), "-set_serial", str(uuid4().int >> 1), "-days", "1",
        "-extfile", str(extension), "-out", str(cert))
    der = subprocess.check_output(["openssl", "x509", "-in", str(cert), "-outform", "der"], timeout=10)
    return cert, key, sha256(der).hexdigest()


def credential(cluster, actor, kube_cluster):
    return {
        "apiVersion": "v1", "kind": "Config", "clusters": [kube_cluster],
        "contexts": [{"name": "fixture", "context": {"cluster": kube_cluster["name"], "user": actor}}],
        "current-context": "fixture",
        "users": [{"name": actor, "user": {"token": cluster.kubectl("-n", NAMESPACE, "create", "token", actor)}}],
    }


@contextmanager
def operator_process(operator, profile, credentials, routing, logs):
    with logs.open("a", encoding="utf-8") as log:
        with subprocess.Popen(
            [str(operator), "run", "--scope", str(profile), "--kubeconfig", str(credentials),
             "--exit-routes", str(routing)], stdout=log, stderr=log,
        ) as process:
            try:
                yield process
            finally:
                if process.poll() is None:
                    process.terminate()
                    try:
                        process.wait(timeout=12)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait(timeout=6)


def verify_routed_lifecycle(cluster, operator, client_binary, node_binary, copy_to_node, runtime_class, class_uid,
                            qemu, shim, guest_image, guard_image, workload_image, run, until, gateway=None, bundle=None):
    k, node = cluster.kubectl, cluster.node
    created = cluster.create({
        "apiVersion": "v1", "kind": "Namespace",
        "metadata": {"name": NAMESPACE, "labels": {"pod-security.kubernetes.io/enforce": "baseline"}},
    })
    installation = UUID(gateway.installation) if gateway else uuid4()
    scope = {
        "namespace": NAMESPACE, "namespaceUid": created["metadata"]["uid"],
        "installationId": str(installation), "runtimeClasses": {runtime_class: class_uid},
        "kataDetached": {"runtimeClass": runtime_class, "guardImage": guard_image,
                         "agent": {"image": workload_image, "guestTaskLimit": TASK_LIMIT}},
    }
    kube_cluster, = json.loads(k("config", "view", "--minify", "--raw", "-o", "json"))["clusters"]
    node_server = node("awk", "$1 == \"server:\" {print $2}", "/etc/kubernetes/admin.conf")
    assert re.fullmatch(r"https://[a-z0-9.:-]+", node_server), node_server
    node_cluster = {**kube_cluster, "cluster": {**kube_cluster["cluster"], "server": node_server}}
    networks = json.loads(run(
        "docker", "inspect", "--format", "{{json .NetworkSettings.Networks}}", cluster.node_name,
    ))
    address = networks[cluster.owner]["IPAddress"]
    assert address
    device = f"/root/{cluster.owner}-kata-route"
    node("test", "!", "-e", device)
    node("install", "-d", "-m", "0700", device)

    with TemporaryDirectory(prefix="routed-credentials-", dir=cluster.scratch) as folder:
        root = Path(folder)
        logs = root / "operator.log"
        profile = root / "scope.json"
        profile.write_text(json.dumps(scope), encoding="utf-8")
        installed = {}
        if bundle:
            installed["bundleInstallation"] = bundle.apply_scope("pod", profile, cluster.kubeconfig,
                                                                  f"kind-{cluster.owner}")
        else:
            for command in ("rbac", "node-reader-rbac", "admission", "network-policy",
                            "control-admission", "control-rbac"):
                k("create", "-f", "-", stdin=run(str(operator), command, "--scope", str(profile)))
        wait_for_reservation_admission(k, scope, runtime_class, until)
        writer = f"system:serviceaccount:{NAMESPACE}:goldenhoop-control-{installation.hex}"

        def write(*args, **kwargs):
            return k("-n", NAMESPACE, "--as", writer, *args, **kwargs)
        operator_creds = root / "operator.json"
        operator_creds.write_text(json.dumps(credential(
            cluster, f"goldenhoop-reservations-{installation.hex}", kube_cluster,
        )), encoding="utf-8")
        node_creds = root / "worker.json"
        node_creds.write_text(json.dumps(credential(
            cluster, f"goldenhoop-node-reader-{installation.hex}", node_cluster,
        )), encoding="utf-8")
        runtime_policy = root / "runtime.json"
        runtime_policy.write_text(json.dumps({
            "qemuBinary": qemu, "shimBinary": shim, "guestImage": guest_image,
        }), encoding="utf-8")
        ca = root / "ca.crt"
        run("openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
            "-nodes", "-subj", "/CN=GoldenHoop Kata fixture root", "-days", "1",
            "-keyout", str(root / "ca.key"), "-out", str(ca))
        worker_cert, worker_key, worker_pin = certificate(root, "worker", "serverAuth", run)
        controller_cert, controller_key, controller_pin = certificate(root, "controller", "clientAuth", run)
        wrong_cert, wrong_key, wrong_pin = certificate(root, "wrong", "clientAuth", run)
        assert controller_pin != wrong_pin
        for path in (profile, node_creds, runtime_policy, ca, worker_cert, worker_key):
            copy_to_node(path, f"{device}/{path.name}")
            node("chmod", "0600", f"{device}/{path.name}")

        def routes(label, cert, key):
            path = root / f"{label}.json"
            path.write_text(json.dumps({
                "routes": [{"node": cluster.node_name, "address": f"{address}:{PORT}",
                            "tlsName": TLS_NAME, "certificateSha256": worker_pin}],
                "nodeCa": str(ca), "certificate": str(cert), "key": str(key),
            }), encoding="utf-8")
            return path

        registered = routes("registered", controller_cert, controller_key)
        unregistered = routes("unregistered", wrong_cert, wrong_key)
        client_credentials = root / "route-client.json"
        client_credentials.write_text(json.dumps(credential(
            cluster, f"goldenhoop-node-reader-{installation.hex}", kube_cluster,
        )), encoding="utf-8")
        client_routes = root / "route-destinations.json"
        client_routes.write_text(json.dumps(json.loads(registered.read_text(encoding="utf-8"))["routes"]),
                                 encoding="utf-8")
        command = [
            node_binary, "--scope", f"{device}/{profile.name}", "--kubeconfig", f"{device}/{node_creds.name}",
            "serve", "--node", cluster.node_name, "--listen", f"{address}:{PORT}",
            "--controller-ca", f"{device}/{ca.name}", "--controller-certificate-sha256", controller_pin,
            "--certificate", f"{device}/{worker_cert.name}", "--key", f"{device}/{worker_key.name}",
            "--kata-config", f"{device}/{runtime_policy.name}",
        ]
        pidfile = f"{device}/worker.pid"
        with subprocess.Popen(
            ["docker", "exec", cluster.node_name, "sh", "-ec",
             'printf "%s" "$$" > "$1"; shift; exec "$@"', "worker", pidfile, *command],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, encoding="utf-8",
        ) as worker:
            try:
                def listening():
                    assert worker.poll() is None, "trusted node worker exited early"
                    try:
                        with socket.create_connection((address, PORT), timeout=1):
                            return True
                    except OSError:
                        return False

                until(listening, 15, "trusted node worker is unreachable")
                sandbox = uuid4()
                name = f"ghp-{sandbox.hex}"

                def request(uid, payload, *, wrong_controller=False, kata=True, rejected=None):
                    cert, key = (wrong_cert, wrong_key) if wrong_controller else (controller_cert, controller_key)
                    command = [str(client_binary), "--scope", str(profile), "--kubeconfig", str(client_credentials),
                               "agent-rpc", "--routes", str(client_routes), "--node-ca", str(ca),
                               "--certificate", str(cert), "--key", str(key),
                               "--allocation", name, "--pod-uid", uid]
                    if kata:
                        command.append("--kata")
                    result = subprocess.run(command, input=json.dumps(payload), capture_output=True, text=True,
                                            encoding="utf-8", timeout=55, check=False)
                    if rejected:
                        assert result.returncode and not result.stdout and (
                            result.stderr.strip() == f"Error: {rejected}"), result.stderr
                        return None
                    assert not result.returncode, result.stderr
                    return json.loads(result.stdout)

                def get(kind):
                    result = k("-n", NAMESPACE, "get", kind, name, "-o", "json", "--ignore-not-found")
                    return json.loads(result) if result else {}

                def phase(phase_name):
                    return get("podallocation").get("status", {}).get("phase") == phase_name

                with operator_process(operator, profile, operator_creds, unregistered, logs) as controller:
                    document = {
                        "apiVersion": "goldenhoop.io/v1alpha1", "kind": "PodAllocation",
                        "metadata": {"namespace": NAMESPACE, "name": name,
                                     "finalizers": [RESERVATION, RECEIPT]},
                        "spec": {
                            "installationId": str(installation), "sandboxId": str(sandbox), "generation": 1,
                            "submissionId": str(uuid4()),
                            "expiresAt": (datetime.now(timezone.utc) + timedelta(seconds=240)).isoformat(),
                            "runtimeClass": runtime_class, "runtimeClassUid": class_uid,
                            "isolation": "kata", "activate": True, "confirmNativeExit": True,
                            "supervisedAgent": True, "guestTaskLimit": TASK_LIMIT,
                            "loopbackGuardImage": guard_image, "image": workload_image,
                            "cpuMillis": 250, "memoryMib": WORKLOAD_MEMORY_MIB,
                        },
                    }
                    no_hold = {**document, "metadata": {**document["metadata"], "finalizers": [RESERVATION]}}

                    def receipt_guard_active():
                        try:
                            write("create", "--dry-run=server", "-f", "-", stdin=json.dumps(no_hold))
                        except RuntimeError as error:
                            return (f"goldenhoop-control-receipt-{installation.hex}" in str(error)
                                    and "requires its original receipt hold" in str(error))
                        return False

                    until(receipt_guard_active, 30, "Kata control receipt admission was not active")
                    allocation = json.loads(write("create", "-f", "-", "-o", "json",
                                                  stdin=json.dumps(document)))

                    def held():
                        assert controller.poll() is None, "Operator with unregistered certificate exited"
                        pod = get("pod")
                        init, = pod.get("status", {}).get("initContainerStatuses", []) or ({},)
                        return phase("releasing") and "running" in init.get("state", {})

                    until(held, 70, "original Kata init was not held on the node")
                    original = get("pod")
                    uid = original["metadata"]["uid"]
                    guard, = original["status"]["initContainerStatuses"]
                    guard_id = guard["containerID"].removeprefix("containerd://")
                    assert original["metadata"]["ownerReferences"][0]["uid"] == allocation["metadata"]["uid"]
                    assert all(not row.get("containerID") for row in original["status"].get("containerStatuses", []))
                    assert "kataBinding" not in get("podallocation")["status"]
                    request(uid, {"method": "ping"}, rejected="Placement")

                with operator_process(operator, profile, operator_creds, registered, logs) as controller:
                    until(lambda: controller.poll() is None and phase("released"), 50,
                          "registered Operator could not confirm original Kata workload")
                    released = get("podallocation")["status"]
                    workload = get("pod")
                    bound = released["kataBinding"]
                    witness = bound["vm"]
                    assert uid == workload["metadata"]["uid"] == released["podUid"] == witness["podUid"]
                    assert witness["initContainerId"] == guard_id and bound["certificateSha256"] == worker_pin
                    main, = workload["status"]["containerStatuses"]
                    assert main["ready"] and main["containerID"] == f'containerd://{released["kataWorkloadId"]}'
                    assert workload["spec"]["overhead"]["memory"] == f"{POD_MEMORY_OVERHEAD_MIB}Mi"
                    container, = workload["spec"]["containers"]
                    assert container["resources"]["limits"]["memory"] == f"{WORKLOAD_MEMORY_MIB}Mi"
                    node("test", "-d", f'/run/kata/{witness["sandboxId"]}')
                    node("test", "-e", f'/proc/{witness["qemuPid"]}/stat')
                    qemu_args = node("cat", f'/proc/{witness["qemuPid"]}/cmdline').split("\0")
                    vm_memory = WORKLOAD_MEMORY_MIB + VM_MEMORY_OVERHEAD_MIB
                    assert qemu_args[qemu_args.index("-m") + 1] == f"{vm_memory}M"
                    agent_evidence = verify_guest_supervisor(k, name, workload)
                    routed_agent = verify_agent_exchange(request, uid, until)

                # Stop the Operator before deletion. Its replacement must use
                # the durable VM witness and remove only the original Pod.
                k("-n", NAMESPACE, "delete", "pod", name, "--wait=false")
                with operator_process(operator, profile, operator_creds, registered, logs) as controller:
                    until(lambda: controller.poll() is None and phase("collected"), 160,
                          "restarted Operator could not confirm original Kata teardown")
                    collected = get("podallocation")["status"]
                    assert collected["podUid"] == uid and collected["kataBinding"] == bound
                    assert collected["kataCollection"] == "native" and not get("pod")
                    assert not json.loads(node("crictl", "pods", "--label",
                                               f"io.kubernetes.pod.uid={uid}", "-o", "json")).get("items")
                    node("test", "!", "-e", f'/run/kata/{witness["sandboxId"]}')
                    until(lambda: get("podallocation").get("metadata", {}).get("finalizers") == [RECEIPT],
                          20, "the original native receipt was not retained for the control writer")
                    write("delete", "podallocation", name, "--wait=false")
                    deleted = get("podallocation")["metadata"]
                    assert deleted["deletionTimestamp"] and deleted["uid"] == allocation["metadata"]["uid"]
                    write("patch", "podallocation", name, "--type=merge", "-p", json.dumps({
                        "metadata": {"uid": deleted["uid"], "resourceVersion": deleted["resourceVersion"],
                                     "finalizers": []},
                    }))
                    until(lambda: not get("podallocation"), 20, "acknowledged Kata allocation still exists")
                    public = {}
                    if gateway:
                        writer_gateway = root / "gateway-writer.json"
                        writer_gateway.write_text(json.dumps(credential(
                            cluster, f"goldenhoop-control-{installation.hex}", kube_cluster,
                        )), encoding="utf-8")
                        public["publicGateway"] = gateway.verify(cluster, NAMESPACE, workload_image, {
                            "isolation": "kata", "scope": str(profile), "writerKubeconfig": str(writer_gateway),
                            "readerKubeconfig": str(client_credentials), "journalUrlFile": str(gateway.postgres_file),
                            "routes": str(client_routes), "nodeCa": str(ca), "certificate": str(controller_cert),
                            "key": str(controller_key),
                        })
                    return {
                        "originalPodUid": uid, "admissionReadyBeforeAllocation": True,
                        "unregisteredControllerHeld": True,
                        "originalWorkloadConfirmed": True, "collectedAfterOperatorRestart": True,
                        "originalControlReceiptAcknowledged": True,
                        "workloadMemoryLimitMiB": WORKLOAD_MEMORY_MIB, "qemuGuestMemoryMiB": vm_memory,
                        "supervisedAgent": agent_evidence,
                        "nodeAgentRoute": {**routed_agent, "heldInitRefused": True},
                        "runtimeId": witness["runtimeId"], "sandboxId": witness["sandboxId"],
                        **public,
                        **installed,
                    }
            except Exception:
                if logs.is_file():
                    print(logs.read_text(encoding="utf-8")[-6000:], flush=True)
                print(k("-n", NAMESPACE, "get", "pods,podallocations", "-o", "wide"), flush=True)
                raise
            finally:
                try:
                    if worker.poll() is None:
                        pid = node("cat", pidfile)
                        assert pid.isdecimal() and int(pid) > 1
                        node("sh", "-ec", 'test "$(readlink "/proc/$1/exe")" = "$2"; kill -TERM "$1"',
                             "worker", pid, node_binary)
                finally:
                    try:
                        _, errors = worker.communicate(timeout=12)
                    except subprocess.TimeoutExpired:
                        worker.kill()
                        _, errors = worker.communicate(timeout=5)
                    if errors:
                        print(errors[-3000:], flush=True)
