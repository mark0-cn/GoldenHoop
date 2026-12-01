"""Drive a scheduled Firecracker guest through the shipped API and worker."""
from base64 import b64decode, b64encode
from hashlib import sha256
import json
import os
from pathlib import Path
from socket import create_connection, socket
import subprocess
import time
from types import SimpleNamespace
from urllib.request import Request
from uuid import UUID, uuid4

from api_contract import ApiFailure
from postgres_metadata_contract import Contract as PostgresContract


PROFILE = "kubernetes-firecracker"
NAMESPACE = "node-vm-public"
POOL = "hardware"
TLS_NAME = "firecracker-worker.fixture"
SCHEMA = Path(__file__).resolve().parents[1] / "crates/kubernetes/src/node_vm/native/journal-v1.sql"
MIB = 1024 * 1024


def kubernetes_identities(k, root, node, installation, holder_image, bundle=None, kubeconfig=None, context=None):
    namespace = {
        "apiVersion": "v1", "kind": "Namespace",
        "metadata": {"name": NAMESPACE, "labels": {"pod-security.kubernetes.io/enforce": "restricted"}},
    }
    namespace_path = root / "namespace.json"
    namespace_path.write_text(json.dumps(namespace), encoding="utf-8")
    namespace_uid = json.loads(k("create", "-f", str(namespace_path), "-o", "json"))["metadata"]["uid"]
    node_uid = json.loads(k("get", "node", node, "-o", "json"))["metadata"]["uid"]
    k("label", "node", node, f"goldenhoop.io.node-restriction.kubernetes.io/firecracker-pool={POOL}")
    scope = root / "scope.json"
    scope.write_text(json.dumps({
        "namespace": NAMESPACE, "namespaceUid": namespace_uid, "installation": installation,
        "pool": POOL, "reservationImage": holder_image, "eligibleNodes": {node: node_uid},
    }), encoding="utf-8")
    installed = None
    identities = [("node-reader", ["get"]), ("controller-writer", ["get", "create", "delete", "patch"])]
    if bundle:
        installed = bundle.apply_scope("firecracker", scope, kubeconfig, context)
        compact = UUID(installation).hex
        identities = [(f"goldenhoop-vm-reader-{compact}", None), (f"goldenhoop-vm-writer-{compact}", None)]
    (cluster,) = json.loads(k("config", "view", "--minify", "--raw", "-o", "json"))["clusters"]
    paths = []
    for identity, pod_verbs in identities:
        if pod_verbs is not None:
            subject = {"kind": "ServiceAccount", "name": identity, "namespace": NAMESPACE}
            role = {
                "apiVersion": "rbac.authorization.k8s.io/v1", "kind": "Role",
                "metadata": {"name": identity, "namespace": NAMESPACE},
                "rules": [{"apiGroups": [""], "resources": ["pods"], "verbs": pod_verbs}],
            }
            nodes = [{"apiGroups": [""], "resources": ["nodes"], "resourceNames": [node], "verbs": ["get"]}]
            namespace_read = [{"apiGroups": [""], "resources": ["namespaces"], "resourceNames": [NAMESPACE],
                               "verbs": ["get"]}]
            cluster_role = {
                **role, "kind": "ClusterRole", "metadata": {"name": identity},
                "rules": namespace_read + (nodes if identity == "node-reader" else []),
            }

            bindings = [{"apiVersion": target["apiVersion"], "metadata": target["metadata"],
                         "kind": kind, "subjects": [subject],
                         "roleRef": {"apiGroup": "rbac.authorization.k8s.io", "kind": target["kind"], "name": identity}}
                        for kind, target in [("RoleBinding", role), ("ClusterRoleBinding", cluster_role)]]
            manifest = root / f"{identity}-rbac.json"
            manifest.write_text(json.dumps({
                "apiVersion": "v1", "kind": "List",
                "items": [{"apiVersion": "v1", "kind": "ServiceAccount",
                           "metadata": {"name": identity, "namespace": NAMESPACE}},
                          role, cluster_role, *bindings],
            }), encoding="utf-8")
            k("create", "-f", str(manifest))
        token = k("-n", NAMESPACE, "create", "token", identity, "--duration=30m")
        config = root / f"{identity}.kubeconfig"
        with open(config, "x", encoding="utf-8", opener=_private) as out:
            json.dump({
                "apiVersion": "v1", "kind": "Config", "clusters": [cluster],
                "contexts": [{"name": "fixture", "context": {"cluster": cluster["name"], "user": identity}}],
                "current-context": "fixture", "users": [{"name": identity, "user": {"token": token}}],
            }, out)
        paths.append(config)
    return scope, node_uid, *paths, installed


def _private(path, flags):
    return os.open(path, flags | getattr(os, "O_NOFOLLOW", 0), 0o600)


def certificate(root, name, purpose, run):
    key, csr, cert = (root / f"{name}.{suffix}" for suffix in ("key", "csr", "crt"))
    extension = root / f"{name}.cfg"
    extension.write_text(f"extendedKeyUsage={purpose}\n"
                         + (f"subjectAltName=DNS:{TLS_NAME}\n" if purpose == "serverAuth" else ""),
                         encoding="utf-8")
    run(["openssl", "req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
         "-nodes", "-subj", f"/CN={name}", "-keyout", str(key), "-out", str(csr)])
    run(["openssl", "x509", "-req", "-in", str(csr), "-CA", str(root / "ca.crt"),
         "-CAkey", str(root / "ca.key"), "-set_serial", str(uuid4().int >> 1), "-days", "1",
         "-extfile", str(extension), "-out", str(cert)])
    der = subprocess.check_output(["openssl", "x509", "-in", str(cert), "-outform", "der"], timeout=10)
    return cert, key, sha256(der).hexdigest()


class FirecrackerGateway(PostgresContract):
    def __init__(self, binary, work, bundle=None):
        super().__init__(SimpleNamespace(binary=binary, work_dir=work))
        self.kubernetes_config = self.root / "firecracker-gateway.json"
        self.bundle = bundle
        self.schema = bundle.file("sql/node-vm-journal-v1.sql") if bundle else SCHEMA

    def prepare(self):
        self.start_backends()
        journal = self.schema.read_bytes()
        self.pg.query(journal.decode("utf-8"))
        self.applied_journal_sha256 = sha256(journal).hexdigest()
        self.launch_pg("api")

    def worker_arguments(self):
        return ["--runtime", "kubernetes", "--kubernetes-config", str(self.kubernetes_config)]

    def observe(self, path, predicate, timeout):
        deadline, last = time.monotonic() + timeout, None
        while time.monotonic() < deadline:
            last = self.request("GET", path)
            if predicate(last):
                return last
            time.sleep(.25)
        raise AssertionError(f"{path} did not reach the required state: {last}")

    def events(self, execution):
        request = Request(self.base + f"/v1/executions/{execution}/events",
                          headers={"authorization": f"Bearer {self.token}"})
        with self.client.open(request, timeout=25) as response:
            raw = response.read(1_048_577)
        assert len(raw) <= 1_048_576
        return [json.loads(line[6:]) for line in raw.splitlines() if line.startswith(b"data: ")]

    def connect_node(self, k, run, node, node_binary, native, cfg, holder_image, kubeconfig=None, context=None):
        scope, node_uid, reader, writer, self.bundle_installation = kubernetes_identities(
            k, self.root, node, self.installation, holder_image, self.bundle, kubeconfig, context,
        )
        ca, ca_key = self.root / "ca.crt", self.root / "ca.key"
        run(["openssl", "req", "-new", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
             "-nodes", "-subj", "/CN=GoldenHoop Firecracker fixture", "-days", "1",
             "-keyout", str(ca_key), "-out", str(ca)])
        node_cert, node_key, node_pin = certificate(self.root, "firecracker-node", "serverAuth", run)
        control_cert, control_key, control_pin = certificate(self.root, "gateway", "clientAuth", run)
        with socket() as listener:
            listener.bind(("127.0.0.1", 0))
            port = listener.getsockname()[1]
        endpoint = f"127.0.0.1:{port}"
        routes = self.root / "routes.json"
        routes.write_text(json.dumps([{
            "node": node, "address": endpoint, "tlsName": TLS_NAME, "certificateSha256": node_pin,
        }]), encoding="utf-8")
        self.kubernetes_config.write_text(json.dumps({
            "isolation": "firecracker", "scope": str(scope), "writerKubeconfig": str(writer),
            "readerKubeconfig": str(reader), "journalUrlFile": str(self.postgres_file),
            "routes": str(routes), "nodeCa": str(ca), "certificate": str(control_cert), "key": str(control_key),
            "image": cfg["image"], "maxResources": cfg["max_resources"], "maxTtlSeconds": cfg["max_ttl_seconds"],
        }), encoding="utf-8")
        log = self.root / "node.log"
        with log.open("wb") as stream:
            self.processes["node"] = subprocess.Popen([
                str(node_binary), "--node", node, "--node-uid", node_uid, "--scope", str(scope),
                "--kubernetes-reader-kubeconfig", str(reader), "--firecracker-config", str(native),
                "--postgres-url-file", str(self.postgres_file), "--listen", endpoint,
                "--controller-ca", str(ca), "--controller-certificate-sha256", control_pin,
                "--certificate", str(node_cert), "--key", str(node_key),
            ], stdin=subprocess.DEVNULL, stdout=stream, stderr=subprocess.STDOUT)
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            assert self.processes["node"].poll() is None, log.read_text(encoding="utf-8")[-2500:]
            try:
                with create_connection(("127.0.0.1", port), timeout=.25):
                    return
            except OSError:
                time.sleep(.1)
        raise AssertionError("the original Firecracker node route did not listen")

    def worker_ready(self):
        log = self.launch_pg("worker", startup_timeout=345)
        (profile,) = self.request("GET", "/v1/profiles")
        assert profile["id"] == PROFILE and profile["isolation"] == "firecracker", profile
        assert profile["placement"] == "kubernetes" and profile["availability"] == "available", profile
        assert set(profile["capabilities"]) == {"commands", "files", "artifacts", "network_isolation"}, profile
        return log

    def wait_success(self, operation, timeout=150):
        settled = self.observe(f"/v1/operations/{operation}",
                               lambda result: result["state"] in ("succeeded", "failed", "cancelled"), timeout)
        assert settled["state"] == "succeeded", settled

    def create_guest(self, cfg, ttl):
        body = {"profile": PROFILE, "image": cfg["image"], "ttl_seconds": ttl,
                "resources": {"cpu_millis": 500, "memory_bytes": 384 * MIB, "pids": 96}}
        key = uuid4().hex
        result = self.request("POST", "/v1/sandboxes", body, key)
        self.wait_success(result["operation"]["id"])
        return result, key, body

    def reservation(self, sandbox):
        sandbox = UUID(sandbox)
        install = UUID(self.installation)
        rows = self.pg.query(
            "SELECT r.submission_id, r.pod_uid, r.phase, COALESCE(b.phase,''), b.collection IS NOT NULL, "
            "COALESCE(b.handle->>'backend_ref','') "
            "FROM goldenhoop_kube_firecracker_requests_v1 r "
            "LEFT JOIN goldenhoop_kube_firecracker_boots_v1 b USING (installation_id,sandbox_id,submission_id) "
            f"WHERE r.installation_id='{install}' AND r.sandbox_id='{sandbox}'"
        ).splitlines()
        (row,) = rows
        return row.split("|")

    def verify(self, k, run, node, cfg, manager):
        worker_log = self.worker_ready()

        def running(identity):
            submission, pod_uid, request, vm, collected, handle = self.reservation(identity)
            assert (request, vm, collected) == ("recorded", "ready", "f")
            name = "ghvm-" + UUID(submission).hex
            pod = json.loads(k("-n", NAMESPACE, "get", "pod", name, "-o", "json"))
            assert pod["metadata"]["uid"] == pod_uid
            native = json.loads((manager.root / "records" / f"{submission}.json").read_bytes())
            owner = native["owner"]
            assert owner["sandbox_id"] == submission
            assert handle == f'fc1:{self.installation}:{owner["generation"]}'
            sample = manager.observe(native)
            assert all(sample["paths"].values())
            assert set(sample["processes"]) == {"process", "supervisor"}
            assert all(actor["identity_start_matches"] for actor in sample["processes"].values())
            return name, pod_uid, submission, native

        def gone(identity, original):
            name, uid, submission, native = original
            assert self.reservation(identity)[:5] == [submission, uid, "released", "closed", "t"]
            settled = json.loads((manager.root / "records" / f"{submission}.json").read_bytes())
            assert settled["phase"] == "collected" and settled["owner"] == native["owner"]
            assert not k("-n", NAMESPACE, "get", "pod", name, "--ignore-not-found")
            sample = manager.observe(native)
            assert not any(sample["paths"].values())
            assert set(sample["processes"]) == {"process", "supervisor"}
            assert not any(actor.get("identity_start_matches", actor["present"]) for actor in sample["processes"].values())
            until = time.monotonic() + 60
            while time.monotonic() < until:
                remaining = json.loads(run(["docker", "exec", node, "crictl", "pods",
                                            "--label", f"io.kubernetes.pod.uid={uid}", "-o", "json"]))
                if not remaining.get("items"):
                    return
                time.sleep(.5)
            raise AssertionError(f"original reservation's CRI sandbox still exists: {uid}")

        created, create_key, body = self.create_guest(cfg, cfg["max_ttl_seconds"])
        identity = created["sandbox"]["id"]
        sandbox = f"/v1/sandboxes/{identity}"
        original = running(identity)
        payload = bytes(range(256)) * 128
        self.request("PUT", f"{sandbox}/files", {"path": "result.bin", "data_base64": b64encode(payload).decode()})
        captured = self.request("POST", f"{sandbox}/artifacts", {"path": "result.bin"}, uuid4().hex)
        self.wait_success(captured["operation"]["id"])
        artifact_path = f'/v1/artifacts/{captured["artifact"]["id"]}'
        script = (
            "from pathlib import Path\nfrom time import sleep\n"
            "assert set(p.name for p in Path('/sys/class/net').iterdir()) <= {'lo'}\n"
            "root=Path('/workspace')\n(root/'entered').write_text('entered')\n"
            "while not (root/'release').exists(): sleep(.05)\n"
            "with (root/'marker.txt').open('a') as marker: marker.write('once\\n')\n"
            "print('firecracker-api')\n"
        )
        guest_assets = {}
        if self.bundle:
            guest_assets = {path: self.bundle.file_hashes[name] for path, name in (
                ("/usr/local/bin/goldenhoop-agent", "bin/goldenhoop-agent"),
                ("/sbin/goldenhoop-init", "bin/goldenhoop-init"),
                ("/etc/goldenhoop/guest.json", "config/microvm-guest.json"),
            )}
            script = ("from hashlib import sha256\nfrom pathlib import Path\n"
                      f"for path, expected in {guest_assets!r}.items():\n"
                      "    assert sha256(Path(path).read_bytes()).hexdigest() == expected, path\n"
                      + script)
        execution = self.request("POST", f"{sandbox}/commands",
                                 {"argv": ["python3", "-c", script], "timeout_seconds": 240}, uuid4().hex)
        run_path = f'/v1/executions/{execution["id"]}'
        self.observe(run_path, lambda value: value["state"] == "running", 35)
        until = time.monotonic() + 30
        while time.monotonic() < until:
            try:
                entered = self.request("GET", f"{sandbox}/files?path=entered")
            except ApiFailure as error:
                if error.error["code"] != "not_found":
                    raise
                time.sleep(.25)
            else:
                assert b64decode(entered["data_base64"]) == b"entered"
                break
        else:
            raise AssertionError("original command did not enter before the worker session was lost")
        self.pg.lose_worker_session()
        assert self.processes["worker"].wait(timeout=18) != 0
        assert "PostgreSQL worker session lost" in worker_log.read_text(encoding="utf-8")
        self.worker_ready()
        self.request("PUT", f"{sandbox}/files", {"path": "release", "data_base64": "cmVsZWFzZQ=="})
        completed = self.observe(run_path, lambda value: value["finished_at"] is not None, 90)
        assert (completed["state"], completed["exit_code"], completed["cleanup"]) == ("succeeded", 0, "complete")
        after = running(identity)
        assert after[:3] == original[:3]
        for actor in ("process", "supervisor"):
            assert original[3][actor] == after[3][actor]
        marker = self.request("GET", f"{sandbox}/files?path=marker.txt")
        assert b64decode(marker["data_base64"]) == b"once\n"
        history = self.events(execution["id"])
        output = b"".join(b64decode(e["data"]["data"]) for e in history if e["kind"] == "stdout")
        assert output == b"firecracker-api\n" and sum(e["kind"] == "completed" for e in history) == 1
        self.stop("api")
        self.launch_pg("api", use_environment=True)
        replay = self.request("POST", "/v1/sandboxes", body, create_key)
        assert (replay["sandbox"]["id"], replay["operation"]["id"]) == (identity, created["operation"]["id"])
        self.wait_success(self.request("DELETE", sandbox, key=uuid4().hex)["id"])
        gone(identity, original)
        with self.client.open(Request(self.base + artifact_path + "/content",
                                      headers={"authorization": f"Bearer {self.token}"}), timeout=25) as value:
            assert value.read(len(payload) + 1) == payload
        self.wait_success(self.request("DELETE", artifact_path, key=uuid4().hex)["id"])
        assert not self.bucket_keys()

        expiring, _, _ = self.create_guest(cfg, 75)
        expiring_id = expiring["sandbox"]["id"]
        expired = running(expiring_id)
        self.observe(f"/v1/sandboxes/{expiring_id}",
                     lambda value: value["state"] == "terminated" and value["cleanup"] == "complete", 170)
        gone(expiring_id, expired)
        assert not json.loads(k("-n", NAMESPACE, "get", "pods", "-o", "json"))["items"]
        assert not self.bucket_keys()
        self.artifact_fixture.admin("DELETE")
        assert not self.database.exists() and not (self.root / "state").exists()
        return {
            **({"runningGuestAssetSha256": guest_assets} if self.bundle else {}),
            "profile": PROFILE, "postgresControlAndJournal": True, "workerLostSession": True,
            "originalPodUid": original[1], "originalSubmission": original[2], "originalExecutionId": execution["id"],
            "originalNativeGeneration": original[3]["owner"]["generation"],
            "sameVmAfterTakeover": True, "executionNotReplayed": True, "apiReplayPreserved": True,
            "guestNetworkInterfacesRestricted": True, "artifactSha256": sha256(payload).hexdigest(),
            "artifactBytesRecoveredAndCollected": len(payload), "originalCollected": True,
            "originalReservationCriCollected": True,
            "expiredPodUid": expired[1], "ttlVmCollected": True, "sqliteFallbackAbsent": True,
        }
