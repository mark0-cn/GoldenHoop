"""Run the API and worker against owned PostgreSQL and RustFS fixtures."""
import argparse
import base64
import hashlib
import json
import os
import re
import secrets
import subprocess
import time
import urllib.request
import xml.etree.ElementTree as ET
from pathlib import Path
from types import SimpleNamespace
from uuid import uuid4

from api_contract import Contract as ApiContract
from artifact_contract import Contract as S3Fixture, docker


class PostgresFixture:
    def __init__(self, *, node=None):
        self.node = node
        if node:
            assert re.fullmatch(r"gh-m5-res-pg-[a-z0-9]+-control-plane", node)
            self.name = node.removesuffix("-control-plane") + "-postgres"
        else:
            self.name = f"gh-postgres-metadata-{uuid4().hex[:16]}"
        self.label = f"dev.goldenhoop.test-postgres={self.name}"
        self.admin = secrets.token_hex(20)
        self.password = secrets.token_hex(20)
        self.url = None
        self.container_id = None

    def start(self, *, port=None):
        assert port is None or (self.node is None and type(port) is int and 0 < port <= 65535)
        transport = (["--network", f"container:{self.node}"] if self.node
                     else ["-p", f"127.0.0.1:{port or ''}:5432"])
        options = ["-c", "listen_addresses=127.0.0.1"] if self.node else []
        result = subprocess.run(
            ["docker", "run", "-d", "--rm", "--pull", "never", "--name", self.name,
             "--label", self.label, "--tmpfs", "/var/lib/postgresql/data",
             *transport, "-e", "POSTGRES_PASSWORD", "postgres:17-bookworm", *options],
            env={**os.environ, "POSTGRES_PASSWORD": self.admin},
            capture_output=True, timeout=45, check=True,
        )
        identity = result.stdout.decode("ascii").strip()
        assert re.fullmatch(r"[a-f0-9]{64}", identity)
        self.container_id = identity
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            ready = subprocess.run(
                ["docker", "exec", self.name, "pg_isready", "-q", "-h", "127.0.0.1"],
                capture_output=True, timeout=5, check=False,
            )
            if ready.returncode == 0:
                break
            time.sleep(0.3)
        else:
            raise AssertionError("PostgreSQL fixture was not ready")
        self.query(
            "\\getenv password GH_PG_FIXTURE_PASSWORD\n"
            "CREATE ROLE gh_control LOGIN PASSWORD :'password';\n"
            "CREATE DATABASE gh_control OWNER gh_control;\n",
            "postgres", "postgres",
        )
        address = "127.0.0.1:5432" if self.node else docker("port", self.name, "5432/tcp")
        assert address.startswith("127.0.0.1:") and address.split(":")[1].isdigit()
        self.url = f"postgres://gh_control:{self.password}@{address}/gh_control?sslmode=disable"

    def query(self, statement, database="gh_control", user="gh_control"):
        result = subprocess.run(
            ["docker", "exec", "-i", "-e", "GH_PG_FIXTURE_PASSWORD", self.name,
             "psql", "-XqAt", "-v", "ON_ERROR_STOP=1", "-U", user, "-d", database],
            input=statement, env={**os.environ, "GH_PG_FIXTURE_PASSWORD": self.password},
            capture_output=True, timeout=20, text=True, encoding="utf-8", check=False,
        )
        if result.returncode:
            raise RuntimeError("PostgreSQL fixture query failed: " + result.stderr.replace(self.password, "[redacted]"))
        return result.stdout.strip()

    def lose_worker_session(self):
        owners = self.query(
            "SELECT pid FROM pg_catalog.pg_locks WHERE locktype='advisory' AND granted "
            "AND classid=(1195923275)::oid AND objid=1 AND objsubid=2 "
            "AND database=(SELECT oid FROM pg_catalog.pg_database WHERE datname=current_database());"
        ).splitlines()
        assert len(owners) == 1 and owners[0].isdigit(), owners
        assert self.query(f"SELECT pg_catalog.pg_terminate_backend({int(owners[0])},5000);") == "t"
        return int(owners[0])

    def backup(self):
        assert self.container_id, "take a backup only from the owned fixture"
        return subprocess.run(
            ["docker", "exec", self.container_id, "pg_dump", "-Fc", "--no-owner",
             "-U", "gh_control", "-d", "gh_control"],
            capture_output=True, timeout=30, check=True,
        ).stdout

    def restore(self, backup):
        assert backup.startswith(b"PGDMP") and self.container_id
        subprocess.run(
            ["docker", "exec", "-i", self.container_id, "pg_restore", "--exit-on-error",
             "--single-transaction", "--no-owner", "-U", "gh_control", "-d", "gh_control"],
            input=backup, timeout=30, check=True,
        )

    def clean(self):
        identity = docker("ps", "-q", "--no-trunc", "--filter", self.label_filter,
                          "--filter", f"name=^/{self.name}$")
        if identity:
            assert identity == self.container_id, "PostgreSQL fixture container identity differs"
            docker("stop", identity)
        # Docker's stop acknowledgement and --rm (AutoRemove) are separate
        # observations. Wait for actual removal of the owned container.
        deadline = time.monotonic() + 20
        while True:
            remaining = docker("ps", "-aq", "--no-trunc", "--filter", self.label_filter)
            if not remaining:
                break
            assert remaining == self.container_id, "PostgreSQL cleanup encountered a different container"
            if time.monotonic() >= deadline:
                raise AssertionError("original PostgreSQL fixture still exists after stop")
            time.sleep(0.2)

    @property
    def label_filter(self):
        return f"label={self.label}"


class Contract(ApiContract):
    def __init__(self, args):
        super().__init__(args)
        self.pg = PostgresFixture()
        self.postgres_file = self.root / "postgres.url"

    def worker_arguments(self):
        return ["--agent-image", getattr(self.args, "agent_image", None) or self.args.image,
                "--allow-runc-development"]

    def launch_pg(self, role, name=None, refused=None, *, no_s3=False, use_environment=False,
                  startup_timeout=60):
        name = name or role
        path = self.root / f"{name}-{len(self.logs)}.log"
        log = path.open("wb")
        self.logs.append(path)
        self.log_handles.append(log)
        command = [str(Path(self.args.binary).resolve())]
        environment = {key: value for key, value in os.environ.items() if not key.startswith("GOLDENHOOP_")}
        if use_environment:
            environment["GOLDENHOOP_POSTGRES_URL_FILE"] = str(self.postgres_file)
        else:
            command.extend(["--postgres-url-file", str(self.postgres_file)])
        command.append(role)
        if role == "api":
            command.extend(["--bind", "127.0.0.1:0"])
            environment["GOLDENHOOP_API_TOKEN"] = self.token
        elif not no_s3:
            s3 = self.artifact_fixture
            command.extend([*self.worker_arguments(),
                            "--artifact-backend", "s3", "--artifact-endpoint", s3.endpoint,
                            "--artifact-bucket", s3.bucket])
            environment.update(GOLDENHOOP_ARTIFACT_ACCESS_KEY=s3.access,
                               GOLDENHOOP_ARTIFACT_SECRET_KEY=s3.secret)
        child = subprocess.Popen(
            command, stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT,
            env=environment, cwd=self.root,
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
        )
        self.processes[name] = child
        if refused:
            assert child.wait(timeout=20) != 0
            assert refused in path.read_text(encoding="utf-8")
            return path
        deadline = time.monotonic() + startup_timeout
        while time.monotonic() < deadline and child.poll() is None:
            for line in path.read_text(encoding="utf-8").splitlines():
                try:
                    event = json.loads(line)
                except ValueError:
                    continue
                if event.get("event") != f"{role}_started":
                    continue
                assert event.get("metadata_backend") == "postgres"
                if self.installation:
                    assert self.installation == event["installation_id"]
                self.installation = event["installation_id"]
                if role == "api":
                    self.base = "http://" + event["address"]
                return path
            time.sleep(0.1)
        log_text = path.read_text(encoding="utf-8")
        for secret in (self.pg.password, self.token,
                       self.artifact_fixture.access, self.artifact_fixture.secret):
            log_text = log_text.replace(secret, "[redacted]")
        raise RuntimeError(f"{role} failed to start: {log_text[-3000:]}")

    def bucket_keys(self):
        objects = ET.fromstring(self.artifact_fixture.admin("GET", query={"list-type": "2"}))
        return [node.text for node in objects.iter() if node.tag.split("}")[-1] == "Key"]

    def start_backends(self):
        self.pg.start()
        with os.fdopen(os.open(self.postgres_file, os.O_WRONLY | os.O_EXCL | os.O_CREAT, 0o600),
                       "w", encoding="utf-8") as file:
            file.write(self.pg.url + "\n")
        self.artifact_fixture = S3Fixture(SimpleNamespace(remove_image=False))
        self.artifact_fixture.start()

    def lifecycle(self):
        self.start_backends()
        self.launch_pg("api")
        assert self.request("GET", "/healthz")["worker_ready"] is False
        self.launch_pg("worker", "local-artifacts-refused",
                       "PostgreSQL workers require --artifact-backend s3", no_s3=True)
        worker_log = self.launch_pg("worker")
        assert self.request("GET", "/healthz")["worker_ready"]
        self.launch_pg("worker", "duplicate", "another worker already owns this PostgreSQL installation")

        request = {"profile": "local-runc-dev", "image": self.args.image, "ttl_seconds": 180,
                   "resources": {"cpu_millis": 1000, "memory_bytes": 268435456, "pids": 128}}
        key = uuid4().hex
        created = self.request("POST", "/v1/sandboxes", request, key)
        identity = created["sandbox"]["id"]
        self.wait_operation(created["operation"]["id"])
        label = f"label=dev.goldenhoop.installation={self.installation}"
        original = docker("ps", "-aq", "--no-trunc", "--filter", label).splitlines()
        assert len(original) == 1, original
        bundle_filter = "label=dev.goldenhoop.role=agent-bundle"
        original_bundle = docker("volume", "ls", "-q", "--filter", label,
                                 "--filter", bundle_filter).splitlines()
        assert len(original_bundle) == 1, original_bundle
        payload = b"goldenhoop postgres contract"
        path = "result.txt"
        self.request("PUT", f"/v1/sandboxes/{identity}/files",
                     {"path": path, "data_base64": base64.b64encode(payload).decode()})
        captured = self.request("POST", f"/v1/sandboxes/{identity}/artifacts",
                                {"path": path}, uuid4().hex)
        self.wait_operation(captured["operation"]["id"])
        artifact = captured["artifact"]["id"]
        objects = self.bucket_keys()
        assert len(objects) == 1, objects
        assert self.artifact_fixture.admin("GET", key=objects[0]) == payload

        self.pg.lose_worker_session()
        assert self.processes["worker"].wait(timeout=16) != 0
        assert "PostgreSQL worker session lost" in worker_log.read_text(encoding="utf-8")
        self.launch_pg("worker")
        assert self.request("GET", "/healthz")["worker_ready"]
        assert docker("ps", "-aq", "--no-trunc", "--filter", label).splitlines() == original

        self.stop("api")
        self.launch_pg("api", use_environment=True)
        replay = self.request("POST", "/v1/sandboxes", request, key)
        assert replay["sandbox"]["id"] == identity
        assert replay["operation"]["id"] == created["operation"]["id"]
        deleted = self.request("DELETE", f"/v1/sandboxes/{identity}", key=uuid4().hex)
        self.wait_operation(deleted["id"])
        assert not docker("ps", "-aq", "--filter", label)
        # The worker's installation-wide bundle is reusable and outlives a
        # sandbox. The fixture collects it once both processes have stopped.
        assert docker("volume", "ls", "-q", "--filter", label).splitlines() == original_bundle
        download = urllib.request.Request(self.base + f"/v1/artifacts/{artifact}/content",
                                          headers={"authorization": "Bearer " + self.token})
        with self.client.open(download, timeout=20) as response:
            assert response.read(len(payload) + 1) == payload
        deleted = self.request("DELETE", f"/v1/artifacts/{artifact}", key=uuid4().hex)
        self.wait_operation(deleted["id"])
        assert self.request("GET", f"/v1/artifacts/{artifact}")["cleanup"] == "complete"
        assert not self.database.exists() and not (self.root / "state").exists()
        assert not self.bucket_keys()
        self.artifact_fixture.admin("DELETE")
        return {"apiPostgres": True, "workerPostgres": True, "rustfs": True,
                "duplicateRejected": True, "workerLostSessionExited": True,
                "originalSandboxRecovered": True, "apiReplayPreserved": True,
                "artifactBytesRecoveredAndCollected": True, "sqliteFallbackAbsent": True}

    def wait_operation(self, identity, expected="succeeded"):
        deadline = time.monotonic() + 45
        while time.monotonic() < deadline:
            operation = self.request("GET", f"/v1/operations/{identity}")
            if operation["state"] in ("succeeded", "failed", "cancelled"):
                assert operation["state"] == expected, operation
                return
            time.sleep(0.2)
        raise AssertionError(f"operation did not finish: {identity}")

    def probe(self, path, *, authenticated=True):
        headers = {"authorization": "Bearer " + self.token} if authenticated else {}
        req = urllib.request.Request(self.base + path, headers=headers)
        try:
            response = self.client.open(req, timeout=10)
        except urllib.error.HTTPError as error:
            response = error
        with response:
            return response.status, response.read(65_536)

    def recover_backends(self):
        self.start_backends()
        self.launch_pg("api")
        assert self.probe("/livez", authenticated=False) == (204, b"")
        assert self.probe("/readyz") == (503, b"")
        self.launch_pg("worker")
        assert self.probe("/readyz") == (204, b"")

        create_key = uuid4().hex
        create = {"profile": "local-runc-dev", "image": self.args.image, "ttl_seconds": 600,
                  "resources": {"cpu_millis": 1000, "memory_bytes": 268435456, "pids": 128}}
        created = self.request("POST", "/v1/sandboxes", create, create_key)
        self.primary = created["sandbox"]["id"]
        operation = created["operation"]["id"]
        self.wait_operation(operation)
        resource = f"/v1/sandboxes/{self.primary}"
        label = f"label=dev.goldenhoop.installation={self.installation}"
        runtime = docker("ps", "-aq", "--no-trunc", "--filter", label)
        assert re.fullmatch(r"[a-f0-9]{64}", runtime), runtime

        # Replay has an observable side effect if the command runs twice.
        argv = ["/bin/sh", "-c", "printf '%s\\n' recovered >> /workspace/receipt.txt"]
        command_key = uuid4().hex
        execution = self.execute(argv, key=command_key)["id"]
        assert self.wait_execution(execution)["state"] == "succeeded"
        payload = b"recovered\n"
        captured = self.request("POST", resource + "/artifacts", {"path": "receipt.txt"}, uuid4().hex)
        self.wait_operation(captured["operation"]["id"])
        artifact = captured["artifact"]["id"]

        self.stop("api")
        self.stop("worker")
        backup = self.pg.backup()
        keys = self.bucket_keys()
        assert len(keys) == 1, keys
        key, = keys
        data = self.artifact_fixture.admin("GET", key=key)
        assert data == payload
        original_db = self.pg.container_id
        original_s3 = self.artifact_fixture.container
        s3_endpoint, s3_bucket = self.artifact_fixture.endpoint, self.artifact_fixture.bucket
        s3_port = int(s3_endpoint.rsplit(":", 1)[1])
        self.artifact_fixture.cleanup()
        self.artifact_fixture = None
        self.pg.clean()

        # Replace both services and credentials. Keep the S3 namespace bound
        # in durable metadata: same endpoint and bucket, new physical storage.
        self.pg = PostgresFixture()
        self.pg.start()
        assert original_db != self.pg.container_id
        self.pg.restore(backup)
        self.postgres_file.write_text(self.pg.url + "\n", encoding="utf-8")
        self.artifact_fixture = S3Fixture(SimpleNamespace(remove_image=False), bucket=s3_bucket)
        self.artifact_fixture.start(port=s3_port)
        assert original_s3 != self.artifact_fixture.container
        assert self.artifact_fixture.endpoint == s3_endpoint
        assert self.bucket_keys() == []
        self.artifact_fixture.admin("PUT", key=key, data=data)
        assert self.bucket_keys() == [key]

        self.launch_pg("worker")
        self.launch_pg("api")
        assert self.probe("/readyz") == (204, b"")
        status, metrics = self.probe("/metrics")
        assert status == 200 and b"goldenhoop_worker_ready 1\n" in metrics
        assert self.request("GET", "/healthz")["installation_id"] == self.installation
        again = self.request("POST", "/v1/sandboxes", create, create_key)
        assert (again["sandbox"]["id"], again["operation"]["id"]) == (self.primary, operation)
        assert self.execute(argv, key=command_key)["id"] == execution
        self.wait_operation(operation)
        assert self.wait_execution(execution)["state"] == "succeeded"
        assert docker("ps", "-aq", "--no-trunc", "--filter", label) == runtime
        written = self.request("GET", resource + "/files?path=receipt.txt")
        assert base64.b64decode(written["data_base64"], validate=True) == payload

        removed = self.request("DELETE", resource, key=uuid4().hex)
        self.wait_operation(removed["id"])
        assert self.request("GET", resource)["cleanup"] == "complete"
        assert not docker("ps", "-aq", "--filter", label)
        response, retained = self.probe(f"/v1/artifacts/{artifact}/content")
        assert response == 200 and retained == payload
        removed = self.request("DELETE", f"/v1/artifacts/{artifact}", key=uuid4().hex)
        self.wait_operation(removed["id"])
        assert self.bucket_keys() == []
        self.artifact_fixture.admin("DELETE")
        assert not self.database.exists() and not (self.root / "state").exists()
        return {"installation_id": self.installation, "sandbox_id": self.primary,
                "operation_id": operation, "execution_id": execution, "artifact_id": artifact,
                "retained_sha256": hashlib.sha256(retained).hexdigest(),
                "fresh_postgres_and_s3": True, "original_runtime_reused": True,
                "command_ran_once": True, "sandbox_cleanup": "complete"}

    def close_backends(self):
        try:
            self.cleanup()
        finally:
            try:
                if self.artifact_fixture:
                    self.artifact_fixture.cleanup()
            finally:
                try:
                    self.pg.clean()
                finally:
                    self.temporary.cleanup()
        assert not self.root.exists()

    def run_postgres(self):
        try:
            result = self.recover_backends() if self.args.recovery else self.lifecycle()
        finally:
            self.close_backends()
        print(json.dumps({**result, "fixtureCleanup": "complete"}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", required=True)
    parser.add_argument("--work-dir", required=True)
    parser.add_argument("--image", default="goldenhoop-agent:test")
    parser.add_argument("--agent-image", help="prebuilt trusted agent image; defaults to --image")
    parser.add_argument("--recovery", action="store_true",
                        help="restore metadata and retained objects into fresh backends")
    args = parser.parse_args()
    args.runtime = "runc"
    Contract(args).run_postgres()
