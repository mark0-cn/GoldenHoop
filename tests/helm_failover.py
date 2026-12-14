"""Helm acceptance using only the disposable K3s installation created by this CI job."""
from contextlib import ExitStack
import hashlib
import ipaddress
import json
import os
from pathlib import Path
import re
import select
import socket
import socketserver
import ssl
import subprocess
import tempfile
import threading
import time
from urllib.parse import urlsplit
from uuid import UUID, uuid4

from installer_bootstrap_contract import (
    K3S, NODE_SOCKET, k, output, remove_cni_namespaces, run, selected_state, wait_for_cri_collection,
)

ROOT = Path(__file__).resolve().parents[1]
PROXY = "docker.io/library/haproxy@sha256:12f5bd5226e570b7f600a3569406c1a53b000e2359d163d5960b357b92918e82"
KUBECONFIG = K3S / "installation-kubeconfig.json"
KUBECTL = [K3S / "kubectl", "--kubeconfig", KUBECONFIG, "--context", "default"]
CTR = [K3S / "ctr", "--address", NODE_SOCKET, "--namespace", "k8s.io"]


def wait(probe, message, seconds=180):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        value = probe()
        if value:
            return value
        time.sleep(2)
    raise AssertionError(message)


def control_image(stack, temp, state, identity):
    tag = "docker.io/library/gh-helm-drill:" + identity
    archive = temp / "control.tar"
    image = output("docker", "build", "--quiet", "--label", "goldenhoop.helm-drill=" + identity,
                   "--tag", tag, "-f", ROOT / "packaging/helm/Dockerfile", state / "bundle", timeout=400)
    assert re.fullmatch(r"sha256:[0-9a-f]{64}", image)
    assert output("docker", "inspect", "--format", '{{index .Config.Labels "goldenhoop.helm-drill"}}', tag) == identity
    stack.callback(run, "docker", "image", "rm", "--no-prune", tag)
    run("docker", "image", "save", "-o", archive, tag, timeout=120)
    run(*CTR, "images", "import", "--platform", "linux/amd64", archive, timeout=180)
    stack.callback(run, *CTR, "images", "rm", tag)
    digest, = [row.split()[2] for row in output(*CTR, "images", "ls").splitlines()
               if row.split() and row.split()[0] == tag]
    assert re.fullmatch(r"sha256:[0-9a-f]{64}", digest)
    reference = tag.rsplit(":", 1)[0] + "@" + digest
    run(*CTR, "images", "tag", tag, reference)
    stack.callback(run, *CTR, "images", "rm", reference)
    assert json.loads(output(K3S / "crictl", "inspecti", reference))["status"]["id"] == image
    return reference


def tls_keys(directory, hostname, peer):
    ca, key, cert = directory / "ca.crt", directory / "server.key", directory / "server.crt"
    run("openssl", "req", "-newkey", "rsa:2048", "-nodes", "-x509", "-days", "1",
        "-subj", "/CN=Temporary Helm CA", "-out", ca, "-keyout", directory / "ca.key")
    run("openssl", "req", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=helm-drill",
        "-out", directory / "csr", "-keyout", key)
    extensions = directory / "extensions"
    extensions.write_text(f"subjectAltName=DNS:{hostname},DNS:{peer},DNS:fixture.local\n"
                          "extendedKeyUsage=serverAuth,clientAuth\n")
    run("openssl", "x509", "-req", "-in", directory / "csr", "-CA", ca, "-CAkey",
        directory / "ca.key", "-set_serial", "0x" + uuid4().hex, "-days", "1", "-extfile",
        extensions, "-out", cert)
    server = directory / "server.pem"
    server.write_bytes(cert.read_bytes() + key.read_bytes())
    return ca, server


class Tunnel(socketserver.BaseRequestHandler):
    """Keep the installer's three loopback endpoints private, including their original addresses."""

    def handle(self):
        self.request.settimeout(10)
        try:
            with self.server.context.wrap_socket(self.request, server_side=True) as peer:
                with socket.create_connection(("127.0.0.1", self.server.destination), 10) as local:
                    while True:
                        readable = [peer] if peer.pending() else select.select([peer, local], [], [], 60)[0]
                        if not readable:
                            continue
                        for source in readable:
                            data = source.recv(65536)
                            if not data:
                                return
                            (local if source is peer else peer).sendall(data)
        except OSError:
            # Fault injection explicitly closes the private node route.
            return


def attach_fixture(stack, directory, ports, ca, server):
    """Only the CI post-renderer adds TCP listeners for the installer's loopback services."""
    bridges = json.loads(output("ip", "-j", "-4", "address", "show", "dev", "cni0"))
    address, = [item["local"] for bridge in bridges for item in bridge["addr_info"] if item["family"] == "inet"]
    assert ipaddress.ip_address(address).is_private
    context = ssl.create_default_context(ssl.Purpose.CLIENT_AUTH, cafile=ca)
    context.load_cert_chain(server)
    context.verify_mode = ssl.CERT_REQUIRED
    additions = []
    for port in ports:
        assert 1024 <= port <= 65535
        listener = stack.enter_context(socketserver.ThreadingTCPServer((address, 0), Tunnel))
        listener.daemon_threads = True
        listener.context = context
        listener.destination = port
        threading.Thread(target=listener.serve_forever, daemon=True).start()
        stack.callback(listener.shutdown)
        additions.append(f"listen fixture-{port}\n  mode tcp\n"
                         f"  bind 127.0.0.1:{port}\n  timeout client 1h\n  timeout server 1h\n"
                         f"  server host {address}:{listener.server_address[1]} ssl verify required "
                         "ca-file /tls/ca.crt crt /tls/server.pem verifyhost fixture.local\n")
    renderer = directory / "fixture"
    renderer.write_text(
        "#!/usr/bin/python3 -I\nimport sys, yaml\n"
        "resources=list(yaml.safe_load_all(sys.stdin))\n"
        "gateway,=[r for r in resources if r and r['kind']=='ConfigMap' and 'haproxy.cfg' in r['data']]\n"
        f"gateway['data']['haproxy.cfg']+={repr(chr(10)+chr(10).join(additions))}\n"
        "yaml.safe_dump_all(resources,sys.stdout,explicit_start=True)\n")
    renderer.chmod(0o700)
    return renderer


def provision(stack, directory, namespace, state, host, peer):
    ca, server = tls_keys(directory, host, peer)

    def secret(name, values):
        doc = {"apiVersion": "v1", "kind": "Secret", "metadata": {"name": name, "namespace": namespace},
               "stringData": values}
        run(*KUBECTL, "create", "-f", "-", data=json.dumps(doc).encode())

    service = json.loads((state / "service.json").read_bytes())
    worker = json.loads((state / "worker.json").read_bytes())
    routes = json.loads(Path(worker["routes"]).read_bytes())
    metadata = Path(service["metadataUrlFile"]).read_text().strip()
    endpoints = [urlsplit(metadata), urlsplit(service["s3Endpoint"]), urlsplit("//" + routes[0]["address"])]
    assert all(endpoint.hostname == "127.0.0.1" for endpoint in endpoints)
    renderer = attach_fixture(stack, directory, [url.port for url in endpoints], ca, server)
    secret("goldenhoop-gateway", {"server.pem": server.read_text(), "ca.crt": ca.read_text()})
    secret("goldenhoop-api", {"api-token": Path(service["tokenFile"]).read_text().strip(), "metadata-url": metadata})
    secret("goldenhoop-s3", {"endpoint": service["s3Endpoint"], "bucket": service["s3Bucket"],
                              "region": service["s3Region"], "access-key": Path(service["s3AccessKeyFile"]).read_text().strip(),
                              "secret-key": Path(service["s3SecretKeyFile"]).read_text().strip()})
    data = {"metadata-url": metadata}
    for key in ("scope", "writerKubeconfig", "readerKubeconfig", "journalUrlFile", "routes", "nodeCa", "certificate", "key"):
        file = Path(worker[key])
        value = file.read_text()
        if key.endswith("Kubeconfig"):
            config = json.loads(value)
            config["clusters"][0]["cluster"]["server"] = "https://kubernetes.default.svc:443"
            value = json.dumps(config)
        data[file.name] = value
        worker[key] = "/private/" + file.name
    data["worker.json"] = json.dumps(worker)
    secret("goldenhoop-worker", data)
    secret("invalid-worker", {**data, "worker.json": "{}"})
    return renderer, ca, worker["podPidLimit"]


def exercise(assets, workload_namespace, *, timings=None):
    if timings is None:
        timings = {}

    def elapsed(start):
        return round((time.perf_counter() - start) * 1000, 3)

    assert os.environ["GITHUB_ACTIONS"] == "true" and os.environ["GH_TEST_RUNNER"] == "github-hosted"
    assert re.fullmatch(r"gh-k3s-[a-f0-9]{8}", workload_namespace)
    state, installed = selected_state(workload_namespace)
    assert installed["mode"] == "k3s"
    assert installed["namespace_uid"] == k("get", "ns", workload_namespace, "-o", "jsonpath={.metadata.uid}")
    assert installed["cluster"]["cluster_uid"] == k("get", "ns", "kube-system", "-o", "jsonpath={.metadata.uid}")
    owner = json.loads((state / "owner.json").read_bytes())["owner"]
    assert re.fullmatch(r"[a-f0-9]{16}", owner) and installed["service"] == f"goldenhoop-{owner}-service.service"
    node = f"goldenhoop-{owner}-node.service"
    operator = f"goldenhoop-{owner}-operator.service"
    chart, = assets.glob("goldenhoop-[0-9]*.tgz")
    identity = uuid4().hex[:12]
    namespace = "gh-ha-" + identity
    service = "drill-gh"
    name = f"{service}.{namespace}.svc.cluster.local"
    peer = f"{service}-peer.{namespace}.svc.cluster.local"
    helm = ["helm", "--kubeconfig", KUBECONFIG, "--kube-context", "default", "-n", namespace]
    kube = [*KUBECTL, "-n", namespace]

    def active():
        pods = json.loads(output(*kube, "get", "pods", "-l", "app.kubernetes.io/instance=" + service, "-o", "json"))
        owners = []
        for pod in pods["items"]:
            if pod["metadata"].get("deletionTimestamp"):
                continue
            if run(*kube, "exec", pod["metadata"]["name"], "-c", "worker", "--", "test", "-s",
                   "/run/ownership/active-worker", check=False, timeout=15).returncode == 0:
                owners.append(pod["metadata"])
        assert len(owners) <= 1, "multiple Pods claim worker ownership"
        return owners[0] if owners else None

    with ExitStack() as stack:
        temp = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="gh-ha-", dir=state)))
        print("Helm: verifying control image and private installation identity", flush=True)
        image = control_image(stack, temp, state, identity)
        ns_uid = k("create", "namespace", namespace, "-o", "jsonpath={.metadata.uid}")
        assert str(UUID(ns_uid)) == ns_uid
        stack.callback(clean_namespace, namespace, ns_uid)
        renderer, ca, pids = provision(stack, temp, namespace, state, name, peer)
        run("systemctl", "stop", installed["service"], timeout=100)
        assert output("systemctl", "show", installed["service"], "-p", "ActiveState", "--value") == "inactive"
        arguments = ["drill", chart, "--set-string", "image=" + image, "--set-string", "proxyImage=" + PROXY,
                     "--post-renderer", renderer, "--atomic", "--wait"]
        print("Helm: installing packaged chart with both replicas", flush=True)
        try:
            run(*helm, "upgrade", "--install", *arguments, "--timeout", "9m", timeout=630)
        except subprocess.CalledProcessError as error:
            print("Helm failed:", error.stderr.decode(errors="replace")[-500:], flush=True)
            raise
        stack.callback(run, *helm, "uninstall", "drill", "--wait", "--timeout", "3m", timeout=210)
        assert output(*kube, "get", "deployment", service, "-o", "jsonpath={.status.readyReplicas}") == "2"
        wait(lambda: output(*kube, "get", "pdb", service, "-o", "jsonpath={.status.disruptionsAllowed}") == "1",
             "PDB not active")
        primary = wait(active, "no current worker")
        ip = output(*kube, "get", "service", service, "-o", "jsonpath={.spec.clusterIP}")
        assert ipaddress.ip_address(ip).is_private
        token = Path(installed["token_file"]).read_text().strip()

        def api(path, method="GET", data=None, key=None):
            headers = ["Authorization: Bearer " + token, "Accept: application/json"]
            if method != "GET":
                headers.append("Idempotency-Key: " + (key or str(uuid4())))
            command = ["curl", "--noproxy", "*", "--resolve", f"{name}:443:{ip}", "--cacert", ca,
                       "--silent", "--show-error", "--fail", "--max-time", "12", "-X", method,
                       "-H", "@-", "https://" + name + path]
            if data is not None:
                headers.append("Content-Type: application/json")
                command.extend(["--data-binary", json.dumps(data)])
            result = run(*command, data=("\n".join(headers) + "\n").encode(), timeout=15)
            if path == "/metrics":
                return result.stdout
            return json.loads(result.stdout)

        def healthy():
            try:
                health = api("/healthz")
            except subprocess.CalledProcessError:
                return False
            assert health["installation_id"] == installed["installation_id"]
            return health["worker_ready"]

        wait(healthy, "gateway did not route to the original installation")
        print("Helm: submitting an invalid candidate and verifying atomic rollback", flush=True)
        rollback = time.perf_counter()
        wrong = run(*helm, "upgrade", *arguments, "--set-string", "workerSecret=invalid-worker",
                    "--timeout", "60s", check=False, timeout=160)
        assert wrong.returncode != 0, "incompatible standby configuration reached Ready"
        history = json.loads(output(*helm, "history", "drill", "--output", "json"))
        assert history[-2]["status"] == "failed" and history[-1]["status"] == "deployed"
        assert "rollback" in history[-1]["description"].lower()
        assert output(*kube, "get", "deployment", service, "-o", "jsonpath={.status.readyReplicas}") == "2"
        assert wait(active, "rollback lost the primary")["uid"] == primary["uid"]
        assert healthy()
        timings["rollback_ms"] = elapsed(rollback)

        spec = {"profile": "kubernetes-gvisor", "image": installed["agent"], "ttl_seconds": 1200,
                "resources": {"cpu_millis": 250, "memory_bytes": 384 * 1024**2, "pids": pids}}
        admission_key = str(uuid4())
        created = api("/v1/sandboxes", "POST", spec, admission_key)
        sandbox = str(UUID(created["sandbox"]["id"]))
        path = "/v1/sandboxes/" + sandbox
        pod_uid = None

        def workload_uid():
            pods = json.loads(k("get", "pod", "-n", workload_namespace, "-l",
                                "goldenhoop.io/sandbox=" + sandbox, "-o", "json"))["items"]
            pod, = pods
            assert pod["spec"]["nodeName"] == installed["node"]
            assert pod["spec"]["runtimeClassName"] == installed["runtime_class"]
            return str(UUID(pod["metadata"]["uid"]))

        try:
            wait(lambda: api(path)["state"] == "running", "workload did not start")
            pod_uid = workload_uid()
            print("Helm: retiring the owning Pod and checking the original sandbox", flush=True)
            options = {"apiVersion": "v1", "kind": "DeleteOptions", "preconditions": {"uid": primary["uid"]}}
            failover = time.perf_counter()
            run(*kube, "delete", "--raw", f"/api/v1/namespaces/{namespace}/pods/{primary['name']}",
                "-f", "-", data=json.dumps(options).encode())
            replacement = wait(lambda: (p if (p := active()) and p["uid"] != primary["uid"] else None),
                               "standby did not acquire PostgreSQL ownership", 420)
            timings["election_ms"] = elapsed(failover)
            wait(healthy, "gateway did not switch to the standby")
            assert api("/v1/sandboxes", "POST", spec, admission_key)["sandbox"]["id"] == sandbox
            assert workload_uid() == pod_uid
            assert api(path)["state"] == "running"
            timings["failover_ms"] = elapsed(failover)
            command = {"argv": ["/bin/sh", "-ec", "test -r /proc/gvisor/kernel_is_gvisor; "
                                "echo started >> /workspace/once; sleep 12; test $(wc -l < /workspace/once) -eq 1"]}
            command_key = str(uuid4())
            execution = api(path + "/commands", "POST", command, command_key)
            execution_id = str(UUID(execution["id"]))
            execution_path = "/v1/executions/" + execution_id
            wait(lambda: api(execution_path)["state"] == "running", "command did not start", 45)
            print("Helm: disconnecting the private node route during a running command", flush=True)
            interrupted = time.perf_counter()
            try:
                run("systemctl", "stop", node, timeout=95)
                assert output("systemctl", "show", node, "-p", "ActiveState", "--value") == "inactive"
                time.sleep(5)
                assert workload_uid() == pod_uid
                assert api(path + "/commands", "POST", command, command_key)["id"] == execution_id
            finally:
                # The installer declares Requires=<node> on the operator unit.
                # Stopping the node also stops its operator. Start both so the
                # original allocation can be reconciled and collected.
                reconnect = time.perf_counter()
                run("systemctl", "start", node, operator, timeout=95)
                for unit in (node, operator):
                    assert output("systemctl", "is-active", unit) == "active"
            wait(lambda: api(execution_path)["state"] == "succeeded", "original execution not recovered", 120)
            settled = api(execution_path)
            assert settled["exit_code"] == 0 and settled["cleanup"] == "complete"
            timings["route_recovery_ms"] = elapsed(reconnect)
            timings["interrupted_command_ms"] = elapsed(interrupted)
            assert workload_uid() == pod_uid
            assert b"goldenhoop_worker_ready 1\n" in api("/metrics")
        finally:
            cleanup = time.perf_counter()
            api(path, "DELETE")
            wait(lambda: api(path)["cleanup"] == "complete", "sandbox cleanup unconfirmed")
            if pod_uid:
                assert wait_for_cri_collection(workload_namespace, pod_uid)[-1] == "absent"
            timings["workload_cleanup_ms"] = elapsed(cleanup)
        print("Helm: verified old and new worker identity, execution continuity and CRI cleanup", flush=True)
    assert not k("get", "ns", namespace, "--ignore-not-found", "-o", "name")
    return {"ready_replicas": 2, "primary_changed": True, "atomic_rollback": True,
            "node_route_recovered": True, "original_pod_preserved": True, "namespace_removed": True,
            "cleanup": "complete", "primary_uid": primary["uid"], "replacement_uid": replacement["uid"],
            "sandbox_id": sandbox, "workload_uid": pod_uid, "execution_id": execution_id,
            "chart_sha256": hashlib.sha256(chart.read_bytes()).hexdigest(), "image": image}


def clean_namespace(namespace, uid):
    assert not remove_cni_namespaces({namespace: uid}), "Helm fixture namespace cleanup failed"
