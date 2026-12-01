"""Exercise Kata through the real public API, PostgreSQL, and a native kind node."""
from base64 import b64decode, b64encode
import json
from pathlib import Path
import time
from types import SimpleNamespace
from urllib.request import Request
from uuid import uuid4

from postgres_metadata_contract import Contract as PostgresContract


PROFILE = "kubernetes-kata"
TASK_LIMIT = 96
MIB = 1024 * 1024
SCHEMA = Path(__file__).resolve().parents[1] / "crates/kubernetes/src/allocation-journal-v1.sql"


class KataGateway(PostgresContract):
    def __init__(self, binary, work):
        super().__init__(SimpleNamespace(binary=binary, work_dir=work))
        self.kubernetes_config = self.root / "kata-gateway.json"

    def __enter__(self):
        try:
            self.start_backends()
            self.pg.query(SCHEMA.read_text(encoding="utf-8"))
            self.launch_pg("api")
            return self
        except BaseException:
            self.close_backends()
            raise

    def __exit__(self, *_):
        self.close_backends()

    def worker_arguments(self):
        return ["--runtime", "kubernetes", "--kubernetes-config", str(self.kubernetes_config)]

    def worker_ready(self):
        path = self.launch_pg("worker", startup_timeout=210)
        profiles = self.request("GET", "/v1/profiles")
        assert len(profiles) == 1, profiles
        profile = profiles[0]
        assert profile["id"] == PROFILE and profile["isolation"] == "kata", profile
        assert profile["availability"] == "available" and profile["max_resources"]["pids"] == TASK_LIMIT, profile
        assert {"commands", "files", "artifacts", "network_isolation"} <= set(profile["capabilities"]), profile
        return path

    def observe(self, path, check, timeout):
        deadline = time.monotonic() + timeout
        result = None
        while time.monotonic() < deadline:
            result = self.request("GET", path)
            if check(result):
                return result
            time.sleep(0.25)
        raise AssertionError(f"{path} did not reach the required state: {result}")

    def create_sandbox(self, image, seconds):
        body = {"profile": PROFILE, "image": image, "ttl_seconds": seconds,
                "resources": {"cpu_millis": 250, "memory_bytes": 128 * MIB, "pids": TASK_LIMIT}}
        key = uuid4().hex
        created = self.request("POST", "/v1/sandboxes", body, key)
        self.wait_operation(created["operation"]["id"])
        return body, key, created

    def events(self, execution):
        path = f"/v1/executions/{execution}/events"
        request = Request(self.base + path, headers={"authorization": f"Bearer {self.token}"})
        with self.client.open(request, timeout=25) as response:
            raw = response.read(1_048_577)
        assert len(raw) <= 1_048_576
        return [json.loads(line[6:]) for line in raw.splitlines() if line.startswith(b"data: ")]

    def verify(self, cluster, namespace, image, config):
        self.kubernetes_config.write_text(json.dumps(config), encoding="utf-8")
        worker_log = self.worker_ready()
        k = cluster.kubectl
        node = cluster.node

        def allocation(identity):
            name = "ghp-" + identity.replace("-", "")
            record = json.loads(k("-n", namespace, "get", "podallocation", name, "-o", "json"))
            pod = json.loads(k("-n", namespace, "get", "pod", name, "-o", "json"))
            status = record["status"]
            vm = status["kataBinding"]["vm"]
            assert status["phase"] == "released" and record["spec"]["isolation"] == "kata"
            assert record["spec"]["guestTaskLimit"] == TASK_LIMIT and "hostTaskLimit" not in record["spec"]
            assert record["spec"]["submissionId"]
            assert vm["podUid"] == status["podUid"] == pod["metadata"]["uid"]
            assert pod["status"]["containerStatuses"][0]["containerID"] == "containerd://" + status["kataWorkloadId"]
            return (name, record["metadata"]["uid"], record["spec"]["submissionId"],
                    vm["podUid"], vm["sandboxId"], vm["qemuPid"], vm["qemuStartTicks"])

        def gone(original):
            name, _, _, uid, sandbox, qemu, qemu_start = original
            for kind in ("podallocation", "pod"):
                assert not k("-n", namespace, "get", kind, name, "--ignore-not-found")
            assert not json.loads(node("crictl", "pods", "--label", f"io.kubernetes.pod.uid={uid}",
                                       "-o", "json")).get("items")
            node("test", "!", "-e", f"/run/kata/{sandbox}")
            sample = node("sh", "-ec", 'if test -r "$1"; then cat "$1"; fi', "fixture", f"/proc/{qemu}/stat")
            assert not sample or int(sample.rsplit(") ", 1)[1].split()[19]) != qemu_start

        body, create_key, created = self.create_sandbox(image, 240)
        identity = created["sandbox"]["id"]
        original = allocation(identity)
        sandbox = f"/v1/sandboxes/{identity}"
        payload = bytes(range(256)) * 128
        self.request("PUT", f"{sandbox}/files",
                     {"path": "result.bin", "data_base64": b64encode(payload).decode()})
        artifact = self.request("POST", f"{sandbox}/artifacts", {"path": "result.bin"}, uuid4().hex)
        self.wait_operation(artifact["operation"]["id"])
        artifact_path = f'/v1/artifacts/{artifact["artifact"]["id"]}'
        command = self.request("POST", f"{sandbox}/commands", {
            "argv": ["/usr/local/bin/kata-fixture-probe", "gateway-once"], "timeout_seconds": 20,
        }, uuid4().hex)
        execution = command["id"]
        exec_path = f"/v1/executions/{execution}"
        self.observe(exec_path, lambda result: result["state"] == "running", 25)
        self.pg.lose_worker_session()
        assert self.processes["worker"].wait(timeout=18) != 0
        assert "PostgreSQL worker session lost" in worker_log.read_text(encoding="utf-8")
        self.worker_ready()
        completed = self.observe(exec_path, lambda result: result["finished_at"] is not None, 40)
        assert completed["state"] == "succeeded" and completed["exit_code"] == 0, completed
        assert completed["cleanup"] == "complete" and allocation(identity) == original
        history = self.events(execution)
        out = b"".join(b64decode(event["data"]["data"]) for event in history if event["kind"] == "stdout")
        assert out.strip() == b"96 96" and sum(event["kind"] == "completed" for event in history) == 1
        marker = self.request("GET", f"{sandbox}/files?path=gateway-once.txt")
        assert b64decode(marker["data_base64"]) == b"once\n"
        self.stop("api")
        self.launch_pg("api", use_environment=True)
        replay = self.request("POST", "/v1/sandboxes", body, create_key)
        assert replay["sandbox"]["id"] == identity and replay["operation"]["id"] == created["operation"]["id"]
        self.wait_operation(self.request("DELETE", sandbox, key=uuid4().hex)["id"])
        gone(original)
        download = Request(self.base + artifact_path + "/content",
                           headers={"authorization": f"Bearer {self.token}"})
        with self.client.open(download, timeout=25) as response:
            assert response.read(len(payload) + 1) == payload
        self.wait_operation(self.request("DELETE", artifact_path, key=uuid4().hex)["id"])
        assert not self.bucket_keys()

        _, _, expiring = self.create_sandbox(image, 60)
        expiry_id = expiring["sandbox"]["id"]
        expired = allocation(expiry_id)
        self.observe(f"/v1/sandboxes/{expiry_id}",
                     lambda record: record["state"] == "terminated" and record["cleanup"] == "complete", 120)
        gone(expired)
        for kind in ("podallocations", "pods"):
            assert not json.loads(k("-n", namespace, "get", kind, "-o", "json"))["items"]
        assert not self.bucket_keys()
        self.artifact_fixture.admin("DELETE")
        assert not self.database.exists() and not (self.root / "state").exists()
        return {"profile": PROFILE, "postgresControlAndJournal": True, "workerLostSession": True,
                "originalAllocationUid": original[1], "originalPodUid": original[3],
                "originalVmId": original[4], "originalExecutionId": execution,
                "sameVmAfterTakeover": True, "executionNotReplayed": True, "apiReplayPreserved": True,
                "artifactBytesRecoveredAndCollected": len(payload), "originalCollected": True,
                "expiredPodUid": expired[3], "ttlVmCollected": True, "sqliteFallbackAbsent": True}
