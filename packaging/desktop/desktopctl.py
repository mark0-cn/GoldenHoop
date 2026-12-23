#!/usr/bin/python3
"""Install and operate one loopback-only native GoldenHoop desktop on this Linux host."""
import argparse
import base64
from contextlib import closing, contextmanager
import ctypes
import errno
import hashlib
import http.client as http_client
import ipaddress
import json
import os
from pathlib import Path
import platform
import re
import secrets
import shutil
import socket
import sqlite3
import stat
import struct
import subprocess
import sys
import tempfile
import time
from urllib import error
from urllib.parse import urlsplit
import uuid
import zlib

ETC = Path("/etc/goldenhoop-desktop")
OPT = Path("/opt/goldenhoop-desktop")
STATE = Path("/var/lib/gh-desktop")
NATIVE = STATE / "n"  # AF_UNIX includes the jail's UUID and the longest vsock filename.
API_DATA = Path("/var/lib/goldenhoop-desktop-api")
DATABASE = API_DATA / "control.db"
UNITS = Path("/etc/systemd/system")
COMMAND = Path("/usr/local/bin/goldenhoop-desktop")
API, WORKER = "goldenhoop-desktop-api.service", "goldenhoop-desktop-worker.service"
MANAGER = "goldenhoop-firecracker@{}.service"
PORT = 17892
ADDRESS = f"127.0.0.1:{PORT}"
ORIGIN = "http://" + ADDRESS
VERSION = re.compile(r"(?:0|[1-9][0-9]{0,19})(?:\.(?:0|[1-9][0-9]{0,19})){2}(?:-(?:alpha|beta|rc)\.[1-9][0-9]{0,19})?")
FILES = {"install.sh", "desktopctl.py", "manifest.json", "dependencies.json", "LICENSE", "USAGE.txt",
         "bin/goldenhoopd", "bin/goldenhoop", "bin/goldenhoop-firecracker", "viewer.json",
         "boot/firecracker", "boot/jailer", "boot/kernel", "boot/rootfs.ext4",
         "config/policy.json", "config/firecracker-instance.service"}
MANIFEST = "manifest.json"
MARKER = "install.json"


def need(condition, message):
    if not condition:
        raise ValueError(message)


def document(value):
    return (json.dumps(value, indent=2, sort_keys=True) + "\n").encode()


def command(*args, timeout=120, file_limit=None):
    options = {}
    if file_limit is not None:
        # Only the downloader inherits this bound. An oversized S3 object must
        # not exhaust the filesystem before we can check the downloaded file.
        import resource
        current, _ = resource.getrlimit(resource.RLIMIT_FSIZE)
        if current == resource.RLIM_INFINITY or file_limit < current:
            options["preexec_fn"] = lambda: resource.setrlimit(resource.RLIMIT_FSIZE, (file_limit, file_limit))
    return subprocess.run([str(x) for x in args], check=True, text=True, stdout=subprocess.PIPE,
                          timeout=timeout, **options).stdout.strip()


def sc(*args, timeout=120):
    return command("/usr/bin/systemctl", *args, timeout=timeout)


def unit_property(unit, prop):
    p = subprocess.run(["/usr/bin/systemctl", "show", unit, "-p", prop, "--value"], text=True,
                       stdout=subprocess.PIPE, timeout=20)
    # A systemd version can return EXIT_UNKNOWN when querying a nonexistent unit.
    if p.returncode not in (0, 4):
        p.check_returncode()
    return p.stdout.strip()


def sha(path):
    h = hashlib.sha256()
    with path.open("rb") as stream:
        for b in iter(lambda: stream.read(1024*1024), b""):
            h.update(b)
    return h.hexdigest()


def identity(value):
    need(isinstance(value, str) and str(uuid.UUID(value)) == value, "noncanonical installation/resource UUID")
    return value


def metadata(source):
    data = json.loads((source / MANIFEST).read_bytes())
    need(data["schema"] == 1 and data["product"] == "goldenhoop-desktop" and data["platform"] == "linux-amd64"
         and VERSION.fullmatch(data["version"]) and re.fullmatch("[a-f0-9]{40}", data["source_commit"]),
         "unexpected desktop bundle manifest")
    need(set(data["files"]) == FILES - {MANIFEST}, "incomplete desktop bundle")
    for row in data["files"].values():
        need(type(row["size"]) is int and row["size"] > 0 and re.fullmatch("[a-f0-9]{64}", row["sha256"]),
             "invalid desktop asset record")
    return data


def trusted_parent(path):
    for parent in reversed(path.parents):
        info = parent.lstat()
        need(stat.S_ISDIR(info.st_mode) and info.st_uid == 0 and not info.st_mode & 0o022,
             f"untrusted installation directory {parent}")


def private_dir(path, mode=0o700):
    trusted_parent(path)
    try:
        path.mkdir(mode=mode)
    except FileExistsError:
        pass
    else:
        path.chmod(mode)  # install.sh uses a deliberately restrictive umask.
    info = path.lstat()
    need(stat.S_ISDIR(info.st_mode) and info.st_uid == 0 and stat.S_IMODE(info.st_mode) == mode,
         f"unexpected permissions or owner: {path}")


def exists(path):
    return os.path.lexists(path)


def safe_regular(path):
    info = path.lstat()
    need(stat.S_ISREG(info.st_mode) and info.st_uid == 0 and not info.st_mode & 0o022 and info.st_nlink == 1,
         f"refusing foreign, linked or writable file: {path}")
    return info


def publish(staged, path):
    """An interrupted publish leaves either the private staging file or the single-link final file."""
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.renameat2(-100, os.fsencode(staged), -100, os.fsencode(path), 1) != 0:  # RENAME_NOREPLACE
        code = ctypes.get_errno()
        raise OSError(code, os.strerror(code), path)


def put(path, data, mode):
    """Publish without ever overwriting an existing file; identical owned bytes are resumable."""
    trusted_parent(path)
    if exists(path):
        info = safe_regular(path)
        need(stat.S_IMODE(info.st_mode) == mode and path.read_bytes() == data, f"existing file differs: {path}")
        return
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as out:
        tmp = Path(out.name)
        try:
            out.write(data)
            out.flush()
            os.fsync(out.fileno())
            os.fchmod(out.fileno(), mode)
            publish(tmp, path)
        finally:
            tmp.unlink(missing_ok=True)


def ensure_assets(src, dest, manifest, check=False):
    for name, record in manifest["files"].items():
        f = src / name
        need(f.resolve() == src.resolve() / name and stat.S_ISREG(f.lstat().st_mode)
             and f.stat().st_size == record["size"], f"wrong or linked payload: {name}")
        mode = payload_mode(name)
        if check:
            need(sha(f) == record["sha256"], f"digest mismatch: {name}")
            continue
        target = dest / name
        if target.parent != dest:
            private_dir(target.parent, 0o755)
        if exists(target):
            info = safe_regular(target)
            need(stat.S_IMODE(info.st_mode) == mode and sha(target) == record["sha256"],
                 f"existing payload differs: {name}")
            continue
        # Copy into a private temporary file and verify those very bytes before making it visible.
        with tempfile.NamedTemporaryFile(dir=target.parent, delete=False) as out:
            tmp = Path(out.name)
            try:
                with f.open("rb") as inp:
                    shutil.copyfileobj(inp, out, length=1024*1024)
                out.flush()
                os.fsync(out.fileno())
                need(sha(tmp) == record["sha256"], f"digest mismatch: {name}")
                os.fchmod(out.fileno(), mode)
                publish(tmp, target)
            finally:
                tmp.unlink(missing_ok=True)


def requirements(both=None):
    import fcntl
    need(sys.platform == "linux" and platform.machine() == "x86_64" and os.geteuid() == 0,
         "requires root on a Linux x86-64 host")
    need(Path("/proc/1/exe").resolve().name == "systemd" and Path("/sys/fs/cgroup/cgroup.controllers").is_file(),
         "requires a systemd host and unified cgroup v2")
    need(int(sc("--version").split()[1]) >= 254, "systemd 254 or newer is required")
    with os.scandir("/proc/1/fd") as fds:
        need(next(fds, None) is not None, "systemd descriptors are inaccessible")
    with open("/dev/kvm", "rb+", buffering=0) as kvm:
        need(fcntl.ioctl(kvm, 0xae00) == 12, "KVM API version 12 is required")
    if both is not None:
        need(re.fullmatch("sha256:[a-f0-9]{64}", both), "expected a verified immutable local agent image ID")
        args = ["/usr/bin/docker", "--host", "unix:///var/run/docker.sock"]
        need(command(*args, "image", "inspect", "--format", "{{.Id}}", both) == both
             and "runsc" in json.loads(command(*args, "info", "--format", "{{json .Runtimes}}")),
             "local Docker agent image or registered runsc runtime is missing")


def server_owns_connection(local_port, dest):
    pid = sc("show", API, "-p", "MainPID", "--value")
    need(pid.isdigit() and int(pid) > 1, "local API is not running")
    proc = Path("/proc") / pid
    need(os.path.samefile(proc / "exe", dest/"bin/goldenhoopd"), "local API executable differs from the installation")
    # Check the other end of this established connection, not just a previously observed listener.
    def owns():
        expected = {"socket:["+r[9]+"]" for r in (line.split() for line in Path("/proc/net/tcp").read_text().splitlines()[1:])
                    if r[1:4] == [f"0100007F:{PORT:04X}", f"0100007F:{local_port:04X}", "01"] and r[9] != "0"}
        for entry in (proc/"fd").iterdir():
            try:
                if os.readlink(entry) in expected:
                    return True
            except FileNotFoundError:
                continue
        return False
    poll(owns, 3, "connected peer is not the installed API")


def http(path, method="GET", data=None, key=None):
    dest = OPT / marked()["version"]
    conn = http_client.HTTPConnection("127.0.0.1", PORT, timeout=30)
    try:
        conn.connect()
        server_owns_connection(conn.sock.getsockname()[1], dest)
        headers = {"Authorization":"Bearer "+(ETC/"token").read_text().strip(),"Content-Type":"application/json"}
        if key is not None:
            headers["Idempotency-Key"] = key
        conn.request(method, path, body=None if data is None else document(data), headers=headers)
        result = conn.getresponse()
        if not 200 <= result.status < 300:
            raise error.HTTPError(ORIGIN+path, result.status, "local API rejected the request", None, None)
        raw = result.read(2**20)
        return json.loads(raw) if raw else None
    finally:
        conn.close()


def poll(test, limit, label):
    end = time.monotonic() + limit
    while True:
        value = test()
        if value:
            return value
        need(time.monotonic() < end, "timed out: " + label)
        time.sleep(0.5)


def profile_ok(profiles, both):
    good = {p["id"]:set(p["capabilities"]) for p in profiles if p["availability"] == "available"}
    return ({"commands", "files", "memory_snapshot"} <= good.get("local-firecracker", set())
            and (both is None or "commands" in good.get("local-gvisor", set())))


def ready():
    state = marked()
    i = identity((ETC / "installation-id").read_text().strip())
    if "control_installation" in state:
        need(i == state["control_installation"] and namespace_ready(), "KVM node manager is not ready")
        return {"installation_id":i, "version":state["version"], **endpoint(state)}
    health = http("/healthz")
    need(health["installation_id"] == i and health["version"] == state["version"] and health["worker_ready"],
         "API version, worker readiness or installation identity mismatch")
    need(profile_ok(http("/v1/profiles"), state["both"]), "missing ready Firecracker desktop or requested Docker profile")
    if state["commands_only"]:
        try:
            http("/desktop/defaults.json")
        except error.HTTPError as exc:
            if exc.code != 404:
                raise
        else:
            raise ValueError("desktop entry is exposed by a command-only installation")
    return {"installation_id":i, "version":state["version"], **endpoint(state)}


def endpoint(state):
    if "control_installation" in state:
        return {"mode":"kubernetes-node","firecrackerConfig":str(ETC/"firecracker.json"),
                "desktopPlacement":str(ETC/"kubernetes.json"),
                "desktopAssets":str(OPT/state["version"]/"viewer.json")}
    if state["commands_only"]:
        return {"mode":"commands-only", "endpoint":ORIGIN}
    return {"mode":"both" if state["both"] else "firecracker", "workbench":ORIGIN+"/desktop/"}


def marked():
    marker = ETC / MARKER
    trusted_parent(marker)
    need(stat.S_IMODE(safe_regular(marker).st_mode) == 0o600, "unsafe install receipt")
    value = json.loads(marker.read_bytes())
    need(value.get("product") == "goldenhoop-desktop" and VERSION.fullmatch(value["version"])
         and re.fullmatch("[a-f0-9]{64}", value["manifest"]) and
         type(value["commands_only"]) is bool and (value["both"] is None or
         (not value["commands_only"] and re.fullmatch("sha256:[a-f0-9]{64}", value["both"]))), "invalid install receipt")
    return value


def validate_loaded(unit):
    fragment = unit_property(unit, "FragmentPath")
    need(fragment == str(UNITS/unit), f"systemd is not loading the installed unit: {unit}")
    for path in unit_property(unit, "DropInPaths").split():
        need(not Path(path).parent.name.startswith(("goldenhoop-", "goldenhoop.")),
             "a local unit override must be reconciled first: " + unit)


def payload_mode(name):
    if name.startswith("bin/") or name in ("boot/firecracker", "boot/jailer", "install.sh"):
        return 0o555
    return 0o400 if name.startswith("boot/") else 0o444


def units(dest, image, i=None, both=None, commands_only=False, scheduled=False, node_only=False):
    daemon = dest / "bin/goldenhoopd"
    common = f"Type=notify\nNotifyAccess=main\nUMask=0077\nKillSignal=SIGINT\nRestart=on-failure\nRestartSec=2s\n"
    enabled = "\n[Install]\nWantedBy=multi-user.target\n"
    api = ("[Unit]\nDescription=GoldenHoop desktop local API\n[Service]\n" + common
           + "DynamicUser=yes\nUser=gh-desktop-api\nStateDirectory=goldenhoop-desktop-api\nStateDirectoryMode=0700\n"
           + "NoNewPrivileges=yes\nCapabilityBoundingSet=\nPrivateDevices=yes\nPrivateTmp=yes\nProtectHome=yes\n"
           + "ProtectSystem=strict\nInaccessiblePaths=-/run/docker.sock\n"
           + f"LoadCredential=bootstrap-token:{ETC}/token\n"
           + ("" if commands_only else f"Environment=GOLDENHOOP_DESKTOP_IMAGE={image}\n")
           + f"ExecStart={daemon} --systemd-notify --database {DATABASE} api --bind {ADDRESS} --systemd-credential bootstrap-token"
           + (" --disable-desktop\n" if commands_only else f" --desktop-origin {ORIGIN} --desktop-assets {dest}/viewer.json\n") + enabled)
    if i is None:
        return {API:api}
    manager = MANAGER.format(identity(i))
    config = ETC / "firecracker.json"
    service = (dest / "config/firecracker-instance.service").read_text()
    exact = "/usr/local/libexec/goldenhoop-firecracker manage-installed --installation %i --config /etc/goldenhoop/%i/firecracker.json"
    need(service.count(exact) == 1, "unrecognized supervisor unit")
    service = service.replace(exact, f"{dest}/bin/goldenhoop-firecracker manage-installed --installation {i} --config {config}")
    if node_only:
        need(scheduled and not both and not commands_only, "node manager requires Kubernetes desktop placement")
        return {manager:service}
    runtime = "firecracker" if both is None else f"both --agent-image {both}"
    worker = (f"[Unit]\nDescription=GoldenHoop desktop worker\nAfter={API} {manager}\nRequires={API} {manager}\n"
              + "[Service]\n" + common + "User=root\nTimeoutStartSec=900s\nTimeoutStopSec=120s\n"
              + (f"Environment=GOLDENHOOP_DESKTOP_PLACEMENT={ETC}/kubernetes.json\n" if scheduled else "")
              + ("" if commands_only else f"Environment=GOLDENHOOP_DESKTOP_NETWORK={ETC}/network.json\n")
              + f"ExecStart={daemon} --systemd-notify --database {DATABASE} worker --runtime {runtime} "
              + f"--firecracker-config {config} --artifact-root {STATE}/artifacts\n" + enabled)
    return {API:api, manager:service, WORKER:worker}


def capacity_inputs():
    # Pin the measured envelope with the original installation. Dynamic
    # admission continues using the current available node resources.
    mib = 1024 ** 2
    mem = dict(line.split(":", 1) for line in Path("/proc/meminfo").read_text().splitlines())
    ram = min(int(mem[k].split()[0]) // 1024 for k in ("MemTotal", "MemAvailable"))
    cpu = len(os.sched_getaffinity(0)) * 1000
    boundary = Path("/sys/fs/cgroup")
    for row in Path("/proc/self/cgroup").read_text().splitlines():
        if not row.startswith("0::/"):
            continue
        directory = (boundary / row[4:]).resolve()
        need(directory == boundary or boundary in directory.parents, "unknown cgroup owner")
        while directory == boundary or boundary in directory.parents:
            if (directory/"cpu.max").exists():
                quota,period = (directory/"cpu.max").read_text().split()
                if quota != "max":
                    cpu = min(cpu, int(quota) * 1000 // int(period))
            if (directory/"memory.max").exists():
                limit = (directory/"memory.max").read_text().strip()
                if limit != "max":
                    ram = min(ram, int(limit) // mib)
            directory = directory.parent
    path = NATIVE
    while not path.exists():
        path = path.parent
    return dict(cpu_millis=cpu, memory_mib=ram, free_mib=shutil.disk_usage(path).free//mib)


def native_policy(dest, manifest, inputs, commands_only):
    planner = dest/"bin/goldenhoop-firecracker"
    trusted_parent(planner)
    need(stat.S_IMODE(safe_regular(planner).st_mode) == payload_mode("bin/goldenhoop-firecracker")
         and sha(planner) == manifest["files"]["bin/goldenhoop-firecracker"]["sha256"],
         "unverified native capacity planner")
    need(set(inputs) == {"cpu_millis","memory_mib","free_mib"} and
         all(type(v) is int and v > 0 for v in inputs.values()), "invalid native capacity inputs")
    disk = (manifest["files"]["boot/rootfs.ext4"]["size"] + 2**20-1)//2**20
    return json.loads(command(planner,"plan-capacity","--cpu-millis",inputs["cpu_millis"],
        "--memory-mib",inputs["memory_mib"],"--free-mib",inputs["free_mib"],"--rootfs-mib",disk,
        *(["--commands-only"] if commands_only else [])))


def config(dest, manifest, i, commands_only=False, inputs=None):
    def entry(name):
        return {"path":str(dest/name), **manifest["files"][name]}
    disk = manifest["files"]["boot/rootfs.ext4"]["sha256"]
    policy = json.loads((dest/"config/policy.json").read_bytes())
    if policy == {"strategy":"automatic","version":1}:
        need(inputs is not None, "missing original native capacity observation")
        policy = native_policy(dest, manifest, inputs, commands_only)
    elif commands_only:
        # Older signed bundles used a fixed native envelope. Keep the original
        # limit when validating an existing owner. Desktop sessions
        # keep their independently exercised 512 MiB, 20-minute desktop contract.
        policy["max_resources"]["memory_bytes"] = 1024**3
        policy["max_ttl_seconds"] = 1800
        # Native admission also reserves 256 MiB for the VMM and 896 MiB for
        # the checkpoint-enabled manager, even before the first VM is recorded.
        minimum = policy["max_resources"]["memory_bytes"] + (256 + 896) * 1024**2
        policy["capacity"]["memory_bytes"] = max(policy["capacity"]["memory_bytes"], minimum)
    return {**policy, "installation_id":identity(i),
            "data_root":str(NATIVE), "supervisor":entry("bin/goldenhoop-firecracker"),
            "artifacts":{n:entry("boot/"+("rootfs.ext4" if n=="rootfs" else n))
                         for n in ("firecracker", "jailer", "kernel", "rootfs")},
            "image":"sha256:"+disk, **({} if commands_only else {"desktop_rootfs_sha256":disk})}


@contextmanager
def lock():
    import fcntl
    # Lock a pre-existing, root-owned directory. No leftover lock file and never two concurrent installers.
    fd = os.open("/etc", os.O_DIRECTORY | os.O_RDONLY)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield
    finally:
        os.close(fd)


def api_port_free():
    address = ("127.0.0.1", PORT)
    try:
        with socket.socket() as s:
            s.bind(address)
            s.listen(1)
        return True
    except OSError as exc:
        if exc.errno != errno.EADDRINUSE:
            raise
        # Even a reusable socket can belong to another service that has bound
        # but not yet called listen(). Only an exclusive bind proves it is free.
        endpoints = {f"0100007F:{PORT:04X}", f"00000000:{PORT:04X}"}
        states = {row[3] for line in Path("/proc/net/tcp").read_text().splitlines()[1:]
                  if (row := line.split())[1] in endpoints}
        if states == {"06"}:  # TIME_WAIT after the old listener closed
            return False
        if not states:
            # The last TIME_WAIT may have expired between bind and the read.
            with socket.socket() as s:
                s.bind(address)
                s.listen(1)
            return True
        raise


def free_instance(node_only=False):
    for p in (ETC, OPT, STATE, API_DATA, Path("/var/lib/private/goldenhoop-desktop-api"),
              COMMAND, UNITS/API, UNITS/WORKER):
        need(not exists(p), f"existing path belongs to another or unrecognized installation: {p}")
    for unit in (API, WORKER):
        need(unit_property(unit, "LoadState") == "not-found", "existing systemd unit: " + unit)
    if not node_only:
        poll(api_port_free, 70, f"API port {ADDRESS} did not become free after shutdown")


def namespace_ready():
    p = NATIVE/"installation-mount-namespace.json"
    return p.is_file() and json.loads(p.read_bytes())["phase"] == "active" and (NATIVE/"manager.sock").is_socket()


def install(src, check, both, commands_only=False, placement=None, control_installation=None):
    need(not (both and commands_only), "command-only mode cannot enable the Docker runtime")
    requirements(both)
    manifest = metadata(src)
    desired = {"product":"goldenhoop-desktop", "version":manifest["version"], "manifest":sha(src / MANIFEST),
               "both":both, "commands_only":commands_only}
    node_only = control_installation is not None
    if node_only:
        need(placement, "a shared installation requires --kubernetes-placement")
        desired["control_installation"] = identity(control_installation)
    if placement:
        need(not both and not commands_only, "scheduled desktops require a dedicated worker")
        trusted_parent(placement)
        need(safe_regular(placement).st_mode & 0o077 == 0, "scheduling settings must be private")
        scheduler = json.loads(placement.read_bytes())
        need("installation" not in scheduler["scope"], "scheduling template cannot set installation identity")
        desired["placement_sha256"] = hashlib.sha256(document(scheduler)).hexdigest()
    fresh = not exists(ETC / MARKER)
    if fresh:
        desired["capacity_inputs"] = capacity_inputs()
    else:
        original = marked()
        if "capacity_inputs" in original:
            desired["capacity_inputs"] = original["capacity_inputs"]
    if fresh:
        free_instance(node_only)
        for root in (Path("/opt"), Path("/var/lib")):
            need(shutil.disk_usage(root).free >= (3 if root == Path("/opt") else 12)*1024**3,
                 "insufficient free disk at " + str(root))
    else:
        need(marked() == desired and not exists(ETC/"retiring"), "another version, mode or retired installation exists")
    dest = OPT / manifest["version"]
    ensure_assets(src, dest, manifest, check=True)
    if check:
        return {"plan":"new" if fresh else "resume or verify the same installation", "version":manifest["version"],
                **endpoint(desired)}
    # Publish the identity atomically before creating any system-wide files. An unrecognized directory is never adopted.
    if fresh:
        draft = Path(tempfile.mkdtemp(prefix=".goldenhoop-desktop-", dir=ETC.parent))
        try:
            put(draft/MARKER, document(desired), 0o600)
            publish(draft, ETC)
        finally:
            if draft.is_dir():
                (draft/MARKER).unlink(missing_ok=True)
                draft.rmdir()
    private_dir(OPT, 0o755)
    private_dir(dest, 0o755)
    private_dir(STATE)
    ensure_assets(src, dest, manifest)
    put(dest/MANIFEST, (src/MANIFEST).read_bytes(), 0o444)
    image = "sha256:"+manifest["files"]["boot/rootfs.ext4"]["sha256"]
    put(COMMAND, f'#!/bin/sh\nexec /usr/bin/python3 -IB {dest}/desktopctl.py "$@"\n'.encode(), 0o755)
    if node_only:
        i = desired["control_installation"]
    else:
        token = ETC/"token"
        if not exists(token):
            put(token, (secrets.token_hex(32)+"\n").encode(), 0o600)
        need(stat.S_IMODE(safe_regular(token).st_mode) == 0o600 and re.fullmatch("[0-9a-f]{64}\n", token.read_text()),
             "existing bootstrap token has unsafe permissions or format")
        put(UNITS/API, units(dest, image, commands_only=commands_only)[API].encode(), 0o644)
        sc("daemon-reload")
        validate_loaded(API)
        sc("enable", "--now", API)
        health = http("/healthz")
        need(health["version"] == manifest["version"], "API did not start with the bundled version")
        i = identity(health["installation_id"])
    if not exists(ETC/"installation-id"):
        u = MANAGER.format(i)
        need(unit_property(u, "FragmentPath") in ("", str(UNITS/"goldenhoop-firecracker@.service"))
             and unit_property(u, "ActiveState") == "inactive"
             and not exists(UNITS/u), "foreign supervisor instance")
    put(ETC/"installation-id", (i+"\n").encode(), 0o600)
    put(ETC/"firecracker.json", document(config(dest, manifest, i, commands_only, desired.get('capacity_inputs'))), 0o600)
    if placement:
        scheduler["scope"]["installation"] = i
        put(ETC/"kubernetes.json", document(scheduler), 0o600)
    for unit, content in units(dest, image, i, both, commands_only, bool(placement), node_only).items():
        put(UNITS/unit, content.encode(), 0o644)
    sc("daemon-reload")
    for unit in ([MANAGER.format(i)] if node_only else [MANAGER.format(i), WORKER]):
        validate_loaded(unit)
    sc("enable", "--now", MANAGER.format(i))
    # A freshly provisioned supervisor intentionally restarts after depositing its namespace descriptor.
    poll(namespace_ready, 180, "native supervisor readiness")
    if not node_only:
        sc("enable", "--now", WORKER, timeout=910)
    return ready()


def check_installed():
    r = marked()
    need(not exists(ETC/"retiring"), "the original installation is being retired")
    dest = OPT/r["version"]
    pin = dest/MANIFEST
    safe_regular(pin)
    need(sha(pin) == r["manifest"], "installed manifest differs from its initial receipt")
    m = metadata(dest)
    i = identity((ETC/"installation-id").read_text().strip())
    cfg = config(dest, m, i, r["commands_only"],r.get('capacity_inputs'))
    conf_file = ETC/"firecracker.json"
    need(stat.S_IMODE(safe_regular(conf_file).st_mode) == 0o600 and conf_file.read_bytes() == document(cfg),
         "Firecracker config differs from this installation")
    if "control_installation" in r:
        need(r["control_installation"] == i and "placement_sha256" in r, "changed shared control identity")
    else:
        need(stat.S_IMODE(safe_regular(ETC/"token").st_mode) == 0o600, "unsafe bootstrap token permissions")
    for name, row in m["files"].items():
        path = dest/name
        trusted_parent(path)
        f = safe_regular(path)
        need(stat.S_IMODE(f.st_mode) == payload_mode(name) and f.st_size == row["size"] and sha(path) == row["sha256"],
             "changed installed payload: " + name)
    if "placement_sha256" in r:
        file = ETC/"kubernetes.json"
        need(stat.S_IMODE(safe_regular(file).st_mode)==0o600, "unsafe placement settings")
        scheduler = json.loads(file.read_bytes())
        need(scheduler["scope"].pop("installation")==i and
             hashlib.sha256(document(scheduler)).hexdigest()==r["placement_sha256"],
             "desktop Kubernetes placement identity changed")
    for name, value in units(dest,cfg["image"],i,r["both"],r["commands_only"],"placement_sha256" in r,"control_installation" in r).items():
        p = UNITS/name
        safe_regular(p)
        need(p.read_bytes() == value.encode(), "changed systemd unit: " + name)
        validate_loaded(name)
    return i


def repair():
    # Never issue a restart, reinstall or delete a sandbox to recover a service.
    i = check_installed()
    requirements(marked()["both"])
    if "control_installation" in marked():
        sc("start", MANAGER.format(i))
        poll(namespace_ready, 180, "node supervisor namespace")
        return ready()
    sc("start", API)
    sc("start", MANAGER.format(i))
    poll(namespace_ready, 180, "original supervisor namespace")
    sc("start", WORKER, timeout=910)
    return ready()


def known(value, choices):
    return value if value in choices.split() else "unknown"


@contextmanager
def smoke_stage(stage, sid):
    # Only typed state/code values and validated IDs belong in these diagnostics.
    # Service errors, stdout and native journal contents can contain guest data.
    fields = {"stage":stage, "sandbox_id":sid}
    try:
        yield fields
    except Exception as exc:
        if isinstance(exc, error.HTTPError):
            fields["http_status"] = exc.code
        print("goldenhoop-smoke: " + json.dumps(fields, sort_keys=True), file=sys.stderr)
        raise


def operation(op, fields):
    fields["operation_id"] = oid = identity(op["id"])
    sid = fields["sandbox_id"]
    need(op["resource_id"] == sid, f"operation {oid} belongs to another resource")
    def done():
        data = http("/v1/operations/" + oid)
        need(data["id"] == oid and data["resource_id"] == sid, f"operation {oid} identity changed")
        state = fields["state"] = known(data["state"], "pending running succeeded failed cancelled timed_out")
        if state in ("pending", "running", "succeeded"):
            return state == "succeeded"
        code = fields["code"] = known((data.get("error") or {}).get("code"),
             "invalid_request unauthorized forbidden not_found conflict invalid_state unsupported_capability "
             "backend_unavailable quota_exceeded deadline_exceeded internal")
        raise ValueError(f"{fields['stage']} operation {oid} for sandbox {sid}: {state} ({code})")
    poll(done, 180, "operation " + oid)


def collect_smoke(sid, installation):
    path = "/v1/sandboxes/" + sid
    with smoke_stage("delete", sid) as fields:
        operation(http(path, "DELETE", key=uuid.uuid4().hex), fields)
    with smoke_stage("collection", sid) as fields:
        public = http(path)
        fields["public_state"] = known(public["state"], "pending starting running pausing paused resuming stopping terminated failed unknown")
        fields["public_cleanup"] = known(public["cleanup"], "pending not_required complete unknown")
        try:
            native = json.loads((NATIVE/"records"/(sid+".json")).read_bytes())
        except FileNotFoundError as exc:
            fields["native_phase"] = "missing"
            raise ValueError(f"sandbox {sid}: native collection receipt missing; "
                             f"public state={fields['public_state']} cleanup={fields['public_cleanup']}") from exc
        fields["native_phase"] = known(native["phase"], "reserved preparing launch_intent tracked running paused "
                                       "collecting vm_collected collected unknown")
        need(public["id"] == sid and public["state"] == "terminated" and public["cleanup"] == "complete" and
             native["owner"]["sandbox_id"] == sid and native["owner"]["installation_id"] == installation
             and native["phase"] == "collected", f"sandbox {sid}: public and native collection receipts did not agree")


def command_smoke(path, fields):
    name = "install-proof"
    proof = base64.b64encode(secrets.token_bytes(24)).decode()
    http(path+"/files","PUT",{"path":name, "data_base64":proof})
    cmd = {"argv":["/bin/cp","/workspace/"+name,"/workspace/"+name+".copy"],"timeout_seconds":60,"max_output_bytes":8192}
    fields["execution_id"] = eid = identity(http(path+"/commands","POST",cmd,uuid.uuid4().hex)["id"])
    def completed():
        e = http("/v1/executions/"+eid)
        fields["state"] = known(e["state"], "queued pending running succeeded failed cancelled timed_out")
        if e["state"] in ("queued","pending","running"):
            return False
        need(e["state"] == "succeeded" and e["exit_code"] == 0 and e["cleanup"] == "complete",
             "native guest command failed")
        return True
    poll(completed, 75, "command and file round-trip")
    need(http(path+"/files?path="+name+".copy&max_bytes=24")["data_base64"]==proof,
         "native guest returned different file content")
    return {"command":True,"files":"verified","desktop":"disabled"}


def smoke():
    """One disposable desktop: issue real commands and prove the native VM was collected."""
    info = ready()
    conf = json.loads((ETC/"firecracker.json").read_bytes())
    create = {"profile":"local-firecracker", "image":conf["image"], "ttl_seconds":300,
              "resources":{"cpu_millis":1000,"pids":256,"memory_bytes":512*1024**2},
              "required_capabilities":["commands","files","memory_snapshot","network_isolation"]}
    if info["mode"]=="commands-only":
        create = {"profile":"local-firecracker","image":conf["image"]}
    key = uuid.uuid4().hex
    # A transport error can leave a create admitted. Fetch its original result with the original key.
    with smoke_stage("create", None):
        try:
            admitted = http("/v1/sandboxes", "POST", create, key)
        except (TimeoutError, error.URLError) as err:
            if isinstance(err, error.HTTPError):
                raise
            admitted = http("/v1/sandboxes", "POST", create, key)
        sid = identity(admitted["sandbox"]["id"])
    path = "/v1/sandboxes/"+sid
    try:
        with smoke_stage("create", sid) as fields:
            operation(admitted["operation"], fields)
        with smoke_stage("workload", sid) as fields:
            result = command_smoke(path, fields) if info["mode"]=="commands-only" else desktop_smoke(sid,path,fields)
    except BaseException:
        try:
            collect_smoke(sid, info["installation_id"])
        except Exception:
            pass  # collect_smoke already reported its failing stage. Keep the original cause.
        raise
    collect_smoke(sid, info["installation_id"])
    return {"sandbox_id":sid,"profile":"local-firecracker","cleanup":"complete",**result}


def desktop_smoke(sid, path, fields):
    def execute(args):
        cmd = {"argv":["/usr/local/bin/goldenhoop-desktop", *args], "timeout_seconds":240, "max_output_bytes":8192}
        fields.pop("execution_id", None)
        fields.pop("state", None)
        fields["execution_id"] = eid = identity(http(path+"/commands", "POST", cmd, uuid.uuid4().hex)["id"])
        return eid
    gui = execute(["serve"])
    # Enrollment verifies the exact runtime and an actual RFB greeting from the guest.
    def enroll():
        e = http("/v1/executions/"+gui)
        fields["state"] = known(e["state"], "queued running pending succeeded failed cancelled timed_out")
        need(e["state"] in ("queued","running","pending"), "desktop service stopped before enrollment")
        try:
            return http(path+"/desktop", "POST")
        except error.HTTPError as exc:
            if exc.code not in (409, 422, 503):
                raise
            return None
    binding = poll(enroll, 115, "Xfce and loopback RFB")
    need(binding["workspace_id"] == sid and binding["sandbox_id"] == sid and binding["generation"] == 1,
         "desktop enrollment returned a different sandbox")
    # Verify the display without opening or requiring an editor window.
    cmd = execute(["screenshot", "--region", "0", "0", "16", "16"])
    def completed():
        e = http("/v1/executions/"+cmd)
        fields["state"] = known(e["state"], "queued running pending succeeded failed cancelled timed_out")
        if e["state"] in ("queued","running","pending"):
            return None
        need(e["state"] == "succeeded" and e["exit_code"] == 0 and e["cleanup"] == "complete",
             "desktop capture command failed")
        return True
    poll(completed, 75, "guest display observation")
    return {"desktop":"enrolled","observed":True}


def quiet_database():
    # The API must be stopped before the final query so a new sandbox cannot race retirement.
    with closing(sqlite3.connect(DATABASE.as_uri()+"?mode=ro", uri=True)) as db:
        for table, predicate in (
            # A rejected create can be terminal without ever acquiring a VM.
            # Both successful termination and failed admission require physical cleanup.
            ("sandboxes", "state IN ('terminated','failed') AND cleanup='complete' AND handle IS NULL"),
            ("snapshots", "state IN ('collected','failed') AND json_extract(payload,'$.cleanup')='complete'"),
            ("artifacts", "state IN ('deleted','failed') AND cleanup='complete'"),
        ):
            count, = db.execute(f"SELECT count(*) FROM {table} WHERE NOT coalesce(({predicate}), 0)").fetchone()
            need(count == 0, f"retirement refused: {count} uncollected {table}; remove them via the original API")


def uninstall():
    receipt = marked()
    dest = OPT / receipt["version"]
    manifest = metadata(dest)
    need(sha(dest/MANIFEST) == receipt["manifest"], "installed manifest changed")
    i = identity((ETC/"installation-id").read_text().strip())
    cfg = config(dest,manifest,i,receipt["commands_only"],receipt.get("capacity_inputs"))
    image = cfg["image"]
    stored = ETC/"firecracker.json"
    need(stat.S_IMODE(safe_regular(stored).st_mode)==0o600 and stored.read_bytes()==document(cfg),
         "installed supervisor configuration changed; refusing retirement")
    supervisor = dest/"bin/goldenhoop-firecracker"
    trusted_parent(supervisor)
    need(stat.S_IMODE(safe_regular(supervisor).st_mode)==payload_mode("bin/goldenhoop-firecracker")
         and sha(supervisor)==cfg["supervisor"]["sha256"], "changed supervisor; refusing retirement")
    expected = units(dest, image, i, receipt["both"],receipt["commands_only"],"placement_sha256" in receipt, "control_installation" in receipt)
    for unit, body in expected.items():
        if exists(UNITS/unit):
            safe_regular(UNITS/unit)
            need((UNITS/unit).read_text() == body, "unit was changed; reconcile before removal: " + unit)
            validate_loaded(unit)
    record = NATIVE/"installation-mount-namespace.json"
    def phase():
        value = json.loads(record.read_bytes())
        need(value["installation"] == i, "different supervisor installation")
        return value["phase"]
    mgr = MANAGER.format(i)
    if "control_installation" in receipt and not exists(ETC/"retiring"):
        need(receipt["control_installation"] == i and phase() == "drained"
             and unit_property(mgr,"ActiveState")=="inactive",
             "drain the shared node and stop the manager before retirement")
        put(ETC/"retiring", (i+"\n").encode(), 0o600)
    if not exists(ETC/"retiring"):
        quiet_database()
        sc("stop", WORKER, API, timeout=180)
        try:
            quiet_database()
        except Exception:
            sc("start", API, WORKER, timeout=920)
            raise
        put(ETC/"retiring", (i+"\n").encode(), 0o600)
    need((ETC/"retiring").read_text().strip() == i, "wrong retirement identity")
    if phase() == "active":
        sc("stop", mgr, timeout=200)
    if phase() == "drained":
        command(dest/"bin/goldenhoop-firecracker", "request-retirement", "--config", ETC/"firecracker.json")
    if phase() in ("retirement_requested", "release_pending"):
        sc("start", mgr)
    def retired():
        return phase() == "retired" and (not exists(UNITS/mgr) or
                  (sc("show", mgr, "-p", "ActiveState", "--value") == "inactive"
                   and sc("show", mgr, "-p", "NFileDescriptorStore", "--value") == "0"))
    poll(retired, 120, "systemd native retirement and descriptor release")
    for unit in ([mgr] if "control_installation" in receipt else [WORKER, API, mgr]):
        if exists(UNITS/unit):
            sc("disable", unit)
            (UNITS/unit).unlink()
    sc("daemon-reload")
    expected_cmd = f'#!/bin/sh\nexec /usr/bin/python3 -IB {dest}/desktopctl.py "$@"\n'
    if exists(COMMAND):
        safe_regular(COMMAND)
        need(COMMAND.read_text() == expected_cmd, "installed command changed; refusing removal")
        COMMAND.unlink()
    return {"retired":i, "removed":"services and launcher", "preserved":[str(ETC), str(STATE), str(API_DATA), str(OPT)]}


def drain_for_restart(target):
    instance = check_installed()
    receipt = marked()
    need(not receipt["commands_only"] and not receipt["both"], "a dedicated desktop installation is required")
    machine = uuid.UUID(Path("/etc/machine-id").read_text().strip())
    destination = uuid.UUID(target) if target else machine
    need(destination.int and (not target or destination != machine), "specify a different, nonzero destination machine ID")

    def require_quiet():
        with closing(sqlite3.connect(DATABASE.as_uri()+"?mode=ro", uri=True)) as db:
            for query in (
                "SELECT 1 FROM sandboxes WHERE cleanup!='complete' OR handle IS NOT NULL",
                "SELECT 1 FROM operations WHERE state NOT IN ('succeeded','failed','cancelled')",
                "SELECT 1 FROM snapshots WHERE state NOT IN ('ready','collected')",
            ):
                need(db.execute(query+" LIMIT 1").fetchone() is None,
                     "hibernate desktops, collect active sandboxes and wait for operations to finish first")

    require_quiet()
    sc("stop", WORKER, API, timeout=180)
    require_quiet()
    owner = NATIVE/"installation-mount-namespace.json"
    trusted_parent(owner)
    safe_regular(owner)
    original = json.loads(owner.read_bytes())
    boot = identity(Path("/proc/sys/kernel/random/boot_id").read_text().strip())
    need(original["installation"] == instance and original["boot"] == boot,
         "restart plan requires the current installation boot")
    if original["phase"] == "active":
        intent = NATIVE/"desktop-restart-target.json"
        if exists(intent):
            safe_regular(intent)
            prior = json.loads(intent.read_bytes())
            need(prior["installation"] == instance, "foreign transfer intent")
            if prior["source_boot"] != boot:
                intent.unlink()
        if target:
            put(intent, document(dict(installation=instance, source_boot=boot, destination=str(destination))), 0o600)
        sc("stop", MANAGER.format(instance), timeout=230)
    saved = stopped_desktop(instance)
    need(saved["drain"]["restart"]["destination"] == str(destination), "target was not confirmed by the supervisor")
    return dict(installation=instance, phase="drained", destination=str(destination),
                keep_exclusive=True, source_boot=boot)


def stopped_desktop(instance):
    for unit in (WORKER, API, MANAGER.format(instance)):
        need(unit_property(unit,"ActiveState") == "inactive", "prepare-restart or prepare-handoff first")
    path = NATIVE / "installation-mount-namespace.json"
    trusted_parent(path)
    safe_regular(path)
    data = json.loads(path.read_bytes())
    need(data["installation"] == instance and data["phase"] == "drained" and
         data["drain"].get("restart") and not exists(NATIVE/"manager.json") and not exists(NATIVE/"manager.sock"),
         "missing a verified offline desktop drain")
    return data


def checkpoint_objects(instance, capture):
    root = NATIVE / "checkpoints"
    path = root / f"capture-{identity(capture)}.json"
    trusted_parent(path)
    need(stat.S_IMODE(root.lstat().st_mode) == 0o700, "checkpoint directory must be private")
    safe_regular(path)
    record = json.loads(path.read_bytes())
    manifest = record["manifest"]
    reference = record["reference"]
    need(record["phase"] == "ready" and record["producer_settled"] and not record.get("restoration")
         and manifest["source"]["installation"] == reference["installation"] == instance
         and manifest["source"]["capture"] == reference["capture"] == capture
         and re.fullmatch("[0-9a-f]{64}", reference["manifest_sha256"]),
         "expected one unused, settled checkpoint belonging to this installation")
    items = {}
    for role in ("state","memory","disk"):
        item = manifest[role]
        need(type(item["size_bytes"]) is int and 0 < item["size_bytes"] <= 16 * 1024**3 and
             re.fullmatch("[0-9a-f]{64}", item["sha256"]), "invalid content declaration")
        items[role] = (root/f"capture-{capture}-{role}.bin", item["size_bytes"], item["sha256"])
    return reference["manifest_sha256"], items


# Each S3 object is independently recoverable. A frame describes one 256 KiB
# block. References are offsets into this object's already reconstructed bytes,
# never filenames, other snapshots, or a shared cache of guest memory.
PACK_MAGIC = b"GHCP\x01\x00\x00\x00"
PACK_PAGE = 4096
PACK_BLOCK = 64 * PACK_PAGE
PACK_FRAME = struct.Struct(">BI32s")  # kind, payload length or prior block number, raw SHA-256
RAW, ZERO, REPEAT, DEFLATE, DELTA = range(5)


def checkpoint_frame(block, previous, seen, index):
    digest = hashlib.sha256(block).digest()
    if block.count(0) == len(block):
        return PACK_FRAME.pack(ZERO, 0, digest), b""
    if digest in seen:
        return PACK_FRAME.pack(REPEAT, seen[digest], digest), b""
    seen[digest] = index
    compressed = zlib.compress(block, 1)
    kind, payload = (DEFLATE, compressed) if len(compressed) < len(block) else (RAW, block)
    # Retain just the changed 4 KiB pages if this beats whole-block compression.
    if len(previous) == len(block) == PACK_BLOCK:
        mask = 0
        changed = bytearray()
        for offset in range(0, PACK_BLOCK, PACK_PAGE):
            page = block[offset:offset + PACK_PAGE]
            if previous[offset:offset + PACK_PAGE] != page:
                mask |= 1 << (offset // PACK_PAGE)
                changed.extend(page)
        if 0 < len(changed) < PACK_BLOCK:
            delta = mask.to_bytes(8, "big") + zlib.compress(changed, 1)
            if len(delta) < len(payload):
                kind, payload = DELTA, delta
    return PACK_FRAME.pack(kind, len(payload), digest), payload


def pack_checkpoint(source, packed, size, checksum):
    """Use the legacy raw object unless the entire encoding saves at least 5%."""
    if size < 4 * PACK_BLOCK or shutil.disk_usage(packed.parent).free < 2 * size:
        return source
    budget = size * 95 // 100
    envelope = hashlib.sha256()
    seen = {}
    previous = b""
    with source.open("rb") as inp, packed.open("xb") as out:
        header = PACK_MAGIC + bytes.fromhex(checksum)
        envelope.update(header)
        out.write(header)
        for offset in range(0, size, PACK_BLOCK):
            count = min(PACK_BLOCK, size - offset)
            block = inp.read(count)
            need(len(block) == count, "checkpoint changed during compression")
            frame, payload = checkpoint_frame(block, previous, seen, offset // PACK_BLOCK)
            if out.tell() + len(frame) + len(payload) + envelope.digest_size > budget:
                break
            for part in (frame, payload):
                envelope.update(part)
                out.write(part)
            previous = block
        else:
            need(not inp.read(1), "checkpoint grew during compression")
            out.write(envelope.digest())
            return packed
    packed.unlink()
    return source


def inflate_checkpoint(payload, expected):
    decoder = zlib.decompressobj()
    try:
        data = decoder.decompress(payload, expected + 1)
    except zlib.error as exc:
        raise ValueError("corrupt compressed checkpoint frame") from exc
    need(len(data) == expected and decoder.eof and not decoder.unused_data and not decoder.unconsumed_tail,
         "checkpoint frame exceeds its bounds or is incomplete")
    return data


def unpack_checkpoint(archive, target, size, checksum):
    """Decode to a private file. Only the original local ledger sets the output size and digest."""
    envelope = hashlib.sha256()
    stats = dict(zero_bytes=0, reused_bytes=0, unchanged_pages=0)
    previous = b""
    with archive.open("rb") as inp, target.open("x+b") as out:
        def read_exact(count):
            data = inp.read(count)
            need(len(data) == count, "truncated checkpoint archive")
            envelope.update(data)
            return data

        need(read_exact(len(PACK_MAGIC) + 32) == PACK_MAGIC + bytes.fromhex(checksum),
             "unexpected checkpoint archive format or identity")
        for offset in range(0, size, PACK_BLOCK):
            count = min(PACK_BLOCK, size - offset)
            kind, value, digest = PACK_FRAME.unpack(read_exact(PACK_FRAME.size))
            if kind == ZERO and value == 0:
                block = bytes(count)
                stats["zero_bytes"] += count
            elif kind == REPEAT and value < offset // PACK_BLOCK and count == PACK_BLOCK:
                out.seek(value * PACK_BLOCK)
                block = out.read(count)
                out.seek(offset)
                stats["reused_bytes"] += count
            elif kind == RAW and value == count:
                block = read_exact(count)
            elif kind == DEFLATE and 0 < value < count:
                block = inflate_checkpoint(read_exact(value), count)
            elif kind == DELTA and 8 < value < count == PACK_BLOCK and previous:
                mask = int.from_bytes(read_exact(8), "big")
                need(0 < mask.bit_count() < 64, "invalid checkpoint page mask")
                changes = inflate_checkpoint(read_exact(value - 8), mask.bit_count() * PACK_PAGE)
                rebuilt = bytearray(previous)
                cursor = 0
                for page in range(64):
                    if mask & (1 << page):
                        start = page * PACK_PAGE
                        rebuilt[start:start + PACK_PAGE] = changes[cursor:cursor + PACK_PAGE]
                        cursor += PACK_PAGE
                block = bytes(rebuilt)
                stats["unchanged_pages"] += 64 - mask.bit_count()
            else:
                raise ValueError("invalid checkpoint frame length, reference or encoding")
            need(len(block) == count and hashlib.sha256(block).digest() == digest,
                 "checkpoint block checksum mismatch")
            if kind == ZERO:
                out.seek(offset + count)
            else:
                out.write(block)
            previous = block
        need(inp.read(32) == envelope.digest() and not inp.read(1), "checkpoint archive checksum mismatch")
        out.truncate(size)
    return stats


def sync_checkpoint_directory(path):
    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def transfer_checkpoints(args):
    instance = check_installed()
    stopped = stopped_desktop(instance)
    capture = identity(args.capture)
    digest, objects = checkpoint_objects(instance, capture)
    endpoint = urlsplit(args.endpoint)
    need(endpoint.scheme == "https" and endpoint.hostname and endpoint.path in ("", "/") and
         not (endpoint.username or endpoint.password or endpoint.query or endpoint.fragment),
         "supply an HTTPS S3 endpoint with no embedded credentials")
    need(re.fullmatch("[a-z0-9][a-z0-9.-]{1,61}[a-z0-9]", args.bucket), "invalid bucket")
    aws = shutil.which("aws", path="/usr/local/bin:/usr/bin")
    need(aws, "install the AWS CLI on the maintenance host")
    prefix = f"s3://{args.bucket}/goldenhoop/{instance}/{capture}/{digest}/"
    base = [aws, "--endpoint-url", args.endpoint, "s3", "cp", "--only-show-errors", "--no-progress"]
    download = args.action == "fetch-checkpoint"
    root = NATIVE / "checkpoints"
    published = root / ("recovery-" + capture)
    if download:
        need(any(not exists(path) for path, _, _ in objects.values()),
             "all checkpoint objects are present; no recovery is needed")
        required = sum(size for _, size, _ in objects.values())
        need(shutil.disk_usage(root).free >= 2 * required, "allow room for staging and verified publication")

    def verify(path, size, value, *, sealed=False):
        info = safe_regular(path)
        if sealed:
            need(stat.S_IMODE(info.st_mode) == 0o400, "expected a read-only, private checkpoint file")
        need(info.st_size == size and sha(path) == value, "checkpoint content differs from trusted manifest")

    storage = {}
    with tempfile.TemporaryDirectory(prefix=".s3-", dir=root) as tmp:
        folder = Path(tmp)
        for role, (local, length, checksum) in objects.items():
            url = prefix + role + "-" + checksum
            staged = folder/role
            if not download:
                verify(local, length, checksum, sealed=True)
                upload = local if role == "state" else pack_checkpoint(local, folder/"packed", length, checksum)
                command(*base, upload, url, "--sse", "AES256", timeout=3600)
                if upload != local:
                    upload.unlink()
            # Verify uploaded content by independent readback. The local
            # supervisor ledger is the only authority for expected hashes.
            command(*base, url, staged, timeout=3600, file_limit=length)
            stored = safe_regular(staged).st_size
            storage[role] = dict(raw_bytes=length, stored_bytes=stored)
            if role != "state" and 0 < stored < length:
                archive = folder/"downloaded"
                staged.rename(archive)
                storage[role].update(unpack_checkpoint(archive, staged, length, checksum))
                archive.unlink()
            verify(staged, length, checksum)
            staged.chmod(0o400)
            with staged.open("rb") as handle:
                os.fsync(handle.fileno())
            if not download:
                staged.unlink()
        need(stopped_desktop(instance) == stopped and checkpoint_objects(instance,capture) == (digest, objects),
             "installation changed during transfer")
        if download:
            if exists(published):
                private_dir(published)
                need(set(os.listdir(published)) == set(objects), "unexpected files in staged checkpoint")
                for role, (_, length, checksum) in objects.items():
                    verify(published/role, length, checksum, sealed=True)
            else:
                sync_checkpoint_directory(folder)
                publish(folder, published)
            sync_checkpoint_directory(root)
    return dict(installation=instance, capture=capture, verified_roles=list(objects),
                result="staged" if download else "verified_s3_copy", manifest_sha256=digest, storage=storage)


def network_address(value, private=False):
    host, _, port = value.rpartition(":")
    ip = ipaddress.IPv4Address(host)
    internal = any(ip in ipaddress.IPv4Network(block) for block in
                   ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16"))
    need(port.isdecimal() and 1 <= int(port) <= 65535 and
         (internal if private else ip.is_global and not ip.is_multicast and host != "168.63.129.16"),
         "expected a pinned IPv4:port in the selected network")
    return f"{ip}:{int(port)}"


def network_policy(args):
    check_installed()
    need(not marked()["commands_only"], "requires a desktop installation")
    workspace = identity(args.workspace)
    policy = ETC / "network.json"
    trusted_parent(policy)
    grants = []
    if exists(policy):
        need(stat.S_IMODE(safe_regular(policy).st_mode) == 0o600, "unsafe network policy permissions")
        grants = json.loads(policy.read_bytes())
    updated = [g for g in grants if g["workspace"] != workspace]
    if args.offline:
        need(not (args.allow or args.proxy or args.tls_name or args.private), "offline mode cannot include grants")
    else:
        binding = http(f"/v1/workspaces/{workspace}/desktop-state")
        need(binding["workspace_id"] == workspace and binding["phase"] == "active", "desktop is not active")
        need(args.allow and len(args.allow) <= 128, "specify --allow name=IPv4:port")
        destinations = []
        for rule in args.allow:
            name, _, address = rule.partition("=")
            need(len(name) <= 253 and all(re.fullmatch(r"[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?", label)
                                         for label in name.split(".")), "expected an exact ASCII hostname")
            destinations.append({"host":name.lower(), "address":network_address(address,args.private),
                                 "private":args.private})
        grant = {"workspace":workspace, "generation":binding["generation"], "destinations":destinations}
        need(not args.tls_name or (args.proxy and re.fullmatch(r"[a-zA-Z0-9.-]{1,253}",args.tls_name)),
             "a proxy address and certificate name are required for HTTPS")
        if args.proxy:
            proxy_ip = ipaddress.IPv4Address(args.proxy.rpartition(":")[0])
            grant["proxy"] = {"address":network_address(args.proxy,proxy_ip.is_private), "tls_name":args.tls_name}
        updated.append(grant)
    data = document(updated)
    need(len(updated) <= 64 and len(data) <= 65536, "policy exceeds the worker limit")
    with tempfile.NamedTemporaryFile(dir=ETC,delete=False) as f:
        tmp = Path(f.name)
        try:
            f.write(data)
            f.flush()
            os.fsync(f.fileno())
            os.replace(tmp,policy)
        finally:
            tmp.unlink(missing_ok=True)
    return {"workspace":workspace, "policy_written":True, "offline":args.offline}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    subs = parser.add_subparsers(dest="action", required=True)
    p = subs.add_parser("install")
    p.add_argument("--check", action="store_true", help="read-only verification and preflight")
    p.add_argument("--control-installation", help="PostgreSQL installation UUID. Install only the KVM node manager")
    p.add_argument("--kubernetes-placement", type=Path, help="private scheduler settings for this dedicated KVM node")
    mode = p.add_mutually_exclusive_group()
    mode.add_argument("--both", metavar="AGENT_IMAGE_ID", help="also enable the already configured local Docker runtime")
    mode.add_argument("--commands-only", action="store_true", help="use Firecracker commands and files; disable every desktop route")
    for name in ("doctor", "repair", "smoke", "uninstall"):
        subs.add_parser(name)
    subs.add_parser("prepare-restart")
    net = subs.add_parser("network")
    net.add_argument("workspace")
    net.add_argument("--allow", action="append")
    net.add_argument("--private", action="store_true")
    net.add_argument("--offline", action="store_true")
    net.add_argument("--proxy")
    net.add_argument("--tls-name")
    subs.add_parser("prepare-handoff").add_argument("--target-machine-id", required=True)
    for name in ("archive-checkpoint", "fetch-checkpoint"):
        cloud = subs.add_parser(name)
        cloud.add_argument("--endpoint", required=True)
        cloud.add_argument("--bucket", required=True)
        cloud.add_argument("--capture", required=True)
    args = parser.parse_args(argv)
    need(sys.platform == "linux" and os.geteuid() == 0, "run with sudo on the Linux installation host")
    os.umask(0o077)
    with lock():
        if args.action == "install":
            result = install(Path(__file__).resolve().parent, args.check, args.both, args.commands_only, args.kubernetes_placement, args.control_installation)
        elif args.action in ("smoke", "network", "prepare-restart", "prepare-handoff", "archive-checkpoint", "fetch-checkpoint") and "control_installation" in marked():
            raise ValueError("Use the shared control API for workloads. This installation owns only the KVM node manager.")
        elif args.action == "doctor":
            check_installed()
            requirements(marked()["both"])
            result = ready()
        elif args.action == "repair":
            result = repair()
        elif args.action == "network":
            result = network_policy(args)
        elif args.action == "smoke":
            result = smoke()
        elif args.action in ("prepare-restart", "prepare-handoff"):
            result = drain_for_restart(getattr(args,"target_machine_id",None))
        elif args.action in ("archive-checkpoint","fetch-checkpoint"):
            result = transfer_checkpoints(args)
        else:
            result = uninstall()
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, sqlite3.Error, subprocess.SubprocessError) as exc:
        print(f"goldenhoop-desktop: {exc}", file=sys.stderr)
        sys.exit(1)
