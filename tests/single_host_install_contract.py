"""Install a source-bound candidate on a fresh Linux systemd runner and run gVisor."""
import argparse
import base64
import grp
import hashlib
import json
import os
from pathlib import Path
import pwd
import re
import secrets
import shutil
import sqlite3
import stat
import time
import traceback
from urllib.error import HTTPError
from urllib.request import ProxyHandler, Request, build_opener
from uuid import UUID, uuid4

from firecracker_guest_contract import digest, run
import single_host_benchmark_contract as benchmark


REPO = Path(__file__).resolve().parents[1]
USER = "goldenhoop-api"
API, WORKER = "goldenhoop-api.service", "goldenhoop-worker.service"
BIN = Path("/usr/local/libexec/goldenhoop")
CLI = Path("/usr/local/bin/goldenhoop")
CFG = Path("/etc/goldenhoop")
STATE = Path("/var/lib/goldenhoop-api")
ARTIFACTS = Path("/var/lib/goldenhoop-worker")
UNITS = {name: Path("/run/systemd/system") / name for name in (API, WORKER)}
BUNDLE = {"SOURCE_REVISION", "LICENSE", "INSTALL.md", "bin/goldenhoop", "bin/goldenhoopd", f"systemd/{API}",
          f"systemd/{WORKER}", "sysusers.d/goldenhoop.conf"}


def text(*argv, timeout=25):
    return run([str(arg) for arg in argv], timeout=timeout).decode().strip()


def absent(path):
    return not os.path.lexists(path)


def record_file(path, data, mode):
    descriptor = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, mode)
    with os.fdopen(descriptor, "wb") as file:
        file.write(data)
        os.fchmod(file.fileno(), mode)
        file.flush()
        os.fsync(file.fileno())


class Install:
    def __init__(self, args, report):
        self.report = report
        self.args = args
        self.token = secrets.token_urlsafe(48)
        self.opener = build_opener(ProxyHandler({}))
        self.address = None
        self.installation = None
        self.units = {}
        self.owned = {}
        self.uid = None
        self.started = False

    def bundle(self):
        root = self.args.bundle.resolve(strict=True)
        hashes = {}
        for line in (root / "SHA256SUMS").read_text(encoding="utf-8").splitlines():
            sha, name = line.split("  ", 1)
            assert name in BUNDLE and name not in hashes and re.fullmatch(r"[a-f0-9]{64}", sha)
            path = root / name
            assert path.is_file() and not path.is_symlink() and path.resolve().is_relative_to(root)
            assert digest(path) == sha, name
            hashes[name] = sha
        assert hashes.keys() == BUNDLE
        assert (root / "SOURCE_REVISION").read_text().strip() == self.args.source_commit
        for name in (f"systemd/{API}", f"systemd/{WORKER}", "sysusers.d/goldenhoop.conf"):
            assert hashes[name] == digest(REPO / "packaging" / name)
        self.report["candidate_files_sha256"] = hashes
        return root

    def stage_package(self):
        root = self.bundle()
        assert all(absent(path) for path in (BIN, CLI, CFG, STATE, ARTIFACTS, *UNITS.values())), "fresh host paths required"
        assert all(absent(Path("/etc/systemd/system") / unit) for unit in UNITS)
        assert not any(p.pw_name == USER for p in pwd.getpwall())
        assert not any(g.gr_name == USER for g in grp.getgrall())
        [agent] = json.loads(text("docker", "image", "inspect", self.args.image))
        assert agent["Config"]["Labels"]["dev.goldenhoop.fixture"] == self.args.owner
        assert re.fullmatch(r"sha256:[0-9a-f]{64}", agent["Id"])
        assert agent["RepoTags"] == [self.args.image]
        assert "runsc" in json.loads(text("docker", "info", "--format", "{{json .Runtimes}}"))
        self.image_id = agent["Id"]
        text("systemd-sysusers", root / "sysusers.d/goldenhoop.conf")
        self.uid = pwd.getpwnam(USER).pw_uid
        assert self.uid and grp.getgrnam(USER).gr_gid == pwd.getpwnam(USER).pw_gid
        if absent(BIN.parent):
            BIN.parent.mkdir(mode=0o755)
            self.owned[BIN.parent] = BIN.parent.stat().st_ino
        for directory in (BIN, CFG):
            directory.mkdir(mode=0o700)
            self.owned[directory] = directory.stat().st_ino
        for relative, destination in (("bin/goldenhoopd", BIN / "goldenhoopd"), ("bin/goldenhoop", CLI)):
            assert absent(destination)
            text("install", "-o", "root", "-g", "root", "-m", "0755", root / relative, destination)
            self.owned[destination] = destination.stat().st_ino
            assert digest(destination) == self.report["candidate_files_sha256"][relative]
        # Root owns libexec but the installed nonroot API can execute the binary.
        BIN.chmod(0o755)
        record_file(CFG / "bootstrap-token", (self.token + "\n").encode(), 0o600)
        record_file(CFG / "api.env", b"GOLDENHOOP_LISTEN=127.0.0.1:0\n", 0o600)
        record_file(CFG / "worker.env", f"GOLDENHOOP_AGENT_IMAGE={self.image_id}\n".encode(), 0o600)
        for name, destination in UNITS.items():
            record_file(destination, (root / "systemd" / name).read_bytes(), 0o644)
            self.units[name] = destination.stat().st_ino
        self.report["agent_image_id"] = self.image_id
        return root

    def start_package(self):
        text("systemctl", "daemon-reload")
        self.started = True
        text("systemctl", "start", WORKER, timeout=165)

    def prepare(self):
        self.stage_package()
        self.start_package()

    def status(self, unit, name):
        return text("systemctl", "show", unit, "--property=" + name, "--value")

    def active_instance(self, unit):
        output = text("systemctl", "show", unit, "--property=ActiveState,MainPID,InvocationID")
        state = dict(line.split("=", 1) for line in output.splitlines())
        pid = int(state.get("MainPID") or 0)
        invocation = state.get("InvocationID", "")
        if (state.get("ActiveState") == "active" and pid > 1
                and re.fullmatch(r"[0-9a-f]{32}", invocation) and int(invocation, 16)):
            return pid, invocation
        return None

    def ready(self, unit, role, previous=0, *, legacy=False):
        until = time.monotonic() + 100
        while time.monotonic() < until:
            instance = self.active_instance(unit)
            if instance is not None and instance[0] != previous:
                pid, invocation = instance
                # Persistent journals can contain earlier starts of this unit with the same PID.
                output = text("journalctl", "-b", "-u", unit, f"_PID={pid}",
                              f"_SYSTEMD_INVOCATION_ID={invocation}", "-n", "40", "--no-pager", "-o", "cat")
                for line in output.splitlines():
                    if line.startswith("{"):
                        event = json.loads(line)
                        if event.get("event") == role + "_started":
                            try:
                                cmdline = Path(f"/proc/{pid}/cmdline").read_bytes()
                                environ = Path(f"/proc/{pid}/environ").read_bytes()
                            except (FileNotFoundError, ProcessLookupError):
                                if self.active_instance(unit) == instance:
                                    raise
                                break
                            if self.active_instance(unit) != instance:
                                break
                            if legacy:
                                assert "metadata_backend" not in event, "the pinned legacy event shape differs"
                            else:
                                assert event["metadata_backend"] == "sqlite"
                            identity = str(UUID(event["installation_id"]))
                            assert self.installation in (None, identity), f"{unit}: installation ID changed to {identity}"
                            self.installation = identity
                            token = self.token.encode()
                            assert token not in cmdline
                            if legacy and role == "api":
                                assert b"GOLDENHOOP_API_TOKEN=" + token in environ.split(b"\x00")
                            else:
                                assert token not in environ
                            if role == "api":
                                self.address = "http://" + event["address"]
                                assert re.fullmatch(r"http://127\.0\.0\.1:[1-9][0-9]*", self.address)
                            return pid
            time.sleep(.25)
        raise RuntimeError(f"{unit} did not publish the expected readiness")

    def request(self, method, route, *, body=None, status=200, auth=True, key=None, raw=False):
        headers = {"Content-Type": "application/json"}
        if auth:
            headers["Authorization"] = "Bearer " + self.token
        if key is not None:
            headers["Idempotency-Key"] = key
        data = None if body is None else json.dumps(body).encode()
        request = Request(self.address + route, data=data, method=method, headers=headers)
        try:
            response = self.opener.open(request, timeout=25)
        except HTTPError as error:
            response = error
        with response:
            value = response.read(2 * 1024 * 1024 + 1)
            assert response.status == status, f"{method} {route} returned {response.status}, expected {status}"
            assert len(value) <= 2 * 1024 * 1024
            return value if raw else json.loads(value) if value else None

    def poll(self, path, observed, message, timeout=35):
        until = time.monotonic() + timeout
        while time.monotonic() < until:
            value = self.request("GET", path)
            if observed(value):
                return value
            if isinstance(value, dict) and value.get("state") in ("failed", "timed_out", "cancelled"):
                raise RuntimeError(f"{message}: {value.get('state')}")
            time.sleep(.12)
        raise RuntimeError(message)

    def operation(self, value):
        return self.poll("/v1/operations/" + value["id"], lambda x: x["state"] == "succeeded", "operation did not complete")

    def docker_ids(self, sandbox=None):
        assert self.installation is not None
        filters = ["--filter", f"label=dev.goldenhoop.installation={self.installation}"]
        if sandbox:
            filters += ["--filter", f"label=dev.goldenhoop.sandbox={sandbox}"]
        return text("docker", "ps", "-aq", "--no-trunc", *filters).splitlines()

    def runtime(self, sandbox):
        [identifier] = self.docker_ids(sandbox)
        [item] = json.loads(text("docker", "inspect", identifier))
        assert item["Id"] == identifier and item["State"]["Running"] and item["State"]["Pid"] > 1
        host = item["HostConfig"]
        assert item["Image"] == self.image_id and host["Runtime"] == "runsc" and host["NetworkMode"] == "none"
        assert self.token not in json.dumps(item["Config"])
        assert not any(mount["Source"].endswith("docker.sock") for mount in item["Mounts"])
        return {"container_id": identifier, "pid": item["State"]["Pid"], "runtime": "runsc", "image_id": item["Image"],
                "host_limits": {"cpu_nanocpus": host["NanoCpus"], "memory_bytes": host["Memory"], "pids": host["PidsLimit"]}}

    def api_docker_socket_boundary(self, pid):
        engine = Path("/run/docker.sock")
        host = engine.stat()
        masked = (Path(f"/proc/{pid}/root") / engine.relative_to("/")).stat()
        assert stat.S_ISSOCK(host.st_mode), "the fixture host has no original Docker socket"
        assert (host.st_dev, host.st_ino) != (masked.st_dev, masked.st_ino), "API sees the original Docker socket inode"
        assert masked.st_mode & 0o777 == 0, "the masked socket path is accessible"
        # systemd can bind an inaccessible socket over an original socket. The
        # inode and an actual connect as the service owner prove the boundary.
        probe = '''import errno, json, os, socket, sys
with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as handle:
    handle.settimeout(2)
    try:
        handle.connect(sys.argv[1])
    except OSError as error:
        if error.errno not in (errno.EACCES, errno.EPERM, errno.ENOENT, errno.ECONNREFUSED):
            raise
        print(json.dumps({'uid': os.geteuid(), 'connect_errno': error.errno}))
    else:
        raise RuntimeError('the unprivileged API user connected to the runtime socket')
'''
        observed = json.loads(text("nsenter", f"--mount=/proc/{pid}/ns/mnt", "--", "setpriv",
                                   "--reuid", self.uid, "--regid", pwd.getpwnam(USER).pw_gid,
                                   "--clear-groups", "/usr/bin/python3", "-IB", "-c", probe, engine))
        assert observed["uid"] == self.uid, "socket probe ran under a different UID"
        return {**observed, "host_socket_inode": [host.st_dev, host.st_ino],
                "masked_inode": [masked.st_dev, masked.st_ino], "masked_is_socket": stat.S_ISSOCK(masked.st_mode)}

    def exercise(self):
        self.prepare()
        api, worker = self.ready(API, "api"), self.ready(WORKER, "worker")
        uid = lambda pid: int(re.search(r"^Uid:\s+(\d+)", Path(f"/proc/{pid}/status").read_text(), re.M)[1])
        assert uid(api) == self.uid and uid(worker) == 0, "API or worker service identity differs"
        self.report["api_docker_socket_boundary"] = self.api_docker_socket_boundary(api)
        db = STATE / "control.db"
        assert db.stat().st_uid == self.uid and db.stat().st_mode & 0o777 == 0o600, "SQLite file ownership or access differs"
        assert self.request("GET", "/v1/profiles", status=401, auth=False)["code"] == "unauthorized"
        profiles = self.poll("/v1/profiles", lambda x: any(p["id"] == "local-gvisor" and p["availability"] == "available" for p in x),
                             "installed gVisor profile unavailable")
        [inactive] = [p for p in profiles if p["id"] == "local-runc-dev"]
        assert inactive["availability"] == "unavailable"
        before = set(self.docker_ids())
        denied = self.request("POST", "/v1/sandboxes", body={"profile": "local-runc-dev", "image": self.args.image},
                              key=str(uuid4()), status=503)
        assert denied["code"] == "backend_unavailable" and set(self.docker_ids()) == before
        created = self.request("POST", "/v1/sandboxes", body={"profile": "local-gvisor", "image": self.args.image,
                               "ttl_seconds": 300, "resources": {"cpu_millis": 1000, "memory_bytes": 268435456, "pids": 128}},
                               key=str(uuid4()), status=202)
        sid = str(UUID(created["sandbox"]["id"]))
        path = "/v1/sandboxes/" + sid
        self.operation(created["operation"])
        original = self.runtime(sid)
        payload = bytes(range(256)) * 8
        self.request("PUT", path + "/files", body={"path": "proof.bin", "data_base64": base64.b64encode(payload).decode()}, status=204)
        command_key = str(uuid4())
        command = {"argv": ["python3", "-c",
                   "from pathlib import Path; assert Path('/workspace/proof.bin').read_bytes() == bytes(range(256)) * 8\n"
                   "with Path('/workspace/launches').open('ab') as f: f.write(b'x')\n"
                   "print('checked')"], "timeout_seconds": 12}
        def submit_proof():
            return self.request("POST", path + "/commands", body=command, key=command_key, status=202)

        execution = submit_proof()
        assert submit_proof()["id"] == execution["id"]
        executed = self.poll("/v1/executions/" + execution["id"], lambda x: x["state"] == "succeeded", "guest proof command failed")
        assert executed["exit_code"] == 0 and executed["cleanup"] == "complete"
        captured = self.request("POST", path + "/artifacts", body={"path": "proof.bin"}, key=str(uuid4()), status=202)
        self.operation(captured["operation"])
        artifact = "/v1/artifacts/" + str(UUID(captured["artifact"]["id"]))
        checksum = hashlib.sha256(payload).hexdigest()
        assert self.request("GET", artifact)["sha256"] == checksum
        [blob] = [entry for entry in (ARTIFACTS / "artifacts").rglob("*")
                  if entry.is_file() and not entry.is_symlink() and entry.stat().st_size == len(payload)
                  and digest(entry) == checksum]

        # Jammy systemd 249 calls the main-process selector --kill-who.
        selector = "--kill-whom" if "--kill-whom=" in text("systemctl", "--help") else "--kill-who"
        text("systemctl", "kill", selector + "=main", "--signal=SIGKILL", WORKER)
        replacement = self.ready(WORKER, "worker", previous=worker)
        assert not Path(f"/proc/{worker}").exists() and self.runtime(sid) == original
        text("systemctl", "restart", API, timeout=55)
        recovered_api = self.ready(API, "api", previous=api)
        assert int(self.status(WORKER, "MainPID")) == replacement and self.runtime(sid) == original
        replay = submit_proof()
        assert replay["id"] == execution["id"] and replay["state"] == "succeeded"
        assert base64.b64decode(self.request("GET", path + "/files?path=launches")["data_base64"]) == b"x"
        stream = self.request("GET", "/v1/executions/" + execution["id"] + "/events", raw=True)
        events = [json.loads(line[5:]) for line in stream.splitlines() if line.startswith(b"data:")]
        assert [e["kind"] for e in events].count("completed") == 1 and events[-1]["kind"] == "completed"
        assert b"".join(base64.b64decode(e["data"]["data"], validate=True)
                        for e in events if e["kind"] == "stdout") == b"checked\n"
        assert base64.b64decode(self.request("GET", path + "/files?path=proof.bin")["data_base64"]) == payload
        assert self.request("GET", artifact + "/content", raw=True) == payload
        self.operation(self.request("DELETE", path, key=str(uuid4()), status=202))
        assert self.request("GET", path)["cleanup"] == "complete" and not self.docker_ids(sid)
        self.operation(self.request("DELETE", artifact, key=str(uuid4()), status=202))
        removed = self.request("GET", artifact)
        assert removed["state"] == "deleted" and removed["cleanup"] == "complete" and absent(blob)
        self.report.update(installation=self.installation, api_pids=[api, recovered_api], worker_pids=[worker, replacement],
                           api_uid=self.uid, original_runtime=original, actual_command_succeeded=True,
                           disabled_runtime_refused=True, file_and_artifact_retained_after_restart=True,
                           original_container_and_artifact_collected=True)

    def cleanup(self):
        for name, inode in self.units.items():
            assert UNITS[name].lstat().st_ino == inode
        if self.started:
            # Keep the API available while stopping reconciliation. Never
            # touch an engine or runtime that preceded the fresh install.
            text("systemctl", "stop", WORKER, timeout=105)
            text("systemctl", "stop", API, timeout=50)
            assert all(self.status(name, "MainPID") == "0" for name in self.units)
            db = STATE / "control.db"
            if self.installation is None and db.is_file() and db.stat().st_uid == self.uid:
                with sqlite3.connect(db.as_uri() + "?mode=ro", uri=True) as connection:
                    stored = connection.execute("SELECT value FROM meta WHERE key='installation_id'").fetchone()
                if stored is not None:
                    self.installation = str(UUID(stored[0]))
        if self.installation is not None:
            for identifier in self.docker_ids():
                assert re.fullmatch(r"[a-f0-9]{64}", identifier)
                [item] = json.loads(text("docker", "inspect", identifier))
                assert item["Id"] == identifier and item["Config"]["Labels"]["dev.goldenhoop.installation"] == self.installation
                text("docker", "rm", "-f", identifier)
            label = f"label=dev.goldenhoop.installation={self.installation}"
            for name in text("docker", "volume", "ls", "-q", "--filter", label).splitlines():
                [volume] = json.loads(text("docker", "volume", "inspect", name))
                assert volume["Labels"]["dev.goldenhoop.installation"] == self.installation
                text("docker", "volume", "rm", name)
            assert not self.docker_ids() and not text("docker", "volume", "ls", "-q", "--filter", label)
        for name, inode in self.units.items():
            assert UNITS[name].lstat().st_ino == inode
            UNITS[name].unlink()
            assert absent(UNITS[name])
        if self.units:
            text("systemctl", "daemon-reload")
        if self.started and self.uid is not None:
            for directory, owner in ((STATE, self.uid), (ARTIFACTS, 0)):
                if not absent(directory):
                    assert directory.is_dir() and not directory.is_symlink() and directory.stat().st_uid == owner
                    shutil.rmtree(directory)
                    assert absent(directory)
        for path, inode in reversed(tuple(self.owned.items())):
            assert path.lstat().st_ino == inode and not path.is_symlink()
            if path == CFG:
                assert {p.name for p in path.iterdir()} <= {"api.env", "worker.env", "bootstrap-token"}
                shutil.rmtree(path)
            elif path in (BIN, BIN.parent):
                path.rmdir()
            else:
                path.unlink()
            assert absent(path)
        if self.uid is not None:
            assert pwd.getpwnam(USER).pw_uid == self.uid
            text("userdel", USER)
            if any(group.gr_name == USER for group in grp.getgrall()):
                text("groupdel", USER)
            assert not any(user.pw_name == USER for user in pwd.getpwall())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("bundle", "output"):
        parser.add_argument("--" + key, required=True, type=Path)
    for key in ("source-commit", "image", "owner"):
        parser.add_argument("--" + key, required=True)
    parser.add_argument("--benchmark-output", type=Path)
    parser.add_argument("--runsc-bin", type=Path)
    parser.add_argument("--benchmark-samples", default=20, type=int)
    parser.add_argument("--benchmark-concurrency", default=4, type=int)
    parser.add_argument("--manual-mode", choices=("quick", "baseline"))
    parser.add_argument("--manual-profile", choices=("off", "burst", "steady", "agent"), default="off")
    parser.add_argument("--manual-output", type=Path)
    parser.add_argument("--matrix-seconds", type=int)
    parser.add_argument("--runner-image")
    parser.add_argument("--runner-image-version")
    args = parser.parse_args()
    if args.matrix_seconds is not None and (not args.manual_mode or not 0 <= args.matrix_seconds <= 3600):
        parser.error("the optional matrix requires manual measurement and 0 to 3600 seconds")
    if (bool(args.manual_mode) != bool(args.manual_output) or
            (not args.manual_mode and args.manual_profile != "off") or
            (args.manual_mode and (args.benchmark_output or args.output == args.manual_output / "report.json"))):
        parser.error("manual measurement requires a mode, its own output directory and no release benchmark")
    if bool(args.benchmark_output or args.manual_output) != bool(args.runsc_bin) or args.benchmark_output == args.output:
        parser.error("provide a distinct benchmark output and the runsc binary together")
    if args.benchmark_output and not (2 <= args.benchmark_samples <= 48
                                     and 2 <= args.benchmark_concurrency <= min(8, args.benchmark_samples)):
        parser.error("benchmark requires 2–48 samples per group and concurrent clients between 2 and min(8, samples)")
    assert __debug__ and os.geteuid() == 0
    assert re.fullmatch(r"[a-f0-9]{40}", args.source_commit) and re.fullmatch(r"[0-9]+-[0-9]+", args.owner)
    assert text("git", "-c", f"safe.directory={REPO}", "-C", REPO, "rev-parse", "HEAD") == args.source_commit
    report = {"result": "failed", "cleanup": "unknown", "source_commit": args.source_commit,
              "scope": "installed single host SQLite, local artifacts, actual Docker gVisor"}
    tracked = ("Cargo.lock", "Cargo.toml", "crates/control/src/main.rs", "crates/control/src/service.rs",
               "packaging/systemd/goldenhoop-api.service", "packaging/systemd/goldenhoop-worker.service",
               "packaging/sysusers.d/goldenhoop.conf", "tests/single_host_install_contract.py",
               "tests/single_host_benchmark_contract.py", ".github/actions/ci-installation/action.yml",
               "docs/single-host-installation.md", "docs/lifecycle-benchmark.md")
    report["source_files_sha256"] = {name: digest(REPO / name) for name in tracked}
    benchmark_report = None
    manual_report = None
    if args.manual_mode:
        import manual_benchmark as manual
        manual.validate_dispatch(args)
        args.manual_output.mkdir(parents=True, exist_ok=True)
        if any(args.manual_output.iterdir()):
            parser.error("manual output directory must be empty")
        manual_report = manual.new_report(args)
        manual.save(args.manual_output, manual_report)
    if args.benchmark_output:
        benchmark_report = dict(suite="installed_host_lifecycle_benchmark", result="failed", cleanup="unknown",
                                source_commit=args.source_commit, source_files_sha256=report["source_files_sha256"])
    fixture = Install(args, report)
    try:
        fixture.exercise()
        report["result"] = "passed"
        if benchmark_report is not None:
            try:
                if benchmark.exercise(fixture, args, benchmark_report):
                    benchmark_report["result"] = "passed"
                else:
                    benchmark_report["error"] = "at least one benchmark attempt failed"
            except Exception as error:
                benchmark_report["error"] = f"{type(error).__name__}: {error}".replace(fixture.token, "[redacted]")
        if manual_report is not None:
            manual.exercise(fixture, args, manual_report)
            if args.matrix_seconds is not None:
                import performance_matrix
                performance_matrix.installed(fixture, args)
    except Exception as error:
        report["error"] = f"{type(error).__name__}: {error}".replace(fixture.token, "[redacted]")
        report["failure_site"] = [dict(file=Path(frame.filename).name, line=frame.lineno, function=frame.name)
                                  for frame in traceback.extract_tb(error.__traceback__)[-6:]]
        if benchmark_report is not None:
            benchmark_report["error"] = "the installed workload failed before the benchmark started"
        if manual_report is not None:
            manual_report.update(result="failed", error=report["error"], failure_site=report["failure_site"])
    finally:
        try:
            fixture.cleanup()
            report["cleanup"] = "complete"
        except Exception as error:
            report.update(result="failed", cleanup_error=str(error).replace(fixture.token, "[redacted]"))
    def write_receipt(path, value):
        path.parent.mkdir(parents=True, exist_ok=True)
        with path.open("x", encoding="utf-8") as file:
            json.dump(value, file, indent=2, sort_keys=True)
            file.write("\n")

    write_receipt(args.output, report)
    if manual_report is not None:
        manual_report.update(cleanup=report["cleanup"], finished_at=manual.utc_now())
        if report["cleanup"] != "complete":
            manual_report.update(result="failed", cleanup_error=report["cleanup_error"])
        manual.save(args.manual_output, manual_report)
    print(json.dumps(report))
    if benchmark_report is not None:
        benchmark_report["cleanup"] = report["cleanup"]
        if report["cleanup"] != "complete":
            benchmark_report.update(result="failed", cleanup_error=report["cleanup_error"])
        write_receipt(args.benchmark_output, benchmark_report)
        groups = [{"name": group["name"], **group.get("summary", {})} for group in benchmark_report.get("groups", [])]
        print(json.dumps({"suite": benchmark_report["suite"], "result": benchmark_report["result"], "groups": groups}))
    return int(report["result"] != "passed" or
               (benchmark_report is not None and benchmark_report["result"] != "passed") or
               (manual_report is not None and manual_report["result"] != "passed"))


if __name__ == "__main__":
    raise SystemExit(main())
