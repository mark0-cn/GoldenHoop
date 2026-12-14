"""Opt-in public API, worker, file stream and soak measurements on disposable sandboxes."""

import argparse
import base64
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, contextmanager
from datetime import datetime, timezone
import hashlib
import http.client
import json
import math
import os
from pathlib import Path
import platform
import re
import threading
import time
from urllib.parse import urlsplit
from uuid import UUID, uuid4

from single_host_benchmark_contract import RESOURCES, TTL_SECONDS


def require(valid, message):
    if not valid:
        raise RuntimeError(message)


def milliseconds(start):
    return round(1000 * (time.perf_counter() - start), 3)


def distribution(samples):
    values = sorted(samples)
    return {f"p{n}": values[math.ceil(len(values) * n / 100) - 1] for n in (50, 95, 99)}


def skipped(reason):
    return {"status": "unmeasured", "reason": reason}


class Client:
    """One connection per request. Never forward the installation token to a redirect."""

    def __init__(self, url, token):
        self.url = url.rstrip("/")
        self.target = target = urlsplit(self.url)
        require(target.hostname and not (target.username or target.password or target.query
                or target.fragment or target.path), "expected an API origin")
        require(target.scheme == "https" or target.scheme == "http" and
                target.hostname in ("127.0.0.1", "::1", "localhost"), "use HTTPS or a loopback API")
        self.token = token
        self.pending = {}
        self.collected = 0

    @contextmanager
    def open(self, method, path, status, body=None, headers=None):
        connection = http.client.HTTPSConnection if self.target.scheme == "https" else http.client.HTTPConnection
        transport = connection(self.target.hostname, self.target.port, timeout=60)
        try:
            transport.request(method, path, body=body, headers={"Authorization": f"Bearer {self.token}", **(headers or {})})
            response = transport.getresponse()
            if response.status != status:
                raise UnexpectedResponse(method, path, response.status)
            yield response
        finally:
            transport.close()

    def get(self, path):
        with self.open("GET", path, 200) as response:
            return json.load(response)

    def write(self, method, path, body=None, status=202, *, allocation=False, key=None):
        key = key or str(uuid4())
        headers = {"Idempotency-Key": key, "Content-Type": "application/json"}
        data = None if body is None else json.dumps(body).encode()
        # Retry an interrupted admission with the same key. A missing receipt
        # must remain visible in the cleanup report even without a resource ID.
        for attempt in (1, 2):
            try:
                with self.open(method, path, status, data, headers) as response:
                    value = json.load(response)
                self.pending.pop(key, None)
                return value
            except (OSError, http.client.HTTPException, json.JSONDecodeError):
                if allocation:
                    self.pending[key] = "unconfirmed admission " + path
                if attempt == 2:
                    raise
            except UnexpectedResponse as error:
                if allocation and error.status >= 500:
                    self.pending[key] = "unconfirmed admission " + path
                raise

    def wait(self, path, ready, timeout=180):
        deadline = time.perf_counter() + timeout
        delay = .01
        while time.perf_counter() < deadline:
            value = self.get(path)
            if ready(value):
                return value
            require(value.get("state") not in ("failed", "timed_out", "cancelled"), "resource failed")
            time.sleep(delay)
            delay = min(.2, delay * 1.5)
        raise TimeoutError("resource did not settle")

    def operation(self, op):
        identity = str(UUID(op["id"]))
        value = self.wait("/v1/operations/" + identity, lambda row: row["state"] == "succeeded")
        require(value["id"] == identity and value["resource_id"] == op["resource_id"], "operation identity changed")

    def collect(self, path, terminal="terminated"):
        op = self.write("DELETE", path)
        require(op["resource_id"] == path.rsplit("/", 1)[-1], "collection identity mismatch")
        self.operation(op)
        result = self.get(path)
        require((result["state"], result["cleanup"]) == (terminal, "complete"), "incomplete collection")
        self.pending.pop(path)
        self.collected += 1

    @contextmanager
    def sandbox(self, template, *, pool=None, snapshot=None):
        start = time.perf_counter()
        if pool:
            claim = self.write("POST", pool + "/claims", status=200, allocation=True)
            created = claim["allocation"]
        elif snapshot:
            created = self.write("POST", snapshot + "/restore", {"target": template}, allocation=True)
        else:
            created = self.write("POST", "/v1/sandboxes", template, allocation=True)
        sid = str(UUID(created["sandbox"]["id"]))
        path = "/v1/sandboxes/" + sid
        self.pending[path] = "sandbox"
        try:
            require(created["operation"]["resource_id"] == sid, "provisioning identity mismatch")
            self.operation(created["operation"])
            sandbox = self.get(path)
            require(sandbox["profile"] == template["profile"] and sandbox["state"] == "running",
                    "unexpected runtime or sandbox state")
            yield path, milliseconds(start)
        finally:
            self.collect(path)


class UnexpectedResponse(RuntimeError):
    def __init__(self, method, route, status):
        super().__init__(f"{method} {route.split('?')[0]} returned HTTP {status}")
        self.status = status


def command(client, path):
    marker = uuid4().hex
    start = time.perf_counter()
    execution = client.write("POST", path + "/commands", {"argv": ["/bin/echo", marker], "timeout_seconds": 20})
    identity = str(UUID(execution["id"]))
    route = "/v1/executions/" + identity
    output = bytearray()
    first = None
    terminal = False
    with client.open("GET", route + "/events", 200) as stream:
        for line in stream:
            if not line.startswith(b"data:"):
                continue
            event = json.loads(line[5:])
            require(event["execution_id"] == identity, "mixed command streams")
            if event["kind"] == "stdout":
                chunk = base64.b64decode(event["data"]["data"], validate=True)
                if chunk and first is None:
                    first = milliseconds(start)
                output.extend(chunk)
            if event["kind"] == "completed":
                terminal = True
                break
    value = client.get(route)
    require(terminal and bytes(output) == (marker + "\n").encode(), "missing terminal event or wrong stdout")
    require((value["state"], value["exit_code"], value["cleanup"], value["output_truncated"])
            == ("succeeded", 0, "complete", False), "command was not confirmed")
    return {"first_stdout_ms": first, "completed_ms": milliseconds(start)}


def transfer(client, sandbox, data, digest):
    path = sandbox + "/files/content?path=matrix.bin"
    start = time.perf_counter()
    headers = {"Content-Type": "application/octet-stream", "X-Content-SHA256": digest}
    with client.open("PUT", path, 204, data, headers) as response:
        require(response.getheader("x-content-sha256") == digest, "upload digest mismatch")
    uploaded = milliseconds(start)
    start = time.perf_counter()
    with client.open("GET", path, 200) as response:
        require(response.getheader("x-content-sha256") == digest, "download digest mismatch")
        received = hashlib.sha256()
        total = 0
        while chunk := response.read(65536):
            received.update(chunk)
            total += len(chunk)
    require(total == len(data) and received.hexdigest() == digest, "download verification failed")
    return {"upload_ms": uploaded, "download_ms": milliseconds(start)}


def process_usage(pid):
    # /proc stat fields 14/15, 22 and 24. Process names can contain spaces or ')'.
    row = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return (int(row[19]), (int(row[11]) + int(row[12])) / os.sysconf("SC_CLK_TCK"),
            int(row[21]) * os.sysconf("SC_PAGE_SIZE"))


@contextmanager
def resources(pids, results, interval=.05):
    first = {}
    last = {}
    peaks = {}
    stop = threading.Event()

    def sample():
        for name, pid in pids.items():
            if name in results:
                continue
            try:
                start, cpu, rss = process_usage(pid)
                previous = first.setdefault(name, (start, cpu, rss))
                require(previous[0] == start and cpu >= previous[1], "service restarted")
                peaks[name] = max(peaks.get(name, 0), rss)
                last[name] = (cpu, rss)
            except (OSError, RuntimeError, ValueError, IndexError):
                results[name] = skipped("process counters unavailable or service restarted")

    def monitor():
        while not stop.wait(interval):
            sample()

    sample()
    thread = threading.Thread(target=monitor)
    thread.start()
    try:
        yield
    finally:
        stop.set()
        thread.join()
        sample()
        for name in pids:
            if name not in results:
                results[name] = dict(status="measured", peak_rss_bytes=peaks[name],
                                     initial_rss_bytes=first[name][2], final_rss_bytes=last[name][1],
                                     cpu_seconds=round(last[name][0] - first[name][1], 4))
        if not pids:
            results.update(skipped("API and worker PIDs not supplied"))


def metrics(client):
    with client.open("GET", "/metrics", 200) as response:
        lines = response.read(4 * 1024 * 1024).decode().splitlines()
    values = {}
    for line in lines:
        if re.match(r"goldenhoop_(api_|scheduler_|operations_pending|executions_pending|oldest_cleanup|"
                    r"store_|sql_|metadata_|db_|postgres_|worker_|execution_stream_|cleanup_failures|nodes_)", line):
            name, value = line.rsplit(" ", 1)
            values[name] = float(value)
    return values


def queue_peaks(client, stop, result):
    """Keep bounded gauges during contention, even for a day-long soak."""
    result.update(samples=0, unavailable=0, peak={})
    while not stop.wait(1):
        try:
            gauges = metrics(client)
        except (OSError, http.client.HTTPException, ValueError, UnexpectedResponse):
            result["unavailable"] += 1
            continue
        result["samples"] += 1
        for name, value in gauges.items():
            if name.startswith(("goldenhoop_scheduler_queue_depth", "goldenhoop_api_queued",
                                "goldenhoop_operations_pending", "goldenhoop_executions_pending",
                                "goldenhoop_oldest_cleanup_seconds")):
                result["peak"][name] = max(value, result["peak"].get(name, 0))


def parallel(samples, concurrency, invoke):
    with ThreadPoolExecutor(max_workers=concurrency) as executor:
        start = time.perf_counter()
        rows = list(executor.map(invoke, range(samples)))
        elapsed = time.perf_counter() - start
    return dict(status="measured", samples=len(rows), seconds=round(elapsed, 5),
                **{name: distribution([row[name] for row in rows]) for name in rows[0]})


def measure_pool(client, template, count):
    minimum = 30
    if template["profile"] == "local-firecracker":
        # Only the installation's clean desktop image may enter standby.
        # Keep command/snapshot limits and metadata out of this separate VM.
        try:
            defaults = client.get("/desktop/defaults.json")
        except UnexpectedResponse as error:
            if error.status == 404:
                return skipped("Firecracker standby requires a configured desktop image")
            raise
        require(re.fullmatch(r"sha256:[0-9a-f]{64}", defaults["image"]), "invalid desktop image")
        template = dict(profile="local-firecracker", image=defaults["image"],
                        resources=dict(cpu_millis=1000, memory_bytes=512 * 1024**2, pids=256),
                        ttl_seconds=defaults["ttl_seconds"],
                        required_capabilities=["commands", "files", "memory_snapshot", "network_isolation"])
        minimum = 600
    created = client.write("POST", "/v1/sandbox-pools", dict(template=template, idle_replicas=1,
                           min_remaining_seconds=minimum), allocation=True)
    pool = "/v1/sandbox-pools/" + str(UUID(created["id"]))
    client.pending[pool] = "pool"
    try:
        claims = []
        for _ in range(count):
            client.wait(pool, lambda item: item["ready"] >= 1)
            with client.sandbox(template, pool=pool) as (path, ready):
                command(client, path)
                claims.append(ready)
        return dict(status="measured", samples=len(claims), claim_ms=distribution(claims),
                    resources=template["resources"], ttl_seconds=template["ttl_seconds"],
                    min_remaining_seconds=minimum, image_digest=hashlib.sha256(template["image"].encode()).hexdigest())
    finally:
        client.write("DELETE", pool)
        client.wait(pool, lambda value: value["retired_at"] and not any(
            value[key] for key in ("ready", "starting", "collecting")))
        client.pending.pop(pool)
        client.collected += 1


def measure_soak(client, template, seconds):
    start = time.perf_counter()
    elapsed = []
    while time.perf_counter() - start < seconds:
        begin = time.perf_counter()
        with client.sandbox(template) as (path, _):
            command(client, path)
        elapsed.append(milliseconds(begin))
    return dict(status="measured", samples=len(elapsed), lifecycle_ms=distribution(elapsed),
                seconds=round(time.perf_counter() - start, 3))


def compare(report, baseline):
    require(baseline.get("result") == "passed" and baseline.get("cleanup") == "complete"
            and baseline.get("suite") == report["suite"] and baseline.get("schema_version") == report["schema_version"]
            and baseline.get("conditions") == report["conditions"], "incompatible or incomplete baseline")
    changes = {}
    for group, row in report["measurements"].items():
        other = baseline["measurements"].get(group, {})
        if row["status"] != "measured" or other.get("status") != "measured":
            continue
        if group == "pool":
            require(all(row.get(key) == other.get(key) for key in
                        ("resources", "ttl_seconds", "min_remaining_seconds", "image_digest")),
                    "incompatible standby pool baseline")
        for name, value in row.items():
            if name.endswith("_ms"):
                for quantile in ("p50", "p95", "p99"):
                    before = other[name][quantile]
                    if before > 0:
                        changes[f"{group}.{name}.{quantile}"] = round(100 * (value[quantile] / before - 1), 2)
            elif name in ("qps", "mib_per_second") and other.get(name, 0) > 0:
                changes[f"{group}.{name}"] = round(100 * (value / other[name] - 1), 2)
    return changes


def run(client, template, *, samples, concurrency, file_mib, soak_seconds, output,
        pids=None, baseline=None, snapshot=False, desktop=False, kube_context=None,
        namespace=None, source=None, expected_installation=None):
    require(1 <= concurrency <= 8 and 1 <= samples <= 128 and 1 <= file_mib <= 16
            and 0 <= soak_seconds <= 72 * 3600, "invalid benchmark sizing")
    require(bool(kube_context) == bool(namespace), "specify a Kubernetes context and namespace together")
    require(not pids or client.target.hostname in ("127.0.0.1", "localhost", "::1"),
            "local process sampling requires a loopback URL")
    args = dict(samples=samples, concurrency=concurrency, file_mib=file_mib,
                soak_seconds=soak_seconds, profile=template["profile"],
                resources=template["resources"], ttl_seconds=template["ttl_seconds"],
                client_platform=platform.platform(), client_machine=platform.machine(),
                image_digest=hashlib.sha256(template["image"].encode()).hexdigest(),
                snapshot=snapshot, desktop=desktop, multinode=bool(kube_context))
    report = dict(schema_version=1, suite="goldenhoop_performance_matrix",
                  source=source, result="failed", cleanup="unknown", conditions=args,
                  started_at=datetime.now(timezone.utc).isoformat(), measurements={}, metrics={})
    groups = report["measurements"]
    stage = "preflight"
    stop = threading.Event()
    monitor = None
    with output.open("x", encoding="utf-8") as stream:
        try:
            info = client.get("/healthz")
            report["installation_id"] = str(UUID(info["installation_id"]))
            report["version"] = info["version"]
            require(info["worker_ready"] and expected_installation in (None, report["installation_id"]),
                    "worker unavailable or installation changed")
            profiles = client.get("/v1/profiles")
            profile = next((p for p in profiles if p["id"] == template["profile"]), None)
            require(profile and profile["availability"] == "available", "requested runtime unavailable")
            capabilities = profile["capabilities"]
            report["metrics"]["before"] = metrics(client)
            peaks = report["metrics"]["during"] = {}
            monitor = threading.Thread(target=queue_peaks, args=(client, stop, peaks))
            monitor.start()
            stage = "cold"
            cold = []
            for _ in range(samples):
                with client.sandbox(template) as (path, ready):
                    command(client, path)
                    cold.append(ready)
            groups["cold"] = dict(status="measured", samples=samples, ready_ms=distribution(cold))
            stage = "concurrent sandboxes"
            with ExitStack() as stack:
                allocations = dict(stack.enter_context(client.sandbox(template)) for _ in range(concurrency))
                require(len(allocations) == concurrency, "duplicate sandbox assignment")
                paths = list(allocations)

                def inspect(index):
                    path = paths[index % concurrency]
                    start = time.perf_counter()
                    item = client.get(path)
                    require(item["id"] == path.rsplit("/", 1)[-1] and item["state"] == "running", "wrong sandbox")
                    return {"response_ms": milliseconds(start)}

                stage = "api"
                api = groups["api"] = parallel(samples * concurrency, concurrency, inspect)
                api["qps"] = round(api["samples"] / api["seconds"], 3)
                stage = "commands"
                groups["commands"] = parallel(samples * concurrency, concurrency,
                                              lambda i: command(client, paths[i % concurrency]))
                stage = "files"
                data = os.urandom(file_mib * 1024 * 1024)
                digest = hashlib.sha256(data).hexdigest()
                usage = {}
                with resources(pids or {}, usage):
                    files = groups["files"] = parallel(concurrency, concurrency,
                                                       lambda i: transfer(client, paths[i], data, digest))
                files["mib_per_second"] = round(2 * file_mib * concurrency / files["seconds"], 3)
                files["processes"] = usage
                stage = "multinode"
                if kube_context and profile["placement"] == "kubernetes":
                    from performance_matrix_backends import placement
                    groups["multinode"] = placement(client, allocations, kube_context, namespace)
                else:
                    groups["multinode"] = skipped("requires a Kubernetes profile, context and namespace")
            report["metrics"]["after_files"] = metrics(client)
            stage = "pool"
            if "warm_pool" not in capabilities:
                groups["pool"] = skipped("profile does not advertise warm_pool")
            elif (profile["placement"] == "local" and template["profile"] != "local-firecracker"
                  and not re.fullmatch(r"sha256:[0-9a-f]{64}", template["image"])):
                groups["pool"] = skipped("local pools require --image sha256:<64 lowercase hex digits>")
            else:
                groups["pool"] = measure_pool(client, template, samples)
            stage = "snapshot"
            if snapshot and "rootfs_snapshot" in capabilities:
                from performance_matrix_backends import capture
                groups["snapshot"] = capture(client, template)
            else:
                groups["snapshot"] = skipped("requires --snapshot and a rootfs_snapshot profile")
            stage = "desktop"
            if desktop and template["profile"] == "local-firecracker" and "memory_snapshot" in capabilities:
                from performance_matrix_backends import workspace
                groups["desktop"] = workspace(client)
            else:
                groups["desktop"] = skipped("requires --desktop and a configured local Firecracker desktop")
            stage = "soak"
            if soak_seconds:
                usage = {}
                with resources(pids or {}, usage, interval=5):
                    groups["soak"] = measure_soak(client, template, soak_seconds)
                groups["soak"]["processes"] = usage
            else:
                groups["soak"] = skipped("duration set to zero")
            report["metrics"]["after"] = metrics(client)
            if baseline:
                stage = "comparison"
                report["change_percent"] = compare(report, json.loads(baseline.read_text(encoding="utf-8")))
            require(not client.pending, "pending cleanup")
            report["result"] = "passed"
        except Exception as error:
            report["failure"] = dict(stage=stage, error=type(error).__name__)
            raise
        finally:
            if monitor and monitor.is_alive():
                stop.set()
                monitor.join()
            report.update(cleanup="unconfirmed" if client.pending else "complete",
                          unconfirmed=client.pending, collected=client.collected,
                          finished_at=datetime.now(timezone.utc).isoformat())
            json.dump(report, stream, indent=2, sort_keys=True)
            stream.write("\n")
    return report


def installed(fixture, args):
    target = dict(profile="local-gvisor", image=fixture.image_id, resources=RESOURCES, ttl_seconds=TTL_SECONDS)
    pids = {role: fixture.active_instance(f"goldenhoop-{role}.service")[0] for role in ("api", "worker")}
    run(Client(fixture.address, fixture.token), target, samples=6, concurrency=4, file_mib=4,
        soak_seconds=args.matrix_seconds, output=args.manual_output / "matrix.json",
        pids=pids, source=args.source_commit, expected_installation=fixture.installation)
    require(not fixture.docker_ids(), "matrix left owned containers")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--url", default=os.environ.get("GOLDENHOOP_ENDPOINT"))
    parser.add_argument("--profile", default="local-gvisor")
    parser.add_argument("--image", required=True)
    parser.add_argument("--resources", type=json.loads, default=RESOURCES, help="JSON resource limits")
    parser.add_argument("--samples", type=int, default=4)
    parser.add_argument("--concurrency", type=int, default=4)
    parser.add_argument("--file-mib", type=int, default=4)
    parser.add_argument("--soak-seconds", type=int, default=0)
    parser.add_argument("--api-pid", type=int)
    parser.add_argument("--worker-pid", type=int)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--kube-context")
    parser.add_argument("--namespace")
    parser.add_argument("--snapshot", action="store_true")
    parser.add_argument("--desktop", action="store_true")
    args = parser.parse_args()
    if not args.url or not os.environ.get("GOLDENHOOP_API_TOKEN"):
        parser.error("set GOLDENHOOP_ENDPOINT or --url and GOLDENHOOP_API_TOKEN")
    pids = {key: pid for key, pid in (("api", args.api_pid), ("worker", args.worker_pid)) if pid}
    target = dict(profile=args.profile, image=args.image, resources=args.resources, ttl_seconds=TTL_SECONDS)
    run(Client(args.url, os.environ["GOLDENHOOP_API_TOKEN"]), target, samples=args.samples,
        concurrency=args.concurrency, file_mib=args.file_mib, soak_seconds=args.soak_seconds,
        output=args.output, pids=pids, baseline=args.baseline, snapshot=args.snapshot, desktop=args.desktop,
        kube_context=args.kube_context, namespace=args.namespace)
    print(f"Verified matrix and cleanup results saved to {args.output}")


if __name__ == "__main__":
    main()
