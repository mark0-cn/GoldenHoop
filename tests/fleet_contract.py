"""Exercise a durable gateway against two independent, real installations."""
import argparse
import concurrent.futures
import contextlib
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
import urllib.request
import uuid

from api_contract import Contract


def private_file(path, data):
    with path.open("x", encoding="utf-8") as output:
        path.chmod(0o600)
        output.write(data)
    return str(path.resolve())


def gateway(client, inventory):
    log = client.root / f"gateway-{uuid.uuid4()}.log"
    with log.open("wb") as handle:
        proc = subprocess.Popen(
            [client.args.binary, "--database", str(client.database), "fleet",
             "--bind", "127.0.0.1:0", "--workers", inventory],
            env=dict(os.environ, GOLDENHOOP_API_TOKEN=client.token), stdin=subprocess.DEVNULL,
            stdout=handle, stderr=subprocess.STDOUT, creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
        )
    client.processes["fleet"] = proc
    deadline = time.monotonic() + 45
    while time.monotonic() < deadline:
        if proc.poll() is not None:
            raise RuntimeError(f"gateway exited with status {proc.returncode}")
        for line in log.read_text(encoding="utf-8", errors="replace").splitlines():
            if line.startswith("{") and "fleet_started" in line:
                client.base = "http://" + json.loads(line)["address"]
                return
        time.sleep(0.05)
    raise TimeoutError("gateway startup")


def transfer(client, sandbox):
    data = os.urandom(1024 * 1024 + 19)
    digest = hashlib.sha256(data).hexdigest()
    headers = {"authorization": "Bearer " + client.token, "x-content-sha256": digest,
               "content-type": "application/octet-stream"}
    path = client.base + f"/v1/sandboxes/{sandbox}/files/content?path=sample.bin"
    with client.client.open(urllib.request.Request(path, data, headers, method="PUT"), timeout=40) as reply:
        assert reply.status == 204 and reply.headers["X-Content-SHA256"] == digest
    with client.client.open(urllib.request.Request(path, headers=headers), timeout=40) as reply:
        assert int(reply.headers["Content-Length"]) == len(data)
        assert reply.headers["X-Content-SHA256"] == digest and reply.read() == data
    headers.update({"Range": "bytes=1000019-", "If-Match": f'"{digest}"'})
    with client.client.open(urllib.request.Request(path, headers=headers), timeout=40) as reply:
        assert reply.status == 206 and reply.headers["ETag"] == f'"{digest}"'
        assert int(reply.headers["Content-Length"]) == len(data) - 1000019
        assert reply.headers["Content-Range"] == f"bytes 1000019-{len(data)-1}/{len(data)}"
        assert reply.read() == data[1000019:]


def exercise(args, directory):
    with contextlib.ExitStack() as cleanup:
        def instance():
            client = Contract(args)
            cleanup.callback(client.temporary.cleanup)
            cleanup.callback(client.cleanup)
            return client

        nodes = [instance(), instance()]
        configs = []
        for node in nodes:
            node.launch("api")
            node.launch("worker")
            info = node.request("GET", "/healthz")
            configs.append(dict(installation_id=info["installation_id"], endpoint=node.base,
                                token_file=private_file(node.root / "key", node.token)))
        client = instance()
        inventory = private_file(directory / "members.json", json.dumps(configs))
        gateway(client, inventory)
        assert client.request("GET", "/healthz")["worker_ready"]
        client.reject("GET", "/v1/profiles", 401, "unauthorized", authenticated=False)
        req = dict(profile="local-runc-dev" if args.runtime == "runc" else "local-gvisor",
                   image=args.workload_image, ttl_seconds=300)
        key = str(uuid.uuid4())

        def create():
            return client.request("POST", "/v1/sandboxes", req, key)

        with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
            results = list(pool.map(lambda _: create(), range(4)))
        original = results[0]["sandbox"]["id"]
        assert all(v["sandbox"]["id"] == original for v in results)
        client.wait_operation(results[0]["operation"]["id"])
        client.reject("POST", "/v1/sandboxes", 409, "conflict", body=dict(req, ttl_seconds=301), key=key)
        known = [node.request("GET", "/v1/sandboxes")["items"] for node in nodes]
        assert sum(map(len, known)) == 1
        owner = next(i for i, rows in enumerate(known) if rows and rows[0]["id"] == original)
        client.primary = original
        transfer(client, original)
        command = client.execute(["/bin/echo", "fleet-ready"])
        assert client.wait_execution(command["id"])["state"] == "succeeded"
        events = client.events(command["id"])
        assert client.output(events) == b"fleet-ready\n"
        assert client.events(command["id"], events[0][0]) == events[1:]

        # Lose a member's public endpoint. Never replay a known key elsewhere,
        # but continue to place new work after the failed health sample.
        nodes[owner].stop("api")
        client.reject("POST", "/v1/sandboxes", 503, "backend_unavailable", body=req, key=key)
        expected = 'goldenhoop_fleet_ready{installation="' + configs[owner]["installation_id"] + '"} 0'
        deadline = time.monotonic() + 24
        while True:
            metrics = urllib.request.Request(client.base + "/metrics",
                                             headers={"Authorization": "Bearer " + client.token})
            with client.client.open(metrics, timeout=5) as report:
                if expected in report.read().decode():
                    break
            assert time.monotonic() < deadline, "stale worker remained eligible"
            time.sleep(0.2)
        failover = client.request("POST", "/v1/sandboxes", req, str(uuid.uuid4()))
        client.wait_operation(failover["operation"]["id"])
        failover_id = failover["sandbox"]["id"]
        assert nodes[1-owner].request("GET", "/v1/sandboxes/" + failover_id)["id"] == failover_id
        client.reject("GET", "/v1/sandboxes", 503, "backend_unavailable")
        partial = client.request("GET", "/v1/sandboxes?partial=true&limit=1")
        rest = client.request("GET", "/v1/sandboxes?partial=true&after=" + partial["next_cursor"])
        assert partial.get("unavailable_ids", []) + rest.get("unavailable_ids", []) == [original]
        assert [v["id"] for v in partial["items"] + rest["items"]] == [failover_id]
        assert rest["next_cursor"] is None
        nodes[owner].launch("api")
        configs[owner]["endpoint"] = nodes[owner].base
        inventory = private_file(directory / "recovered.json", json.dumps(configs))

        # Replace the gateway and deliberately drain the original member.
        # Replays must retain ownership. New work must use the other member.
        client.stop("fleet")
        configs[owner]["drain"] = True
        draining = private_file(directory / "draining.json", json.dumps(configs))
        gateway(client, draining)
        assert create()["sandbox"]["id"] == original
        second = client.request("POST", "/v1/sandboxes", req, str(uuid.uuid4()))
        client.wait_operation(second["operation"]["id"])
        other = second["sandbox"]["id"]
        assert nodes[1-owner].request("GET", "/v1/sandboxes/" + other)["id"] == other
        assert client.request("GET", "/v1/executions/" + command["id"])["state"] == "succeeded"
        page = client.request("GET", "/v1/sandboxes?limit=1")
        following = client.request("GET", "/v1/sandboxes?after=" + page["next_cursor"])
        assert {v["id"] for v in page["items"] + following["items"]} == {original, other, failover_id}

        # A miswired endpoint cannot be used to mutate another installation.
        client.stop("fleet")
        for field in ("endpoint", "token_file"):
            configs[0][field], configs[1][field] = configs[1][field], configs[0][field]
        gateway(client, private_file(directory / "mismatched.json", json.dumps(configs)))
        assert not client.request("GET", "/healthz")["worker_ready"]
        client.reject("POST", "/v1/sandboxes", 503, "backend_unavailable", body=req, key=key)
        assert len(nodes[1-owner].request("GET", "/v1/sandboxes")["items"]) == 2
        client.stop("fleet")
        gateway(client, inventory)
        for identity in [original, other, failover_id]:
            path = "/v1/sandboxes/" + identity
            operation = client.request("DELETE", path, key=str(uuid.uuid4()))
            client.wait_operation(operation["id"])
            assert client.request("GET", path)["cleanup"] == "complete"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--image", required=True)
    parser.add_argument("--workload-image", default="debian:bookworm-slim")
    parser.add_argument("--runtime", choices=["runsc", "runc"], default="runsc")
    args = parser.parse_args()
    args.artifact_backend = "local"
    args.kernel_image = None
    with tempfile.TemporaryDirectory(prefix="goldenhoop-fleet-") as folder:
        directory = Path(folder)
        args.work_dir = str(directory)
        args.binary = str(shutil.copy2(args.binary.resolve(), directory / args.binary.name))
        exercise(args, directory)
    print(f"Fleet {args.runtime}: two workers, replay, streams, drain, restart, identity mismatch and cleanup passed")


if __name__ == "__main__":
    main()
