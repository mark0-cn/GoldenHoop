"""Live public NVIDIA acceptance on an administrator-owned Kubernetes installation."""

import argparse
import base64
import http.client
import json
from pathlib import Path
import re
import subprocess
import time
from urllib.parse import urlsplit
from uuid import UUID, uuid4

from kubernetes_bundle import Bundle, file_sha


PROFILE = "kubernetes-gvisor"
MARKER = "goldenhoop.nvidia.acceptance"
PROBE = "/usr/local/libexec/goldenhoop-nvidia-probe"
BODY_LIMIT = 1024 * 1024
WORD_MASK = (1 << 32) - 1
OPERATION_TERMINAL = {"succeeded", "failed", "cancelled"}
EXECUTION_TERMINAL = OPERATION_TERMINAL | {"timed_out"}


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def uuid(value):
    parsed = UUID(value)
    require(parsed.int and str(parsed) == value, "unexpected resource UUID")
    return value


def read_bounded(path, limit):
    with path.open("rb") as stream:
        data = stream.read(limit + 1)
    require(len(data) <= limit, "acceptance input exceeded its size limit")
    return data


def source_files(revision, extra=()):
    root = Path(__file__).resolve().parents[1]
    paths = ("tests/kubernetes_nvidia_public_contract.py", "tests/kubernetes_bundle.py", *extra)
    head = subprocess.run(["git", "rev-parse", "HEAD"], cwd=root, timeout=10,
                          capture_output=True, check=True).stdout.decode("ascii").strip()
    tracked = subprocess.run(["git", "ls-files", "--error-unmatch", "--", *paths],
                             cwd=root, timeout=10, capture_output=True, check=False).returncode == 0
    clean = subprocess.run(["git", "diff", "--quiet", "--no-ext-diff", "HEAD", "--", *paths],
                           cwd=root, timeout=10, check=False).returncode == 0
    require(head == revision and tracked and clean, "use the unmodified acceptance tools from the candidate checkout")
    return {path: file_sha(root / path) for path in paths}


class Api:
    def __init__(self, url, token):
        parts = urlsplit(url)
        require(parts.scheme == "http" and parts.hostname in ("127.0.0.1", "::1")
                and parts.port and parts.path in ("", "/") and not parts.query and not parts.fragment
                and parts.username is None and parts.password is None,
                "use the dedicated GoldenHoop API's loopback HTTP address")
        require(re.fullmatch(r"[!-~]{32,512}", token), "invalid acceptance API token file")
        self.host, self.port, self.token = parts.hostname, parts.port, token

    def exchange(self, method, path, body=None, key=None, *, status=200, code=None, sse=False):
        headers = {"authorization": "Bearer " + self.token}
        if key:
            headers["idempotency-key"] = key
        if body is not None:
            headers["content-type"] = "application/json"
        wire = http.client.HTTPConnection(self.host, self.port, timeout=25)
        try:
            wire.request(method, path, json.dumps(body) if body is not None else None, headers)
            with wire.getresponse() as response:
                require(response.status == status,
                        f"{method} {path} returned status {response.status}; expected {status}")
                payload = response.read(BODY_LIMIT + 1)
                require(len(payload) <= BODY_LIMIT, f"{method} {path} exceeded the response limit")
                if sse:
                    require(response.getheader("Content-Type", "").startswith("text/event-stream"),
                            "expected an execution event stream")
                    return payload
        finally:
            wire.close()
        record = json.loads(payload)
        if code:
            require(record.get("code") == code, f"{method} {path} did not reject with {code}")
        return record

    def wait(self, path, predicate, seconds=150):
        until = time.monotonic() + seconds
        while time.monotonic() < until:
            row = self.exchange("GET", path)
            if predicate(row):
                return row
            time.sleep(.4)
        raise RuntimeError(f"{path} did not reach its required state")

    def operation(self, operation, sandbox):
        identity = uuid(operation["id"])
        final = self.wait(f"/v1/operations/{identity}", lambda item: item["state"] in OPERATION_TERMINAL)
        require(final["id"] == identity and final["state"] == "succeeded"
                and final["resource_id"] == sandbox and final["finished_at"],
                f"original sandbox operation {identity} did not succeed")
        return final


def confirm_api_listener(pid, host, port):
    ipv6 = host == "::1"
    encoded = "00000000000000000000000001000000" if ipv6 else "0100007F"
    address = f"{encoded}:{port:04X}"
    proc = Path("/proc") / str(pid)
    table = read_bounded(proc / "net" / ("tcp6" if ipv6 else "tcp"), BODY_LIMIT).decode("ascii")
    inodes = {row[9] for row in (line.split() for line in table.splitlines()[1:])
              if len(row) >= 10 and row[1] == address and row[3] == "0A"}
    for fd in (proc / "fd").iterdir():
        try:
            target = str(fd.readlink())
        except FileNotFoundError:
            continue
        if target.startswith("socket:[") and target[8:-1] in inodes:
            return
    raise RuntimeError("the checked candidate API process does not own the selected listener")


def source_process(pid, role, digest):
    require(pid >= 2, f"invalid {role} process ID")
    root = Path("/proc") / str(pid)
    def start_ticks():
        return int(read_bounded(root / "stat", 8192).rsplit(b") ", 1)[1].split()[19])
    first = start_ticks()
    argv = read_bounded(root / "cmdline", 65536).split(b"\x00")
    require(len(argv) >= 2 and argv[1] == role.encode(), f"unexpected {role} process role")
    require(file_sha(root / "exe") == digest and first == start_ticks(),
            f"{role} process does not run the original candidate binary")
    return {"pid": pid, "start_ticks": first, "sha256": digest}


def verify_cuda(receipt, challenge, count):
    require(set(receipt) == {"protocol", "challenge", "devices"} and type(receipt["protocol"]) is int
            and receipt["protocol"] == 1 and receipt["challenge"] == uuid(challenge),
            "the compute receipt did not bind the requested challenge")
    devices = receipt["devices"]
    require(isinstance(devices, list) and len(devices) == count and 0 <= count <= 16,
            "the workload observed a different number of devices")
    seed = UUID(challenge).int
    state = 0
    for offset in (96, 64, 32, 0):
        state = (((state << 7) | (state >> 25)) ^ (seed >> offset)) & WORD_MASK
    identities = set()
    for offset, device in enumerate(devices):
        identity = uuid(device["id"])
        input_word = (state + offset * 0x9e3779b9) & WORD_MASK
        expected = (input_word * 1664525 + 1013904223) & WORD_MASK
        require(set(device) == {"id", "result"} and identity not in identities
                and type(device["result"]) is int and device["result"] == expected,
                "the original CUDA calculation or device identity is unconfirmed")
        identities.add(identity)
    return identities


def execution_output(raw, execution):
    raw = raw.replace(b"\r\n", b"\n")
    require(raw.endswith(b"\n\n"), "incomplete execution event frame")
    events = []
    for block in raw.split(b"\n\n"):
        lines = block.splitlines()
        if not lines or all(line.startswith(b":") for line in lines):
            continue
        pairs = [line.split(b":", 1) for line in lines if not line.startswith(b":")]
        fields = dict(pairs)
        require(len(pairs) == 3 and fields.keys() == {b"id", b"event", b"data"}
                and fields[b"event"].strip() == b"execution",
                "unexpected command stream event")
        event = json.loads(fields[b"data"])
        seq = len(events) + 1
        require(event["sequence"] == seq and event["execution_id"] == execution
                and fields[b"id"].strip().decode("ascii") == f"{execution}:{seq}",
                "incomplete or unrelated execution event sequence")
        events.append(event)
    require(len(events) >= 3 and events[0]["kind"] == "started" and events[-1]["kind"] == "completed",
            "the probe command does not have a complete execution stream")
    data = bytearray()
    for event in events[1:-1]:
        body = event["data"]
        require(event["kind"] == "stdout" and body["encoding"] == "base64",
                "unexpected probe output or truncation")
        data.extend(base64.b64decode(body["data"], validate=True))
        require(len(data) <= 4096, "probe output exceeded 4096 bytes")
    return json.loads(data), events[-1]["data"]


def verify_binding(observed, *, sandbox, count, installation, node, original=None):
    allocation, native = observed["allocation"], observed["native"]
    require(observed["sandboxId"] == sandbox and observed["gpuCount"] == (count or None)
            and allocation["installationId"] == installation and native["nodeName"] == node,
            "sandbox does not belong to the expected NVIDIA allocation")
    for value in (sandbox, allocation["allocationUid"], allocation["namespaceUid"],
                  allocation["submissionId"], native["podUid"]):
        uuid(value)
    for field in ("containerId", "runtimeId", "certificateSha256"):
        require(re.fullmatch(r"[0-9a-f]{64}", native[field]), "invalid native binding")
    termination = observed["podTermination"]
    if original is None:
        require(termination is None, "public workload is not bound")
    else:
        require(all(observed[key] == original[key] for key in ("sandboxId", "gpuCount", "allocation", "native")),
                "collection read back a replacement allocation or native workload")
        require(termination and termination["podUid"] == native["podUid"] and termination["exit"]
                and termination["exit"]["nodeName"] == node
                and termination["exit"]["containerId"] == native["containerId"]
                and termination["exit"]["finishedAt"],
                "collection has no original native exit")


class Contract:
    def __init__(self, args, bundle, api):
        self.args, self.bundle, self.api = args, bundle, api
        self.installation = uuid(args.installation)
        self.marker = str(uuid4())
        self.owned = {}
        self.settled = set()
        self.process_digest = bundle.file_hashes["bin/goldenhoopd"]
        self.checker = bundle.file("bin/goldenhoop-kube-nvidia-check")
        self.check_args = [str(self.checker), "--config", str(args.runtime_config.resolve(strict=True)),
                           "--installation", self.installation, "--node", args.node]

    def processes(self):
        require(self.args.api_pid != self.args.worker_pid, "use the two original candidate processes")
        fingerprints = {role: source_process(pid, role, self.process_digest)
                        for role, pid in (("api", self.args.api_pid), ("worker", self.args.worker_pid))}
        confirm_api_listener(self.args.api_pid, self.api.host, self.api.port)
        return fingerprints

    def checker_json(self, *extra, seconds=30):
        self.bundle.file("bin/goldenhoop-kube-nvidia-check")
        result = subprocess.run([*self.check_args, *extra], timeout=seconds, capture_output=True, check=False)
        require(not result.returncode and 0 < len(result.stdout) <= BODY_LIMIT,
                f"candidate NVIDIA checker did not confirm {'the public sandbox' if extra else 'the device pool'}")
        return json.loads(result.stdout)

    def adopt(self, sandbox):
        identity = uuid(sandbox["id"])
        require(sandbox["metadata"].get(MARKER) == self.marker and sandbox["profile"] == PROFILE,
                "refuse to use a sandbox outside this acceptance run")
        return self.owned.setdefault(identity, str(uuid4()))

    def terminate(self, sandbox):
        result = self.api.exchange("DELETE", f"/v1/sandboxes/{sandbox}", key=self.owned[sandbox], status=202)
        operation = self.api.operation(result, sandbox)
        final = self.api.exchange("GET", f"/v1/sandboxes/{sandbox}")
        require(final["id"] == sandbox and final["state"] == "terminated" and final["cleanup"] == "complete",
                f"original sandbox {sandbox} did not settle with complete cleanup")
        return operation["id"]

    def discover_owned(self):
        # A lost create response must not cause another submission in cleanup.
        after = ""
        for _ in range(12):
            page = self.api.exchange("GET", "/v1/sandboxes?limit=100" + after)
            for row in page["items"]:
                if row["metadata"].get(MARKER) == self.marker and row["id"] not in self.settled:
                    self.adopt(row)
            following = page["next_cursor"]
            if not following:
                return
            after = "&after=" + uuid(following)
        raise RuntimeError("sandbox inventory exceeded the acceptance cleanup bound")

    def collect_on_error(self):
        failures = []
        try:
            self.discover_owned()
        except Exception as error:
            failures.append(error)
        for sandbox in list(self.owned):
            try:
                self.terminate(sandbox)
                del self.owned[sandbox]
                self.settled.add(sandbox)
            except Exception as error:
                failures.append(error)
        if failures:
            raise ExceptionGroup("could not confirm cleanup of the acceptance run", failures)

    def execute(self, sandbox, count):
        challenge = uuid4()
        command = {"argv": [PROBE, "--devices", str(count), "--challenge", challenge.hex],
                   "env": {"CUDA_CACHE_DISABLE": "1"}, "timeout_seconds": 35, "max_output_bytes": 4096}
        row = self.api.exchange("POST", f"/v1/sandboxes/{sandbox}/commands", command, str(uuid4()), status=202)
        identity = uuid(row["id"])
        route = f"/v1/executions/{identity}"
        final = self.api.wait(route, lambda record: record["state"] in EXECUTION_TERMINAL, 65)
        require(final["id"] == identity and final["sandbox_id"] == sandbox and final["state"] == "succeeded"
                and final["exit_code"] == 0 and final["cleanup"] == "complete"
                and final["started_at"] and final["finished_at"] and not final["output_truncated"],
                "public probe execution or its cleanup is unconfirmed")
        receipt, completion = execution_output(self.api.exchange("GET", route + "/events", sse=True), identity)
        require(all(completion[key] == final[key] for key in ("id", "state", "exit_code", "cleanup")),
                "completion event disagrees with execution inspection")
        devices = verify_cuda(receipt, str(challenge), count)
        return final, receipt, devices

    def sandbox_request(self, profile, image, count):
        body = {"profile": PROFILE, "image": image, "ttl_seconds": 540,
                "resources": {"cpu_millis": 1000, "memory_bytes": 1024**3,
                              "pids": profile["max_resources"]["pids"]},
                "metadata": {MARKER: self.marker}}
        if count:
            body["gpu_count"] = count
            body["required_capabilities"] = ["gpu"]
        return body

    def submit(self, body):
        key = str(uuid4())
        started = self.api.exchange("POST", "/v1/sandboxes", body, key, status=202)
        observed = started["sandbox"]
        sandbox = uuid(observed["id"])
        self.adopt(observed)
        require(observed.get("gpu_count") == body.get("gpu_count") and observed["image"] == body["image"],
                "public create receipt lost the requested device count or image")
        return sandbox, key, started["operation"]

    def start_trial(self, profile, image, count):
        body = self.sandbox_request(profile, image, count)
        sandbox, key, accepted = self.submit(body)
        operation = self.api.operation(accepted, sandbox)
        inspected = self.api.exchange("GET", "/v1/sandboxes/" + sandbox)
        require(inspected["id"] == sandbox and inspected["profile"] == PROFILE
                and inspected["state"] == "running" and inspected.get("gpu_count") == (count or None),
                "the public worker did not start the exact request")
        original = self.checker_json("--observe-sandbox", sandbox)
        binding_args = {"sandbox": sandbox, "count": count, "installation": self.installation, "node": self.args.node}
        verify_binding(original, **binding_args)
        if count:
            other_count = 2 if count == 1 else 1
            self.api.exchange("POST", "/v1/sandboxes", dict(body, gpu_count=other_count),
                              key, status=409, code="conflict")
        return body, key, sandbox, operation, original

    def finish_trial(self, trial):
        body, key, sandbox, operation, original = trial
        require(self.checker_json("--observe-sandbox", sandbox) == original, "public native binding changed")
        termination = self.terminate(sandbox)
        collected = self.checker_json("--observe-sandbox", sandbox)
        verify_binding(collected, original=original, sandbox=sandbox, count=body.get("gpu_count", 0),
                       installation=self.installation, node=self.args.node)
        delayed = self.api.exchange("POST", "/v1/sandboxes", body, key, status=202)
        require(delayed["sandbox"]["id"] == sandbox and delayed["sandbox"]["state"] == "terminated"
                and delayed["sandbox"]["cleanup"] == "complete" and delayed["operation"]["id"] == operation["id"]
                and self.checker_json("--observe-sandbox", sandbox) == collected,
                "delayed create replay reopened or changed the collected sandbox")
        del self.owned[sandbox]
        self.settled.add(sandbox)
        return {"createOperation": operation["id"], "original": original,
                "terminationOperation": termination, "collected": collected,
                "delayedCreateKeptOriginal": True}

    def ready_profile(self, *, gpu=True):
        health = self.api.exchange("GET", "/healthz")
        require(health["installation_id"] == self.installation and health["worker_ready"],
                "API is not connected to the candidate installation's ready worker")
        profiles = self.api.exchange("GET", "/v1/profiles")
        (profile,) = (record for record in profiles if record["id"] == PROFILE)
        require(profile["availability"] == "available" and profile["placement"] == "kubernetes"
                and profile["isolation"] == "gvisor" and "commands" in profile["capabilities"],
                "the candidate gVisor profile is not ready")
        require(("gpu" in profile["capabilities"]) == gpu,
                "the candidate gVisor profile has no verified GPU capability" if gpu
                else "the replacement worker advertised GPU before the live allocation drained")
        return profile

    def verified_capacity(self):
        private = self.checker_json(seconds=650)
        require(private["protocol"] == 1 and private["installationId"] == self.installation
                and private["node"] == self.args.node and private["image"] == self.args.image,
                "private GPU acceptance does not belong to the candidate installation")
        image = private["image"]
        count = len(private["allocated"]["cuda"]["devices"])
        require(1 <= count <= 16, "no positive private device allocation was verified")
        verified = verify_cuda(private["allocated"]["cuda"], private["allocated"]["cuda"]["challenge"], count)
        for trial, size, expected in (("zero", 0, set()), ("reallocated", count, verified)):
            cuda = private[trial]["cuda"]
            require(verify_cuda(cuda, cuda["challenge"], size) == expected, "private device set changed")
        return private, count, verified

    def trial(self, profile, image, count, expected_devices):
        trial = self.start_trial(profile, image, count)
        execution, receipt, devices = self.execute(trial[2], count)
        require(devices == expected_devices, "public workload did not receive the verified device set")
        return {**self.finish_trial(trial), "execution": execution, "cuda": receipt}

    def run(self):
        processes = self.processes()
        profile = self.ready_profile()
        private, count, verified = self.verified_capacity()
        image = private["image"]
        try:
            request = self.sandbox_request(profile, image, 1)
            for invalid in (0, 17):
                self.api.exchange("POST", "/v1/sandboxes", dict(request, gpu_count=invalid),
                                  str(uuid4()), status=400, code="invalid_request")
            self.api.exchange("POST", "/v1/sandboxes", dict(request, feature_limit=["commands"]),
                              str(uuid4()), status=422, code="unsupported_capability")
            zero = self.trial(profile, image, 0, set())
            allocated = self.trial(profile, image, count, verified)
            reallocated = self.trial(profile, image, count, verified)
            originals = [trial["original"] for trial in (zero, allocated, reallocated)]
            for field in ("podUid", "containerId", "runtimeId"):
                require(len({observation["native"][field] for observation in originals}) == 3,
                        f"public trials reused {field}")
            require(len({observation["allocation"]["submissionId"] for observation in originals}) == 3
                    and all(observation["allocation"]["namespaceUid"] == private["namespaceUid"]
                            and observation["native"]["certificateSha256"] == private["zero"]["native"]["certificateSha256"]
                            for observation in originals),
                    "public and private tests used different scope or node identity")
            require(self.processes() == processes, "control binaries or process identities changed")
        except BaseException:
            self.collect_on_error()
            raise
        return {"contract": "kubernetes-nvidia-public-lifecycle", "result": "passed",
                "source_commit": self.bundle.revision, "candidate_archive_sha256": self.bundle.archive_sha256,
                "checker_sha256": self.bundle.file_hashes["bin/goldenhoop-kube-nvidia-check"],
                "processes": processes, "profile": profile, "private": private, "zero": zero,
                "allocated": allocated, "reallocated": reallocated, "invalid_counts_refused": [0, 17],
                "gpu_denied_by_feature_ceiling": True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("archive", "bundle", "runtime-config", "token-file", "report"):
        parser.add_argument("--" + flag, type=Path, required=True)
    for flag in ("revision", "installation", "node", "api-url", "image"):
        parser.add_argument("--" + flag, required=True)
    parser.add_argument("--api-pid", type=int, required=True)
    parser.add_argument("--worker-pid", type=int, required=True)
    args = parser.parse_args()
    require(__debug__, "acceptance must run with bundle verification assertions enabled")
    require(not args.report.exists() and args.report.parent.is_dir(), "choose a new report beside an existing directory")
    require(re.fullmatch(r"[^\s]+@sha256:[a-f0-9]{64}", args.image), "pin the candidate NVIDIA image by digest")
    bundle = Bundle.verify(args.archive, args.bundle, args.revision)
    fingerprints = source_files(bundle.revision)
    api = Api(args.api_url, read_bounded(args.token_file, 1024).decode("ascii").strip())
    report = Contract(args, bundle, api).run()
    require(source_files(bundle.revision) == fingerprints, "candidate acceptance sources changed")
    report["source_files_sha256"] = fingerprints
    with args.report.open("x", encoding="utf-8") as stream:
        json.dump(report, stream, indent=2, sort_keys=True)
        stream.write("\n")


if __name__ == "__main__":
    main()
