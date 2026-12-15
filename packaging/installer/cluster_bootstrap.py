"""Install one complete gVisor service on a managed or a prepared local node."""

import argparse
import base64
from datetime import datetime, timedelta, timezone
import errno
import hashlib
import hmac
import importlib.util
import ipaddress
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import signal
import socket
import stat
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlsplit
from uuid import UUID, uuid4

sys.path.insert(0, str(Path(__file__).resolve().parent))
from bootstrap import (GVISOR_DIR, GVISOR_SHA512, GVISOR_URL, ROOT, Refused, atomic, digest_file, download, install_gvisor,
                       install_packages, lock, offline_apt, output, port_available, private_root, protected,
                       require, run, serial, tested_ubuntu, unit, verify_gvisor)
from cluster_runtime import K3S_HOME, K3S_SOCKET, Runtime, use_images
import cluster_storage as storage
import cluster_recovery as recovery


K3S_RELEASE = "v1.37.3+k3s1"
K3S_SHA256 = "08ff1663d3e1aa392785c3d8928a33b296ccb6753037e00b490ce35a9810ec3c"
# Extracted bin/k3s from the verified amd64 launcher above. Linux uses exec
# to replace the launcher with this payload while retaining systemd's MainPID.
K3S_PAYLOAD_SHA256 = "b18143f16b8fee54fa391de3204e9c522193517a4593715bc02c6aa9a6113e83"
K3S_IMAGES_SHA256 = "0dc2fb9892e27f19c72ef640310afa20ee418b653a0049b44dce21bafbd8a308"
K3S_DOWNLOAD = "https://github.com/k3s-io/k3s/releases/download/" + K3S_RELEASE.replace("+", "%2B") + "/"
MEMORY_VOLUME_GATE = "feature-gates=InPlacePodVerticalScalingMemoryBackedVolumes=true"
# A beta.4 repair must retain the already-running cluster, including its PID.
# These old pins are never candidates for a download or a new installation.
RECOVERY_RELEASE = "v1.36.7+k3s1"
RECOVERY_BINARY = "4fb5ac92de0e3a374e84120d2b4b593aa70e2b48a15a5f75fe5b609bf056122f"
RECOVERY_IMAGES = "c7b8304be598b57acfe2a992b84e0e51c683ce17f0a609d694405d202689d4a0"
RECOVERY_PAYLOAD = "84bd34b0c17c40b64e8a86c19db1e074ee7219c1f74be5b6db28ae606789d6ef"
K3S_UNIT = "goldenhoop-k3s.service"
K3S_AGENT_UNIT = "goldenhoop-k3s-agent.service"
K3S_AGENT_HOME = ROOT / "k3s-agent"
SYSTEMD_UNIT_DIR = Path("/etc/systemd/system")
CGROUP_ROOT = Path("/sys/fs/cgroup")
POD_NETWORK = "10.42.0.0/16"
SERVICE_NETWORK = "10.43.0.0/16"
PID_LIMIT = 256
DEFAULT_PORTS = {"api": 17893, "node": 18443, "postgres": 17432, "s3": 17900}
OWNER = "goldenhoop.io/bootstrap-id"


def read(path):
    return json.loads(path.read_bytes())


def record(path, obj):
    atomic(path, serial(obj) + b"\n")


def keep(path, data, mode=0o600):
    if os.path.lexists(path):
        require(protected(path).st_mode & 0o777 == mode and path.read_bytes() == data,
                f"保留已有文件，请核对其安装归属和内容：{path}")
    else:
        atomic(path, data, mode)


def owned_directory(path, enrollment):
    if not os.path.lexists(path):
        with tempfile.TemporaryDirectory(dir=path.parent, prefix=".enroll-") as temp:
            stage = Path(temp) / "install"
            stage.mkdir(mode=0o700)
            keep(stage / "owner.json", serial(enrollment) + b"\n")
            stage.rename(path)
    private_root(path)
    keep(path / "owner.json", serial(enrollment) + b"\n")


def wait(check, seconds, message):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        value = check()
        if value:
            return value
        time.sleep(1)
    raise Refused(message)


def systemd_start(name, command, *, after=(), path=None, delegate=False):
    clean = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
    # All unit arguments are installer-owned paths or values, never credentials.
    require(all(re.fullmatch(r"[A-Za-z0-9_./:=@,-]+", str(arg)) for arg in command)
            and all(re.fullmatch(r"[A-Za-z0-9_.@-]+\.service", x) for x in after), "systemd 启动参数无效。")
    dependencies = ("Requires=" + " ".join(after) + "\n") if after else ""
    order = "After=network-online.target " + " ".join(after)
    delegation = "Delegate=yes\nTasksMax=infinity\nLimitNOFILE=1048576\n" if delegate else ""
    # K3s' containerd needs traversable OCI roots; its host state stays under a private directory.
    mask = "0022" if name in (K3S_UNIT, K3S_AGENT_UNIT) else "0077"
    body = ("[Unit]\nDescription=GoldenHoop " + name + "\nWants=network-online.target\n"
            + order + "\n" + dependencies + "\n[Service]\nType=exec\n"
            + "Environment=PATH=" + (str(path) + ":" if path else "") + clean + "\n"
            + "ExecStart=" + " ".join(map(str, command)) + "\n"
            + f"UMask={mask}\nRestart=on-failure\nRestartSec=5\nKillMode=mixed\nTimeoutStopSec=60\n"
            + delegation
            + "\n[Install]\nWantedBy=multi-user.target\n")
    dest = Path("/etc/systemd/system") / name
    if not os.path.lexists(dest):
        require(unit(name)["LoadState"] == "not-found", f"已有系统服务 {name}。")
    protected(dest.parent, directory=True)
    keep(dest, body.encode(), 0o644)
    run(["systemctl", "daemon-reload"])
    run(["systemctl", "enable", "--now", name], timeout=100)


class Kube:
    def __init__(self, executable, config, context, *, request_timeout=25):
        self.base = [str(executable), "--kubeconfig", str(config), "--context", context,
                     f"--request-timeout={request_timeout}s"]
        self.context = context

    def cmd(self, *args, **kw):
        return output([*self.base, *args], **kw)

    def get(self, *resource, optional=False):
        options = ["--ignore-not-found"] if optional else []
        result = self.cmd("get", *resource, *options, "-o", "json")
        return json.loads(result) if result else None

    def config(self, *, private=False):
        flags = ["--raw", "--flatten"] if private else []
        return json.loads(self.cmd("config", "view", "--minify", *flags, "-o", "json"))

    def identity(self):
        conf = self.config()
        require(len(conf.get("contexts", [])) == len(conf.get("clusters", [])) == 1, "无法唯一选择 context。")
        cluster, = [row["cluster"] for row in conf["clusters"]]
        server = urlsplit(cluster["server"])
        require(server.scheme == "https" and server.hostname and not (server.username or server.password or
                server.query or server.fragment or cluster.get("insecure-skip-tls-verify")), "需要校验证书的 HTTPS kubeconfig。")
        user = json.loads(self.cmd("auth", "whoami", "-o", "json"))["status"]["userInfo"]["username"]
        require(user and user != "system:anonymous" and user.isprintable(), "未取得 Kubernetes 身份。")
        return {"server": cluster["server"], "user": user, "context": self.context,
                "cluster_uid": self.get("namespace", "kube-system")["metadata"]["uid"]}


def matches(live, desired):
    if isinstance(desired, dict):
        return isinstance(live, dict) and all(matches(live.get(k), v) for k, v in desired.items())
    if isinstance(desired, list):
        return isinstance(live, list) and len(live) == len(desired) and all(map(matches, live, desired))
    return live == desired


def resource(api, kind, name, owner, namespace=None, **body):
    meta = {"name": name, "annotations": {OWNER: owner}}
    if namespace is not None:
        meta["namespace"] = namespace
    return {"apiVersion": api, "kind": kind, "metadata": meta, **body}


def create(kube, wanted):
    meta = wanted["metadata"]
    where = ["-n", meta["namespace"]] if "namespace" in meta else []
    name = [wanted["kind"], meta["name"]]
    obj = kube.get(*name, *where, optional=True)
    if obj is None:
        kube.cmd("create", "--field-manager=goldenhoop-bootstrap", "-f", "-", data=serial(wanted))
        obj = kube.get(*name, *where)
    require(matches(obj, wanted) and not obj["metadata"].get("deletionTimestamp"),
            f"现有 Kubernetes 对象的安装归属或配置不同：{wanted['kind']}/{meta['name']}。")
    return obj


def installed_private_file(raw):
    path = Path(raw)
    require(path.is_absolute() and path.resolve(strict=True) == path
            and protected(path).st_mode & 0o077 == 0, "请提供无符号链接的 root 私有文件。")
    return path


def node_details(kube, name):
    node = kube.get("node", name)
    meta, status = node["metadata"], node["status"]
    labels = meta.get("labels", {})
    machine = Path("/etc/machine-id").read_text().strip()
    require(meta["name"] == name and not meta.get("deletionTimestamp") and machine and
            status["nodeInfo"]["machineID"] == machine and
            labels.get("kubernetes.io/os") == "linux" and labels.get("kubernetes.io/arch") == "amd64" and
            any(x.get("type") == "Ready" and x.get("status") == "True" for x in status.get("conditions", [])),
            "请在目标集群中已 Ready 的本机 Linux x86-64 节点上运行向导。")
    label = labels.get("kubernetes.io/hostname")
    require(label and re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9._-]{0,62}", label), "目标节点缺少有效 hostname 标签。")
    peers = kube.get("nodes", "-l", "kubernetes.io/hostname=" + label)["items"]
    require(len(peers) == 1 and peers[0]["metadata"]["uid"] == meta["uid"], "目标节点标签不唯一。")
    config = json.loads(kube.cmd("get", "--raw", f"/api/v1/nodes/{name}/proxy/configz"))
    limit = config["kubeletconfig"]["podPidsLimit"]
    require(type(limit) is int and 0 < limit <= 2**32 - 1, "目标 kubelet 需要固定的 Pod PID 上限。")
    return {"name": name, "uid": meta["uid"], "hostname": label, "pod_pid_limit": limit}


def private_address():
    route, *_ = json.loads(output(["ip", "-j", "route", "get", "192.0.2.1"]))
    address = ipaddress.IPv4Address(route["prefsrc"])
    require(any(address in ipaddress.IPv4Network(x) for x in ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16")),
            "新建 K3s 需要 RFC1918 私网接口。")
    return str(address)


def resize_args(*, server):
    """Pass the same 1.37 memory volume feature gate to server and joining kubelets."""
    args = {"kubelet-arg": [f"pod-max-pids={PID_LIMIT}", MEMORY_VOLUME_GATE]}
    if server:
        for component in ("kube-apiserver", "kube-controller-manager", "kube-scheduler"):
            args[component + "-arg"] = [MEMORY_VOLUME_GATE]
    return args


def k3s_preflight():
    if os.path.lexists(K3S_HOME):
        private_root(K3S_HOME)
        require((K3S_HOME / "owner.json").is_file(), "发现没有安装记录的 K3s 目录。")
        protected(K3S_HOME / "owner.json")
        spec = read(K3S_HOME / "owner.json")
        if spec.get("release") == RECOVERY_RELEASE:
            # Never reconstruct missing files from an older package.
            for item, expected in ((K3S_HOME / "k3s", RECOVERY_BINARY),
                    (K3S_HOME / "data/agent/images/k3s-airgap-images-amd64.tar.zst", RECOVERY_IMAGES)):
                protected(item)
                require(digest_file(item) == expected, "专用 K3s 程序摘要不符。")
            service = unit(K3S_UNIT)
            require(service["ActiveState"] == "active" and int(service["MainPID"]) > 1
                    and digest_file(Path("/proc") / str(service["MainPID"]) / "exe") == RECOVERY_PAYLOAD,
                    "专用 K3s 服务未运行。")
        require(spec["release"] in (K3S_RELEASE, RECOVERY_RELEASE) and private_address() == spec["address"],
                "原 K3s 安装的版本或私网 IP 不同。")
        return spec
    require(not shutil.which("k3s") and not any(os.path.lexists(Path(p)) for p in
            ("/etc/rancher/k3s", "/etc/rancher/node/password", "/var/lib/rancher/k3s", "/run/k3s",
             "/run/flannel/subnet.env", "/var/lib/kubelet/config.yaml", "/etc/kubernetes/manifests/kube-apiserver.yaml"))
            and unit(K3S_UNIT)["LoadState"] == "not-found", "发现已有 Kubernetes/K3s 主机配置，请选已有集群。")
    address = private_address()
    routes = json.loads(output(["ip", "-j", "route", "show", "table", "all"]))
    subnets = [ipaddress.IPv4Network(n) for n in (POD_NETWORK, SERVICE_NETWORK)]
    for route in routes:
        dest = route.get("dst", "default")
        if dest != "default":
            network = ipaddress.ip_network(dest, strict=False)
            require(not any(network.version == n.version and network.overlaps(n) for n in subnets),
                    f"K3s 网络与已有路由重叠：{dest}")
    for addr, port in ((address, 6443), ("127.0.0.1", 6444), (address, 10250)):
        try:
            with socket.create_server((addr, port)):
                pass
        except OSError:
            raise Refused(f"K3s 所需的端口 {addr}:{port} 已被占用。") from None
    return {"release": K3S_RELEASE, "address": address, "node": socket.gethostname().lower()}


def wait_for_k3s_node(kube, name, *, seconds=240):
    # K3s writes kubeconfig before the API is ready and before the node registers.
    deadline = time.monotonic() + seconds
    command = [*kube.base, "get", "node", name, "--ignore-not-found", "-o", "json"]
    while (remaining := deadline - time.monotonic()) > 0:
        reply = run(command, timeout=min(5, remaining), check=False)
        if reply is not None and reply.returncode == 0 and reply.stdout.strip():
            node = json.loads(reply.stdout)
            require(node.get("kind") == "Node" and node.get("metadata", {}).get("name") == name,
                    "K3s 返回的节点与安装计划不符。")
            if any(c.get("type") == "Ready" and c.get("status") == "True"
                   for c in node.get("status", {}).get("conditions", [])):
                if time.monotonic() <= deadline:
                    return
        if (remaining := deadline - time.monotonic()) > 0:
            time.sleep(min(1, remaining))
    raise Refused("K3s 节点未在规定时间内注册并就绪，请检查 goldenhoop-k3s.service。")


def managed_k3s_admin():
    """Bind administrative operations to the locally owned, pinned K3s server."""
    require(os.geteuid() == 0, "专用 K3s 管理需要 root。")
    private_root(K3S_HOME)
    protected(K3S_HOME / "owner.json")
    host = k3s_preflight()
    binary, config = K3S_HOME / "k3s", K3S_HOME / "admin.yaml"
    protected(binary)
    protected(config)
    expected = RECOVERY_BINARY if host.get("release") == RECOVERY_RELEASE else K3S_SHA256
    require(digest_file(binary) == expected, "专用 K3s 程序摘要不符。")
    require(unit(K3S_UNIT)["ActiveState"] == "active", "专用 K3s 服务未运行。")
    kube = Kube(K3S_HOME / "kubectl", config, "default")
    return binary, config, kube, kube.identity()["cluster_uid"]


def join_secret_records(kube, description):
    # Only metadata fields reach stdout; bootstrap-token secret bytes do not.
    rows = kube.cmd("get", "secrets", "-n", "kube-system", "--field-selector",
                    "type=bootstrap.kubernetes.io/token", "-o",
                    "custom-columns=NAME:.metadata.name,DESCRIPTION:.data.description,EXPIRATION:.data.expiration",
                    "--no-headers")
    result = []
    for row in rows.splitlines():
        parts = row.split()
        require(len(parts) == 3 and re.fullmatch(r"bootstrap-token-[a-z0-9]{6}", parts[0]),
                "无法安全读取加入凭据清单。")
        if parts[1] == "<none>":
            continue
        try:
            desc = base64.b64decode(parts[1], validate=True).decode("utf-8")
        except (ValueError, UnicodeError):
            raise Refused("无法安全读取加入凭据说明。") from None
        if desc == description:
            try:
                expiry = base64.b64decode(parts[2], validate=True).decode("ascii")
            except (ValueError, UnicodeError):
                raise Refused("无法安全读取加入凭据到期时间。") from None
            result.append((parts[0].removeprefix("bootstrap-token-"), expiry))
    return result


def revoke_join_token(binary, config, kube, description):
    records = join_secret_records(kube, description)
    for token_id, _expiry in records:
        # K3s accepts an ID alone; never put the secret in argv.
        run([str(binary), "token", "delete", "--kubeconfig", str(config), token_id], timeout=30)
    require(not join_secret_records(kube, description), "未能确认加入凭据已撤销。")
    return len(records)


def join_token_directory():
    directory = K3S_HOME / "join-tokens"
    if not os.path.lexists(directory):
        directory.mkdir(mode=0o700)
    private_root(directory)
    return directory


def create_join_token():
    with lock("cluster-bootstrap.lock"):
        binary, config, kube, cluster_uid = managed_k3s_admin()
        directory = join_token_directory()
        request = uuid4().hex
        description = "goldenhoop-join-" + request
        journal = directory / (request + ".json")
        token_file = directory / (request + ".token")
        require(not os.path.lexists(journal) and not os.path.lexists(token_file), "加入记录已存在。")
        data = {"format": 1, "cluster_uid": cluster_uid, "description": description, "status": "creating"}
        record(journal, data)
        try:
            response = run([str(binary), "token", "create", "--ttl", "10m", "--description", description,
                            "--kubeconfig", str(config)], timeout=30)
            token = response.stdout.strip().decode("ascii")
            match = re.fullmatch(r"K10[0-9a-f]{64}::([a-z0-9]{6})\.[a-z0-9]{16}", token)
            require(match is not None, "K3s 返回了无效的安全格式凭据。")
            records = join_secret_records(kube, description)
            require(len(records) == 1 and records[0][0] == match[1], "无法确认凭据身份。")
            expiry = datetime.fromisoformat(records[0][1].replace("Z", "+00:00"))
            remaining = (expiry - datetime.now(timezone.utc)).total_seconds()
            require(0 < remaining <= 660, "凭据到期时间不符合短时要求。")
            fd = os.open(token_file, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
            with os.fdopen(fd, "wb") as file:
                file.write(token.encode("ascii") + b"\n")
                file.flush()
                os.fsync(file.fileno())
            data.update(status="active", token_id=match[1], expires=records[0][1])
            record(journal, data)
            return journal, token_file, data
        except BaseException:
            # A timed-out create may have succeeded remotely; search by the
            # unique pre-recorded description and revoke, never by guessing.
            try:
                removed = revoke_join_token(binary, config, kube, description)
            except Exception:
                data["status"] = "cleanup_uncertain"
                record(journal, data)
                raise Refused("凭据创建失败，无法确认撤销；保留记录并等待短时凭据过期。") from None
            if not removed:
                # A lost create reply or stale listing cannot prove absence.
                data["status"] = "cleanup_uncertain"
                record(journal, data)
                raise Refused("凭据创建结果不确定；保留记录，稍后重查撤销或等待过期。") from None
            if os.path.lexists(token_file):
                token_file.unlink()
            data["status"] = "revoked"
            record(journal, data)
            raise


def finish_join_token(request, *, remove_bound_files=True):
    require(re.fullmatch(r"[0-9a-f]{32}", request) is not None, "加入记录编号无效。")
    with lock("cluster-bootstrap.lock"):
        binary, config, kube, cluster_uid = managed_k3s_admin()
        directory = join_token_directory()
        journal, token_file = directory / (request + ".json"), directory / (request + ".token")
        require(not journal.is_symlink(), "加入记录不能是符号链接。")
        protected(journal)
        data = read(journal)
        require(data.get("format") == 1 and data.get("cluster_uid") == cluster_uid and
                data.get("description") == "goldenhoop-join-" + request,
                "加入记录与本机集群不匹配。")
        removed = revoke_join_token(binary, config, kube, data["description"])
        if data.get("status") != "revoked" and not removed:
            raise Refused("创建结果仍可能延迟出现；保留记录并由管理员核查。")
        secret_files = [token_file]
        if remove_bound_files and data.get("target"):
            secret_files += [directory / (request + ".join.json"), directory / (request + ".management-key")]
        for secret_file in secret_files:
            if os.path.lexists(secret_file):
                protected(secret_file)
                require(secret_file.stat().st_mode & 0o777 == 0o600, "凭据文件权限不符合要求。")
                secret_file.unlink()
        data["status"] = "revoked"
        record(journal, data)


def bind_join_target(request, name, machine, address):
    require(re.fullmatch(r"[0-9a-f]{32}", request) is not None, "加入记录编号无效。")
    require(re.fullmatch(r"[a-z0-9](?:[a-z0-9.-]{0,251}[a-z0-9])?", name) is not None,
            "节点名称无效。")
    require(re.fullmatch(r"[0-9a-f]{32}", machine) is not None, "目标 machine-id 无效。")
    target_ip = ipaddress.IPv4Address(address)
    require(any(target_ip in ipaddress.IPv4Network(net) for net in
                ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16")), "目标节点需要私网 IPv4。")
    with lock("cluster-bootstrap.lock"):
        _binary, _config, kube, cluster_uid = managed_k3s_admin()
        directory = join_token_directory()
        journal, token_file = directory / (request + ".json"), directory / (request + ".token")
        bundle = directory / (request + ".join.json")
        key_file = directory / (request + ".management-key")
        require(protected(journal).st_size <= 16384 and protected(token_file).st_size <= 256,
                "加入记录或凭据文件过大。")
        require(journal.stat().st_mode & 0o777 == token_file.stat().st_mode & 0o777 == 0o600,
                "加入记录和凭据文件必须为 root:0600。")
        data = read(journal)
        require(data.get("format") == 1 and data.get("cluster_uid") == cluster_uid and
                data.get("description") == "goldenhoop-join-" + request and data.get("status") == "active",
                "加入记录不是本集群的有效凭据。")
        require(datetime.fromisoformat(data["expires"].replace("Z", "+00:00")) > datetime.now(timezone.utc),
                "加入凭据已过期。")
        require(kube.get("node", name, optional=True) is None, "目标节点名已存在，不能接管。")
        host = k3s_preflight()
        require(host.get("release", K3S_RELEASE) == K3S_RELEASE, "原 K3s 安装的版本或私网 IP 不同。")
        require(address != host["address"] and name != host["node"], "目标不能是本机控制节点。")
        require(machine != Path("/etc/machine-id").read_text().strip(), "目标 machine-id 与本机相同。")
        token = token_file.read_text("ascii").strip()
        match = re.fullmatch(r"K10[0-9a-f]{64}::([a-z0-9]{6})\.[a-z0-9]{16}", token)
        require(match is not None and match[1] == data["token_id"], "本地凭据与记录不符。")
        key = secrets.token_hex(32)
        payload = {"format": 1, "release": K3S_RELEASE, "server": "https://" + host["address"] + ":6443",
                   "cluster_uid": cluster_uid, "request": request, "node": name, "machine_id": machine,
                   "node_ip": address, "expires": data["expires"], "token": token, "management_key": key}
        key_created = bundle_created = False
        try:
            key_fd = os.open(key_file, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
            key_created = True
            with os.fdopen(key_fd, "wb") as file:
                file.write(key.encode("ascii") + b"\n")
                file.flush()
                os.fsync(file.fileno())
            fd = os.open(bundle, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
            bundle_created = True
            with os.fdopen(fd, "wb") as file:
                file.write(serial(payload) + b"\n")
                file.flush()
                os.fsync(file.fileno())
            data["target"] = {"node": name, "machine_id": machine, "node_ip": address}
            record(journal, data)
        except BaseException:
            if bundle_created:
                bundle.unlink(missing_ok=True)
            if key_created:
                key_file.unlink(missing_ok=True)
            raise
        return bundle


def confirm_join_target(request):
    require(re.fullmatch(r"[0-9a-f]{32}", request) is not None, "加入记录编号无效。")
    with lock("cluster-bootstrap.lock"):
        binary, config, kube, cluster_uid = managed_k3s_admin()
        directory = join_token_directory()
        journal = directory / (request + ".json")
        protected(journal)
        data = read(journal)
        require(data.get("format") == 1 and data.get("cluster_uid") == cluster_uid and
                data.get("description") == "goldenhoop-join-" + request and data.get("status") == "active",
                "加入记录与本集群不匹配。")
        target = data["target"]
        node = kube.get("node", target["node"])
        meta, status = node["metadata"], node["status"]
        labels = meta.get("labels", {})
        require(meta.get("name") == target["node"] and not meta.get("deletionTimestamp") and
                not any(k in labels for k in ("node-role.kubernetes.io/control-plane", "node-role.kubernetes.io/master")) and
                labels.get("kubernetes.io/os") == "linux" and labels.get("kubernetes.io/arch") == "amd64" and
                status.get("nodeInfo", {}).get("machineID") == target["machine_id"] and
                any(a.get("type") == "InternalIP" and a.get("address") == target["node_ip"]
                    for a in status.get("addresses", [])) and
                any(c.get("type") == "Ready" and c.get("status") == "True" for c in status.get("conditions", [])),
                "目标节点身份、私网地址或 Ready 状态不符。")
        uid = str(UUID(meta["uid"]))
        hostname = labels.get("kubernetes.io/hostname", "")
        require(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]{0,62}", hostname) is not None,
                "目标节点缺少有效 hostname 标签。")
        peers = kube.get("nodes", "-l", "kubernetes.io/hostname=" + hostname)["items"]
        require(len(peers) == 1 and peers[0]["metadata"]["uid"] == uid, "目标节点 hostname 不唯一。")
        records = join_secret_records(kube, data["description"])
        require(len(records) == 1 and records[0][0] == data["token_id"], "无法确认待撤销的凭据身份。")
        # Persist the observed UID before revocation. A crash after deletion is
        # an explicit incomplete state, never an inferred successful join.
        data.update(status="finalizing", node_uid=uid)
        record(journal, data)
        require(revoke_join_token(binary, config, kube, data["description"]) == 1, "未确认凭据撤销。")
        for path in (directory / (request + ".token"), directory / (request + ".join.json")):
            if os.path.lexists(path):
                info = protected(path)
                require(info.st_mode & 0o777 == 0o600, "本地凭据文件权限无效。")
                path.unlink()
        data.update(status="joined", node_uid=uid)
        record(journal, data)
        return uid


def list_join_token_records():
    with lock("cluster-bootstrap.lock"):
        _binary, _config, _kube, cluster_uid = managed_k3s_admin()
        directory = join_token_directory()
        result = []
        for journal in sorted(directory.glob("*.json")):
            if journal.name.endswith((".join.json", ".retire.json")):
                continue
            request = journal.stem
            require(re.fullmatch(r"[0-9a-f]{32}", request) is not None and not journal.is_symlink(),
                    "发现无法识别的加入记录。")
            info = protected(journal)
            require(info.st_mode & 0o777 == 0o600 and info.st_size <= 16384, "加入记录权限或大小无效。")
            data = read(journal)
            require(data.get("format") == 1 and data.get("cluster_uid") == cluster_uid and
                    data.get("description") == "goldenhoop-join-" + request and
                    data.get("status") in ("creating", "active", "finalizing", "cleanup_uncertain", "revoked", "joined", "retired"),
                    "加入记录与本机集群不匹配。")
            result.append((request, data["status"]))
        return result


def managed_agent(kube, cluster_uid, request):
    require(re.fullmatch(r"[0-9a-f]{32}", request) is not None, "加入记录编号无效。")
    journal = join_token_directory() / (request + ".json")
    info = protected(journal)
    require(info.st_mode & 0o777 == 0o600 and info.st_size <= 16384, "节点记录权限或大小无效。")
    data = read(journal)
    require(data.get("format") == 1 and data.get("cluster_uid") == cluster_uid and
            data.get("description") == "goldenhoop-join-" + request and data.get("status") == "joined",
            "仅能管理本集群已确认加入的 agent。")
    target, uid = data["target"], data["node_uid"]
    require(str(UUID(uid)) == uid and re.fullmatch(r"[a-z0-9](?:[a-z0-9.-]{0,251}[a-z0-9])?",
                                                    target["node"]) is not None, "节点记录身份无效。")
    node = kube.get("node", target["node"])
    meta, status = node["metadata"], node["status"]
    labels = meta.get("labels", {})
    require(meta.get("name") == target["node"] and meta.get("uid") == uid and not meta.get("deletionTimestamp") and
            not any(key in labels for key in ("node-role.kubernetes.io/control-plane", "node-role.kubernetes.io/master")) and
            target["node"] != k3s_preflight()["node"] and
            labels.get("kubernetes.io/os") == "linux" and labels.get("kubernetes.io/arch") == "amd64" and
            status.get("nodeInfo", {}).get("machineID") == target["machine_id"] and
            any(x.get("type") == "InternalIP" and x.get("address") == target["node_ip"]
                for x in status.get("addresses", [])), "目标节点 UID、身份或控制面角色不符。")
    return journal, data, node


def patch_node_scheduling(kube, node, unschedulable, request):
    meta = node["metadata"]
    version = meta.get("resourceVersion")
    require(isinstance(version, str) and version, "无法读取节点版本。")
    annotation = "goldenhoop.io/maintenance-id"
    annotations = meta.get("annotations") or {}
    patch = [{"op": "test", "path": "/metadata/uid", "value": meta["uid"]},
             {"op": "test", "path": "/metadata/resourceVersion", "value": version}]
    if unschedulable:
        require(annotation not in annotations, "节点已有维护标记，不能接管。")
        if not meta.get("annotations"):
            patch.append({"op": "add", "path": "/metadata/annotations", "value": {annotation: request}})
        else:
            patch.append({"op": "add", "path": "/metadata/annotations/goldenhoop.io~1maintenance-id", "value": request})
    else:
        require(annotations.get(annotation) == request, "节点维护标记不属于本记录。")
        patch.extend([{"op": "test", "path": "/metadata/annotations/goldenhoop.io~1maintenance-id", "value": request},
                      {"op": "remove", "path": "/metadata/annotations/goldenhoop.io~1maintenance-id"}])
    patch.append({"op": "add", "path": "/spec/unschedulable", "value": unschedulable})
    kube.cmd("patch", "node", meta["name"], "--type=json", "-p", serial(patch).decode())


def cordon_managed_agent(request):
    with lock("cluster-bootstrap.lock"):
        _binary, _config, kube, cluster_uid = managed_k3s_admin()
        journal, data, node = managed_agent(kube, cluster_uid, request)
        require(not node.get("spec", {}).get("unschedulable", False) and
                data.get("maintenance", {}).get("state") in (None, "resumed"),
                "节点已被封锁或维护状态不明确，不能接管。")
        data["maintenance"] = {"state": "cordoning"}
        record(journal, data)
        patch_node_scheduling(kube, node, True, request)
        _journal, _data, observed = managed_agent(kube, cluster_uid, request)
        require(observed.get("spec", {}).get("unschedulable") is True and
                observed["metadata"].get("annotations", {}).get("goldenhoop.io/maintenance-id") == request,
                "未确认节点封锁调度及维护归属。")
        data["maintenance"] = {"state": "cordoned"}
        record(journal, data)


def drainable_pods(kube, node_name):
    items = kube.get("pods", "--all-namespaces", "--field-selector", "spec.nodeName=" + node_name)["items"]
    result = []
    for pod in items:
        meta, spec = pod["metadata"], pod["spec"]
        require(spec.get("nodeName") == node_name, "Pod 的实际节点与查询不符。")
        owners = [owner for owner in meta.get("ownerReferences", []) if owner.get("controller") is True]
        if meta.get("annotations", {}).get("kubernetes.io/config.mirror") or any(
                owner.get("kind") == "DaemonSet" for owner in owners):
            continue
        require(len(owners) == 1 and owners[0].get("kind") in
                ("ReplicaSet", "StatefulSet", "ReplicationController", "Job"), "发现未受支持的独立 Pod；不自动驱逐。")
        require(all(set(volume) <= {"name", "secret", "configMap", "projected", "downwardAPI", "persistentVolumeClaim"}
                    for volume in spec.get("volumes", [])), "发现可能包含节点本地数据的卷；不自动驱逐。")
        name, namespace, uid = meta["name"], meta["namespace"], meta["uid"]
        require(re.fullmatch(r"[a-z0-9](?:[a-z0-9.-]{0,251}[a-z0-9])?", name) is not None and
                re.fullmatch(r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?", namespace) is not None and
                str(UUID(uid)) == uid, "Pod 身份无效。")
        owner = owners[0]
        owner_name, owner_uid = owner.get("name", ""), owner.get("uid", "")
        require(re.fullmatch(r"[a-z0-9](?:[a-z0-9.-]{0,251}[a-z0-9])?", owner_name) is not None and
                str(UUID(owner_uid)) == owner_uid, "Pod 控制器身份无效。")
        controller = kube.get(owner["kind"].lower(), owner_name, "-n", namespace, optional=True)
        require(controller is not None and controller.get("metadata", {}).get("uid") == owner_uid and
                not controller["metadata"].get("deletionTimestamp"), "Pod 控制器不存在或身份已变化。")
        result.append((namespace, name, uid, bool(meta.get("deletionTimestamp"))))
    return result


def drain_managed_agent(request, *, seconds=180):
    with lock("cluster-bootstrap.lock"):
        _binary, _config, kube, cluster_uid = managed_k3s_admin()
        journal, data, node = managed_agent(kube, cluster_uid, request)
        require(data.get("maintenance", {}).get("state") in ("cordoned", "drain_incomplete") and
                node.get("spec", {}).get("unschedulable") is True and
                node["metadata"].get("annotations", {}).get("goldenhoop.io/maintenance-id") == request,
                "须先由本向导封锁节点调度。")
        name = node["metadata"]["name"]
        pods = drainable_pods(kube, name)  # Validate every candidate before the first eviction.
        data["maintenance"] = {"state": "draining"}
        record(journal, data)
        try:
            deadline = time.monotonic() + seconds
            sent = set()
            while pods:
                require(time.monotonic() < deadline, "排空超时；节点保持封锁。")
                for namespace, pod_name, uid, deleting in pods:
                    if deleting or uid in sent:
                        continue
                    require(time.monotonic() < deadline, "排空超时；节点保持封锁。")
                    _journal, _data, current = managed_agent(kube, cluster_uid, request)
                    require(current.get("spec", {}).get("unschedulable") is True and
                            current["metadata"].get("annotations", {}).get("goldenhoop.io/maintenance-id") == request,
                            "节点封锁或维护归属已变化。")
                    eviction = {"apiVersion": "policy/v1", "kind": "Eviction",
                                "metadata": {"name": pod_name, "namespace": namespace},
                                "deleteOptions": {"preconditions": {"uid": uid}}}
                    kube.cmd("create", "--raw", f"/api/v1/namespaces/{namespace}/pods/{pod_name}/eviction",
                             "-f", "-", data=serial(eviction))
                    sent.add(uid)
                time.sleep(min(2, max(0, deadline - time.monotonic())))
                pods = drainable_pods(kube, name)
            _journal, _data, node = managed_agent(kube, cluster_uid, request)
            require(node.get("spec", {}).get("unschedulable") is True and
                    node["metadata"].get("annotations", {}).get("goldenhoop.io/maintenance-id") == request,
                    "节点封锁或维护归属已变化。")
            data["maintenance"] = {"state": "drained"}
            record(journal, data)
        except BaseException:
            data["maintenance"] = {"state": "drain_incomplete"}
            record(journal, data)
            raise


def resume_managed_agent(request):
    with lock("cluster-bootstrap.lock"):
        _binary, _config, kube, cluster_uid = managed_k3s_admin()
        journal, data, node = managed_agent(kube, cluster_uid, request)
        require(data.get("maintenance", {}).get("state") in ("cordoned", "drained", "drain_incomplete") and
                node.get("spec", {}).get("unschedulable") is True and
                node["metadata"].get("annotations", {}).get("goldenhoop.io/maintenance-id") == request,
                "节点不是本向导已确认封锁的状态。")
        pods = kube.get("pods", "--all-namespaces", "--field-selector",
                        "spec.nodeName=" + node["metadata"]["name"])["items"]
        require(all(pod.get("spec", {}).get("nodeName") == node["metadata"]["name"] and
                    not pod.get("metadata", {}).get("deletionTimestamp") for pod in pods),
                "节点 Pod 状态不明或仍有 Pod 正在终止；不能恢复调度。")
        data["maintenance"] = {"state": "resuming"}
        record(journal, data)
        patch_node_scheduling(kube, node, False, request)
        _journal, _data, observed = managed_agent(kube, cluster_uid, request)
        require(not observed.get("spec", {}).get("unschedulable", False) and
                "goldenhoop.io/maintenance-id" not in observed["metadata"].get("annotations", {}),
                "未确认节点恢复调度。")
        data["maintenance"] = {"state": "resumed"}
        record(journal, data)


def management_key(path):
    info = protected(path)
    require(info.st_mode & 0o777 == 0o600 and info.st_size <= 128, "节点管理密钥权限无效。")
    value = path.read_text("ascii").strip()
    require(re.fullmatch(r"[0-9a-f]{64}", value) is not None, "节点管理密钥格式无效。")
    return bytes.fromhex(value)


def signed_management(value, key):
    return hmac.new(key, serial(value), hashlib.sha256).hexdigest()


def private_transfer_file(path):
    path = Path(path)
    require(path.is_absolute() and path.parent.resolve() == path.parent and not path.is_symlink(),
            "交换文件须为无符号链接的绝对路径。")
    for parent in path.parents:
        protected(parent, directory=True)
    private_root(path.parent)
    return path


def retirement_challenge(request):
    with lock("cluster-bootstrap.lock"):
        _binary, _config, kube, cluster_uid = managed_k3s_admin()
        journal, data, node = managed_agent(kube, cluster_uid, request)
        require(data.get("maintenance", {}).get("state") == "drained" and
                node.get("spec", {}).get("unschedulable") is True and
                node["metadata"].get("annotations", {}).get("goldenhoop.io/maintenance-id") == request,
                "退役前须完成本向导的封锁和排空。")
        pods = kube.get("pods", "--all-namespaces", "--field-selector",
                        "spec.nodeName=" + node["metadata"]["name"])["items"]
        require(not pods, "节点仍有 Pod（包括 DaemonSet 或静态 Pod）；不能退役。")
        directory = join_token_directory()
        key = management_key(directory / (request + ".management-key"))
        value = {"format": 1, "request": request, "cluster_uid": cluster_uid, "node": data["target"]["node"],
                 "node_uid": data["node_uid"], "machine_id": data["target"]["machine_id"],
                 "node_ip": data["target"]["node_ip"], "nonce": secrets.token_hex(32),
                 "expires": (datetime.now(timezone.utc) + timedelta(minutes=10)).isoformat()}
        challenge = {**value, "mac": signed_management(value, key)}
        path = directory / (request + ".retire.json")
        fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
        try:
            with os.fdopen(fd, "wb") as file:
                file.write(serial(challenge) + b"\n")
                file.flush()
                os.fsync(file.fileno())
            data["maintenance"] = {"state": "retire_pending", "nonce": value["nonce"]}
            record(journal, data)
        except BaseException:
            path.unlink(missing_ok=True)
            raise
        return path


def checked_retirement_challenge(raw, key):
    require(isinstance(raw, dict) and set(raw) == {"format", "request", "cluster_uid", "node", "node_uid",
                                                   "machine_id", "node_ip", "nonce", "expires", "mac"},
            "退役请求格式无效。")
    value = {k: v for k, v in raw.items() if k != "mac"}
    require(raw["format"] == 1 and re.fullmatch(r"[0-9a-f]{32}", raw["request"]) is not None and
            re.fullmatch(r"[0-9a-f]{64}", raw["nonce"]) is not None and
            re.fullmatch(r"[0-9a-f]{64}", raw["mac"]) is not None and
            hmac.compare_digest(raw["mac"], signed_management(value, key)) and
            datetime.fromisoformat(raw["expires"]) > datetime.now(timezone.utc), "退役请求认证失败或已过期。")
    return value


def agent_cri_empty(binary):
    env = {"PATH": "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
           "K3S_DATA_DIR": str(K3S_AGENT_HOME / "data")}
    base = [str(binary), "crictl", "--runtime-endpoint", "unix://" + K3S_SOCKET,
            "--image-endpoint", "unix://" + K3S_SOCKET]
    pods = json.loads(output([*base, "pods", "-o", "json"], env=env, timeout=15))
    containers = json.loads(output([*base, "ps", "-a", "-o", "json"], env=env, timeout=15))
    return pods.get("items") == [] and containers.get("containers") == []


def agent_service_details(*, retirement_fence=False):
    text = output(["systemctl", "show", K3S_AGENT_UNIT, "-p", "LoadState", "-p", "ActiveState",
                   "-p", "MainPID", "-p", "FragmentPath", "-p", "DropInPaths", "-p", "ControlGroup"])
    details = dict(line.split("=", 1) for line in text.splitlines() if "=" in line)
    require({"LoadState", "ActiveState", "MainPID", "FragmentPath", "DropInPaths", "ControlGroup"} <= details.keys(),
            "无法完整读取 agent 服务状态。")
    expected_dropin = (str(SYSTEMD_UNIT_DIR / (K3S_AGENT_UNIT + ".d") / "90-goldenhoop-retired.conf")
                       if retirement_fence else "")
    require(details["LoadState"] == "loaded" and
            details["FragmentPath"] == str(SYSTEMD_UNIT_DIR / K3S_AGENT_UNIT) and
            details["DropInPaths"] == expected_dropin,
            "agent 服务不是原专用单元或包含覆盖配置。")
    return details


def require_agent_executable(executable, launcher):
    if executable.samefile(launcher):
        return
    data = K3S_AGENT_HOME / "data/data"
    payload = (data / "current/bin/k3s-agent").resolve(strict=True)
    require(payload.parent.parent.parent == data and payload.parts[-2:] == ("bin", "k3s")
            and re.fullmatch(r"[0-9a-f]{64}", payload.parent.parent.name),
            "agent 程序不在专用安装的解包目录中。")
    protected(payload)
    require(executable.samefile(payload) and digest_file(executable) == K3S_PAYLOAD_SHA256,
            "运行中的 agent 程序与固定版本不符。")


def cri_socket_identity():
    path = Path(K3S_SOCKET)
    info = path.lstat()
    require(stat.S_ISSOCK(info.st_mode) and info.st_uid == 0 and info.st_nlink == 1
            and path.resolve(strict=True) == path, "无法确认专用 CRI 套接字身份。")
    return [info.st_dev, info.st_ino, info.st_ctime_ns]


def require_cri_stopped(previous):
    # An abrupt containerd exit may leave its socket inode behind. Never
    # unlink it, or accept a replacement or a still-bound endpoint.
    with open("/proc/net/unix", encoding="utf-8", errors="replace") as sockets:
        for row in sockets:
            fields = row.rstrip("\n").split(maxsplit=7)
            require(len(fields) < 8 or fields[7] != K3S_SOCKET, "CRI 套接字仍在使用。")
    try:
        current = cri_socket_identity()
    except FileNotFoundError:
        return
    require(current == previous, "停机期间 CRI 套接字已被替换。")
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as probe:
        probe.settimeout(2)
        require(probe.connect_ex(K3S_SOCKET) == errno.ECONNREFUSED and cri_socket_identity() == previous,
                "CRI 端点仍可连接或已变化。")


def agent_service_stopped(details, old_pid, old_group, old_socket=None):
    require(details["ActiveState"] == "inactive" and details["MainPID"] == "0" and
            not os.path.lexists(f"/proc/{old_pid}"), "未确认 agent 进程已停止。")
    require(old_group == "/system.slice/" + K3S_AGENT_UNIT,
            "原 agent cgroup 身份无效。")
    group = CGROUP_ROOT / old_group.lstrip("/")
    if group.exists():
        require(group.is_dir() and group.resolve() == group and (group / "cgroup.procs").is_file() and
                all(not p.read_text().strip() for p in group.rglob("cgroup.procs")),
                "原 agent cgroup 仍有进程。")
    require_cri_stopped(old_socket)


def install_agent_retirement_fence(challenge_digest):
    directory = SYSTEMD_UNIT_DIR / (K3S_AGENT_UNIT + ".d")
    if not os.path.lexists(directory):
        directory.mkdir(mode=0o755)
    protected(directory, directory=True)
    require({entry.name for entry in directory.iterdir()} <= {"90-goldenhoop-retired.conf"},
            "agent 服务有其他覆盖文件；不接管。")
    fence = K3S_AGENT_HOME / "retired.fence"
    keep(fence, (challenge_digest + "\n").encode("ascii"))
    keep(directory / "90-goldenhoop-retired.conf",
         ("[Unit]\nConditionPathExists=!" + str(fence) + "\n").encode(), 0o644)
    run(["systemctl", "daemon-reload"])
    agent_service_details(retirement_fence=True)


def retire_local_agent(challenge_path, output_path):
    require(os.geteuid() == 0, "本机 agent 退役需要 root。")
    require(os.path.lexists(K3S_AGENT_HOME), "未发现专用 agent 安装记录。")
    with lock("cluster-bootstrap.lock"):
        private_root(K3S_AGENT_HOME)
        owner_path, ready_path = K3S_AGENT_HOME / "owner.json", K3S_AGENT_HOME / "agent-ready.json"
        protected(owner_path)
        protected(ready_path)
        owner, ready = read(owner_path), read(ready_path)
        key = management_key(K3S_AGENT_HOME / "management-key")
        challenge_path = private_transfer_file(challenge_path)
        info = protected(challenge_path)
        require(info.st_mode & 0o777 == 0o600 and info.st_size <= 16384, "退役请求文件权限无效。")
        challenge = checked_retirement_challenge(read(challenge_path), key)
        require(all(challenge[k] == owner[k] for k in ("request", "cluster_uid", "node", "machine_id", "node_ip")) and
                Path("/etc/machine-id").read_text().strip() == owner["machine_id"], "退役请求不属于本机 agent。")
        output_path = private_transfer_file(output_path)
        require(not os.path.lexists(output_path), "退役回执输出已存在。")
        require(agent_unit_fingerprint() == ready["unit_sha256"], "agent 服务文件已变化。")
        binary = K3S_AGENT_HOME / "k3s"
        protected(binary)
        require(digest_file(binary) == K3S_SHA256, "agent 程序摘要不符。")
        checkpoint = K3S_AGENT_HOME / "retire-checkpoint.json"
        challenge_digest = hashlib.sha256(serial(challenge)).hexdigest()
        fence = K3S_AGENT_HOME / "retired.fence"
        has_fence = os.path.lexists(fence)
        if has_fence:
            keep(fence, (challenge_digest + "\n").encode("ascii"))
        state = agent_service_details(retirement_fence=has_fence)
        if state["ActiveState"] == "active":
            pid = int(state["MainPID"])
            require(pid > 0, "运行中的 agent 身份不符。")
            require_agent_executable(Path(f"/proc/{pid}/exe"), binary)
            require(agent_cri_empty(binary), "CRI 仍有沙箱或容器；不能停止 agent。")
            checkpoint_data = {"challenge_sha256": challenge_digest, "pid": pid, "group": state["ControlGroup"],
                               "cri_socket": cri_socket_identity()}
            keep(checkpoint, serial(checkpoint_data) + b"\n")
            install_agent_retirement_fence(challenge_digest)
            run(["systemctl", "stop", K3S_AGENT_UNIT], timeout=100)
        else:
            require(has_fence, "缺少已生效的持久退役栅栏。")
            protected(checkpoint)
            checkpoint_data = read(checkpoint)
            require(checkpoint_data.get("challenge_sha256") == challenge_digest, "缺少对应的停机前检查记录。")
        run(["systemctl", "disable", K3S_AGENT_UNIT], timeout=60)
        enabled = run(["systemctl", "is-enabled", K3S_AGENT_UNIT], check=False, timeout=15)
        require(enabled is not None and enabled.returncode != 0 and enabled.stdout.decode().strip() == "disabled",
                "未确认 agent 已禁用自动启动。")
        agent_service_stopped(agent_service_details(retirement_fence=True), checkpoint_data["pid"],
                              checkpoint_data["group"], checkpoint_data.get("cri_socket"))
        result = {"format": 1, "challenge": challenge, "state": "stopped"}
        receipt = {**result, "mac": signed_management(result, key)}
        fd = os.open(output_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
        with os.fdopen(fd, "wb") as file:
            file.write(serial(receipt) + b"\n")
            file.flush()
            os.fsync(file.fileno())


def retire_confirm(request, receipt_path):
    with lock("cluster-bootstrap.lock"):
        _binary, _config, kube, cluster_uid = managed_k3s_admin()
        journal, data, node = managed_agent(kube, cluster_uid, request)
        require(data.get("maintenance", {}).get("state") == "retire_pending" and
                node.get("spec", {}).get("unschedulable") is True and
                node["metadata"].get("annotations", {}).get("goldenhoop.io/maintenance-id") == request,
                "节点退役计划或封锁状态不符。")
        directory = join_token_directory()
        key = management_key(directory / (request + ".management-key"))
        original = directory / (request + ".retire.json")
        protected(original)
        original_challenge = checked_retirement_challenge(read(original), key)
        receipt_path = private_transfer_file(receipt_path)
        info = protected(receipt_path)
        require(info.st_mode & 0o777 == 0o600 and info.st_size <= 32768, "退役回执权限或大小无效。")
        receipt = read(receipt_path)
        require(set(receipt) == {"format", "challenge", "state", "mac"} and receipt["format"] == 1 and
                receipt["state"] == "stopped" and isinstance(receipt["mac"], str), "退役回执格式无效。")
        payload = {key_name: value for key_name, value in receipt.items() if key_name != "mac"}
        require(hmac.compare_digest(receipt["mac"], signed_management(payload, key)) and
                receipt["challenge"] == original_challenge and original_challenge["request"] == request and
                original_challenge["node_uid"] == data["node_uid"] and
                original_challenge["nonce"] == data["maintenance"]["nonce"], "退役回执身份或认证不符。")
        pods = kube.get("pods", "--all-namespaces", "--field-selector", "spec.nodeName=" + data["target"]["node"])["items"]
        require(not pods, "节点仍有 Pod；不删除节点。")
        data["maintenance"] = {"state": "retiring", "nonce": original_challenge["nonce"]}
        record(journal, data)
        options = {"apiVersion": "v1", "kind": "DeleteOptions", "preconditions": {"uid": data["node_uid"]}}
        kube.cmd("delete", "--raw", "/api/v1/nodes/" + data["target"]["node"], "-f", "-", data=serial(options))
        def original_absent():
            current = kube.get("node", data["target"]["node"], optional=True)
            if current is None:
                return True
            require(current.get("metadata", {}).get("uid") == data["node_uid"], "节点名称已被其他 UID 占用。")
            return False
        wait(original_absent, 60, "未确认原节点删除；保留退役中记录。")
        data.update(status="retired", maintenance={"state": "retired"})
        record(journal, data)


def agent_host_preflight(*, allow_missing_gvisor=False):
    require(os.geteuid() == 0 and os.uname().sysname == "Linux" and os.uname().machine == "x86_64",
            "加入需要 root 和 Linux x86-64。")
    require(Path("/proc/1/comm").read_text().strip() == "systemd" and Path("/run/systemd/system").is_dir(),
            "加入需要运行中的 systemd。")
    require(not os.path.lexists(K3S_HOME) and not os.path.lexists(K3S_AGENT_HOME) and
            unit(K3S_AGENT_UNIT)["LoadState"] == "not-found", "发现已有专用 K3s 安装或 agent 服务。")
    host = k3s_preflight()
    route, *_ = json.loads(output(["ip", "-j", "route", "get", "192.0.2.1"]))
    interface = route.get("dev", "")
    require(route.get("prefsrc") == host["address"] and
            re.fullmatch(r"[A-Za-z0-9_.-]{1,15}", interface), "无法确认目标私网接口。")
    host["interface"] = interface
    if os.path.lexists(GVISOR_DIR):
        verify_gvisor(GVISOR_DIR)
    else:
        require(allow_missing_gvisor, "请先准备本向导固定版本的 gVisor。")
    return host


def agent_cri_ready(binary):
    reply = run([str(binary), "crictl", "--runtime-endpoint", "unix://" + K3S_SOCKET,
                 "--image-endpoint", "unix://" + K3S_SOCKET, "info"], check=False, timeout=5,
                env={"PATH": "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
                     "K3S_DATA_DIR": str(K3S_AGENT_HOME / "data")})
    if reply is None or reply.returncode:
        return False
    try:
        info = json.loads(reply.stdout)
        return (info["config"]["containerd"]["runtimes"]["runsc-loopback"]["runtimeType"] ==
                "io.containerd.runsc.v1")
    except (ValueError, KeyError, TypeError):
        return False


def agent_unit_fingerprint():
    path = SYSTEMD_UNIT_DIR / K3S_AGENT_UNIT
    info = protected(path)
    require(info.st_mode & 0o777 == 0o644, "专用 agent 服务文件权限不符。")
    return digest_file(path)


def join_k3s_agent(bundle_path, binary_path, images_path, *, dependency_dir=None, allow_download=False):
    # Refuse foreign Kubernetes hosts before creating even our lock file.
    automatic = dependency_dir is not None or allow_download
    agent_host_preflight(allow_missing_gvisor=automatic)
    with lock("cluster-bootstrap.lock"):
        host = agent_host_preflight(allow_missing_gvisor=automatic)
        bundle_path, binary_path, images_path = map(Path, (bundle_path, binary_path, images_path))
        for path in (bundle_path, binary_path, images_path):
            require(path.is_absolute() and not path.is_symlink(), "加入文件和资产须为绝对路径上的普通文件。")
            protected(path)
        require(bundle_path.parent.resolve() == bundle_path.parent, "加入文件目录不能包含符号链接或别名。")
        for parent in bundle_path.parents:
            protected(parent, directory=True)
        private_root(bundle_path.parent)
        require(bundle_path.stat().st_mode & 0o777 == 0o600 and bundle_path.stat().st_size <= 16384,
                "加入文件须为 root:0600 且不超过 16 KiB。")
        bundle = read(bundle_path)
        require(set(bundle) == {"format", "release", "server", "cluster_uid", "request", "node", "machine_id",
                                "node_ip", "expires", "token", "management_key"} and bundle["format"] == 1 and
                bundle["release"] == K3S_RELEASE, "加入文件格式或 K3s 版本不符。")
        require(re.fullmatch(r"[0-9a-f]{32}", bundle["request"]) is not None and
                re.fullmatch(r"[0-9a-f]{32}", bundle["machine_id"]) is not None and
                re.fullmatch(r"[a-z0-9](?:[a-z0-9.-]{0,251}[a-z0-9])?", bundle["node"]) is not None and
                str(UUID(bundle["cluster_uid"])) == bundle["cluster_uid"] and
                re.fullmatch(r"[0-9a-f]{64}", bundle["management_key"]) is not None and
                re.fullmatch(r"K10[0-9a-f]{64}::[a-z0-9]{6}\.[a-z0-9]{16}", bundle["token"]) is not None,
                "加入文件身份或安全凭据无效。")
        server = urlsplit(bundle["server"])
        require(server.scheme == "https" and server.port == 6443 and not
                (server.username or server.password or server.path or server.query or server.fragment), "K3s 服务器地址无效。")
        server_ip = ipaddress.IPv4Address(server.hostname)
        networks = [ipaddress.IPv4Network(net) for net in ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16")]
        require(any(server_ip in net for net in networks) and bundle["node_ip"] == host["address"] and
                bundle["node"] == host["node"] and bundle["node_ip"] != str(server_ip) and
                bundle["machine_id"] == Path("/etc/machine-id").read_text().strip(), "目标主机身份或私网地址不符。")
        require(datetime.fromisoformat(bundle["expires"].replace("Z", "+00:00")) > datetime.now(timezone.utc),
                "加入凭据已过期。")
        require(digest_file(binary_path) == K3S_SHA256 and digest_file(images_path) == K3S_IMAGES_SHA256,
                "K3s 二进制或离线镜像摘要不符。")
        if not os.path.lexists(GVISOR_DIR):
            require(automatic, "请先准备本向导固定版本的 gVisor。")
            if dependency_dir is not None:
                dependency_dir = Path(dependency_dir)
                require(dependency_dir.is_absolute() and dependency_dir.resolve() == dependency_dir,
                        "离线依赖目录路径无效。")
                protected(dependency_dir, directory=True)
                archive = dependency_dir / "gvisor.tar.bz2"
                protected(archive)
                require(digest_file(archive, "sha512") == GVISOR_SHA512, "gVisor 离线摘要不符。")
            install_gvisor(dependency_dir)
        identity = {key: bundle[key] for key in ("format", "release", "server", "cluster_uid", "request",
                                                  "node", "machine_id", "node_ip")}
        owned_directory(K3S_AGENT_HOME, identity)
        data = K3S_AGENT_HOME / "data"
        conf, images = data / "agent/etc/containerd", data / "agent/images"
        for path in (conf, images):
            path.mkdir(parents=True, exist_ok=True)
            require(path.resolve() == path, "agent 数据目录包含符号链接。")
        binary, archive = K3S_AGENT_HOME / "k3s", images / "k3s-airgap-images-amd64.tar.zst"
        for source, target, digest, mode in ((binary_path, binary, K3S_SHA256, 0o700),
                                             (images_path, archive, K3S_IMAGES_SHA256, 0o600)):
            with source.open("rb") as src, target.open("xb") as dst:
                shutil.copyfileobj(src, dst, 1024 * 1024)
            target.chmod(mode)
            require(digest_file(target) == digest, "暂存的 K3s 资产摘要不符。")
        token_file = K3S_AGENT_HOME / "bootstrap-token"
        keep(token_file, (bundle["token"] + "\n").encode())
        keep(K3S_AGENT_HOME / "management-key", (bundle["management_key"] + "\n").encode())
        runsc = K3S_AGENT_HOME / "runsc.toml"
        keep(runsc, b'[runsc_config]\n  network = "none"\n  gvisor-marker-file = "true"\n')
        plugin = '[plugins."io.containerd.cri.v1.runtime".containerd.runtimes.runsc-loopback'
        template = ('{{ template "base" . }}\n' + plugin + ']\n  runtime_type = "io.containerd.runsc.v1"\n'
                    + plugin + '.options]\n  TypeUrl = "io.containerd.runsc.v1.options"\n'
                    + f'  ConfigPath = "{runsc}"\n')
        keep(conf / "config-v3.toml.tmpl", template.encode())
        config = K3S_AGENT_HOME / "config.json"
        keep(config, serial({"server": bundle["server"], "token-file": str(token_file), "data-dir": str(data),
                             "node-name": bundle["node"], "node-ip": bundle["node_ip"],
                             "flannel-iface": host["interface"],
                             **resize_args(server=False)}) + b"\n")
        require(datetime.fromisoformat(bundle["expires"].replace("Z", "+00:00")) > datetime.now(timezone.utc),
                "暂存完成后凭据已过期；未启动 agent。")
        systemd_start(K3S_AGENT_UNIT, [binary, "agent", "--data-dir", data, "--config", config],
                      path=GVISOR_DIR, delegate=True)
        wait(lambda: agent_cri_ready(binary), 180, "agent 的 CRI 尚未确认 runsc-loopback；请检查服务状态。")
        keep(K3S_AGENT_HOME / "agent-ready.json", serial({"unit_sha256": agent_unit_fingerprint()}) + b"\n")


def join_k3s_agent_online(bundle_path):
    agent_host_preflight(allow_missing_gvisor=True)
    with tempfile.TemporaryDirectory(prefix="gh-k3s-agent-", dir="/var/tmp") as temp:
        directory = Path(temp)
        binary, images = directory / "k3s", directory / "k3s-airgap-images-amd64.tar.zst"
        download(K3S_DOWNLOAD + binary.name, binary, K3S_SHA256)
        download(K3S_DOWNLOAD + images.name, images, K3S_IMAGES_SHA256)
        join_k3s_agent(bundle_path, binary, images, allow_download=True)


def bootstrap_k3s(spec, dependencies=None):
    require(k3s_preflight() == spec, "K3s 主机或网络计划已变化。")
    owned_directory(K3S_HOME, spec)
    if spec["release"] == RECOVERY_RELEASE:
        existing = K3S_HOME / "installation-kubeconfig.json"
        protected(existing)
        verify_gvisor(GVISOR_DIR)
        client = Kube(K3S_HOME / "kubectl", existing, "default")
        wait_for_k3s_node(client, spec["node"])
        require(client.get("node", spec["node"])["status"]["nodeInfo"]["kubeletVersion"] == RECOVERY_RELEASE,
                "原 K3s 安装的版本或私网 IP 不同。")
        return client, existing
    install_gvisor(dependencies)
    data = K3S_HOME / "data"
    agent = data / "agent"
    conf = agent / "etc" / "containerd"
    images = agent / "images"
    for path in (conf, images):
        path.mkdir(parents=True, exist_ok=True)
        require(path.resolve() == path, "K3s 数据位置包含符号链接。")
    binary = K3S_HOME / "k3s"
    archive = images / "k3s-airgap-images-amd64.tar.zst"
    with tempfile.TemporaryDirectory(dir=K3S_HOME, prefix=".download-") as temp:
        for dest, checksum, mode in ((binary, K3S_SHA256, 0o700), (archive, K3S_IMAGES_SHA256, 0o600)):
            if not os.path.lexists(dest):
                staged = Path(temp) / dest.name
                if dependencies:
                    shutil.copyfile(dependencies / dest.name, staged)
                    require(digest_file(staged) == checksum, f"{dest.name} 的离线版本摘要不符。")
                else:
                    download(K3S_DOWNLOAD + dest.name, staged, checksum)
                staged.chmod(mode)
                staged.rename(dest)
            protected(dest)
            require(digest_file(dest) == checksum, f"{dest.name} 与固定版本不符。")
    runsc = K3S_HOME / "runsc.toml"
    keep(runsc, b'[runsc_config]\n  network = "none"\n  gvisor-marker-file = "true"\n')
    plugin = '[plugins."io.containerd.cri.v1.runtime".containerd.runtimes.runsc-loopback'
    template = ('{{ template "base" . }}\n' + plugin + ']\n  runtime_type = "io.containerd.runsc.v1"\n'
                + plugin + '.options]\n  TypeUrl = "io.containerd.runsc.v1.options"\n'
                + f'  ConfigPath = "{runsc}"\n')
    keep(conf / "config-v3.toml.tmpl", template.encode())
    config, kubeconfig = K3S_HOME / "config.json", K3S_HOME / "admin.yaml"
    keep(config, serial({"data-dir": str(data), "bind-address": spec["address"],
                         "advertise-address": spec["address"], "tls-san": [spec["address"]],
                         "node-ip": spec["address"], "node-name": spec["node"],
                         "write-kubeconfig": str(kubeconfig), "write-kubeconfig-mode": "0600",
                         "cluster-cidr": POD_NETWORK, "service-cidr": SERVICE_NETWORK,
                         "flannel-backend": "host-gw", "secrets-encryption": True,
                         "disable": ["traefik", "servicelb", "metrics-server"],
                         **resize_args(server=True)}) + b"\n")
    systemd_start(K3S_UNIT, [binary, "server", "--data-dir", data, "--config", config], path=GVISOR_DIR, delegate=True)
    wait(kubeconfig.is_file, 120, "K3s 未生成 kubeconfig，请检查 goldenhoop-k3s.service。")
    protected(kubeconfig)
    cri_config = K3S_HOME / "crictl.yaml"
    keep(cri_config, f"runtime-endpoint: unix://{K3S_SOCKET}\nimage-endpoint: unix://{K3S_SOCKET}\n".encode())
    for name in ("kubectl", "ctr", "crictl"):
        keep(K3S_HOME / name,
             (f"#!/bin/sh\nexport K3S_DATA_DIR={data} CRI_CONFIG_FILE={cri_config}\n"
              f'exec {binary} {name} "$@"\n').encode(), 0o700)
    kube_bin = K3S_HOME / "kubectl"
    # The generated kubeconfig uses loopback even with an explicit server address.
    k = Kube(kube_bin, kubeconfig, "default")
    match = k.config(private=True)
    match["clusters"][0]["cluster"]["server"] = "https://" + spec["address"] + ":6443"
    install_config = K3S_HOME / "installation-kubeconfig.json"
    record(install_config, match)
    wait_for_k3s_node(Kube(kube_bin, install_config, "default", request_timeout=4), spec["node"])
    return Kube(kube_bin, install_config, "default"), install_config


def service_credentials(kube, state, owner, namespace, account):
    name = account + "-bootstrap-token"
    require(len(name) <= 253, "服务账号名称超出长度。")
    account_resource = kube.get("serviceaccount", account, "-n", namespace)
    # These host services are not pods and cannot receive projected credentials.
    # A dedicated Secret gives each role a stable, separately revocable identity.
    secret_resource = resource("v1", "Secret", name, owner, namespace,
                               type="kubernetes.io/service-account-token")
    secret_resource["metadata"]["annotations"]["kubernetes.io/service-account.name"] = account
    original = create(kube, secret_resource)

    def token_document():
        now = kube.get("secret", name, "-n", namespace)
        meta = now["metadata"]
        require(meta["uid"] == original["metadata"]["uid"] and
                meta.get("annotations", {}).get(OWNER) == owner, "服务凭据归属已变化。")
        return now if {"token", "ca.crt"} <= now.get("data", {}).keys() else None

    actual = wait(token_document, 30, f"{account} 的专用凭据尚未签发。")
    require(actual["metadata"]["annotations"]["kubernetes.io/service-account.uid"] ==
            account_resource["metadata"]["uid"], "服务凭据与账号 UID 不符。")
    server = kube.identity()["server"]
    original_config = kube.config(private=True)["clusters"][0]["cluster"]
    ca = original_config.get("certificate-authority-data") or actual["data"]["ca.crt"]
    name = namespace + "-" + account
    p = state / (name + ".kubeconfig")
    config = {"apiVersion": "v1", "kind": "Config", "current-context": "goldenhoop",
              "clusters": [{"name": "scoped", "cluster": {"server": server, "certificate-authority-data": ca}}],
              "contexts": [{"name": "goldenhoop", "context": {"cluster": "scoped", "user": "scoped"}}],
              "users": [{"name": "scoped", "user": {"token": base64.b64decode(actual["data"]["token"]).decode()}}]}
    keep(p, serial(config) + b"\n")
    scoped = Kube(kube.base[0], p, "goldenhoop")
    user = json.loads(scoped.cmd("auth", "whoami", "-o", "json"))["status"]["userInfo"]
    require(user["username"] == f"system:serviceaccount:{namespace}:{account}" and
            "system:masters" not in user.get("groups", []), "运行身份不属于本次安装的服务账号。")
    return p


def install_node_observer(kube, state, owner, namespace, installation, node):
    """Issue a separate, read-only node identity for the managed API."""
    folder = state / "node-observer"
    private_root(folder)
    name = "goldenhoop-observer-" + UUID(installation).hex
    api = "rbac.authorization.k8s.io"
    create(kube, resource("v1", "ServiceAccount", name, owner, namespace,
                          automountServiceAccountToken=False))
    rules = [{"apiGroups": [""], "resources": ["nodes"], "verbs": ["list"]}]
    role = create(kube, resource(api+"/v1", "ClusterRole", name, owner, rules=rules))
    require(not role.get("aggregationRule") and role["rules"] == rules,
            "The node observer must only list Nodes")
    subjects = [{"kind":"ServiceAccount", "name":name, "namespace":namespace}]
    create(kube, resource(api+"/v1", "ClusterRoleBinding", name, owner,
                          roleRef={"kind":"ClusterRole", "name":name, "apiGroup":api}, subjects=subjects))
    credentials = service_credentials(kube, folder, owner, namespace, name)
    identity = read(credentials)
    scoped = Kube(kube.base[0], credentials, "goldenhoop")
    # This is the observer's identity, never the cluster-admin kubeconfig.
    scoped.cmd("get", "--raw", "/api/v1/nodes?limit=1")
    # Only the managed K3s API runs directly on this node. Never attribute
    # control host metrics to a remote cluster or a replacement with the same name.
    here = kube.get("node", node["name"])
    require(here["metadata"]["uid"] == node["uid"] and
            here["status"]["nodeInfo"]["bootID"] == Path("/proc/sys/kernel/random/boot_id").read_text().strip(),
            "Cannot verify local K3s node for monitoring")
    keep(folder/"local-node-uid", (str(UUID(node["uid"]))+"\n").encode())
    # Only count routes actually installed for this RuntimeClass and this Node UID.
    scope = read(state/"scope.json")
    runtime = scope["gvisorLoopback"]["runtimeClass"]
    runtime_class = kube.get("runtimeclass", runtime)
    require(runtime_class["metadata"]["uid"] == scope["runtimeClasses"][runtime],
            "RuntimeClass identity changed before publishing node routes")
    selector = runtime_class["scheduling"]["nodeSelector"]
    require(selector.get("kubernetes.io/hostname") == here["metadata"]["labels"]["kubernetes.io/hostname"],
            "Command route does not match RuntimeClass scheduling")
    keep(folder/"command-routes.json", serial({node["name"]: {"uid": node["uid"], "selector": selector}}) + b"\n")
    cluster = identity["clusters"][0]["cluster"]
    keep(folder/"ca.crt", base64.b64decode(cluster["certificate-authority-data"], validate=True))
    keep(folder/"token", (identity["users"][0]["user"]["token"]+"\n").encode())
    return {"nodeObserverDir":str(folder), "clusterUid":str(UUID(kube.identity()["cluster_uid"]))}


def stage_assets(source, dest):
    if not dest.exists():
        with tempfile.TemporaryDirectory(dir=dest.parent, prefix=".bundle-") as temp:
            staging = Path(temp) / "bundle"
            shutil.copytree(source, staging, symlinks=True)
            require(not any(p.is_symlink() for p in staging.rglob("*")), "发行包包含不可接受的符号链接。")
            stage_sums = subprocess.run(["sha256sum", "--strict", "--check", "SHA256SUMS"],
                                        cwd=staging, capture_output=True, timeout=60)
            require(stage_sums.returncode == 0, "发行包内文件与清单不符。")
            staging.rename(dest)
    protected(dest, directory=True)
    require((source / "SHA256SUMS").read_bytes() == (dest / "SHA256SUMS").read_bytes(),
            "已安装的归档与本次归档版本不符。")
    result = subprocess.run(["sha256sum", "--strict", "--check", "SHA256SUMS"],
                            cwd=dest, capture_output=True, timeout=60)
    require(result.returncode == 0, "原发行包文件被修改，保留实例。")


def install_type(path):
    global rules, services
    identifier = "goldenhoop_packaged_cluster"
    spec = importlib.util.spec_from_file_location(identifier, path)
    rules = importlib.util.module_from_spec(spec)
    sys.modules[identifier] = rules
    spec.loader.exec_module(rules)
    services = rules.service_helper()


def initialize_metadata(binary, spec, token):
    metadata = Path(spec["metadataUrlFile"]).read_text().strip()
    services.database(rules, metadata)
    if services.sql(rules, metadata, "SELECT to_regclass('goldenhoop_control.metadata') IS NOT NULL") == "t":
        return rules.uid(services.sql(rules, metadata,
                                     "SELECT installation_id::text FROM goldenhoop_control.metadata WHERE singleton"))
    with tempfile.TemporaryFile() as log:
        env = {k: v for k, v in os.environ.items() if not k.startswith("GOLDENHOOP_")}
        child = subprocess.Popen([str(binary), "--postgres-url-file", spec["metadataUrlFile"], "api",
                                  "--bind", "127.0.0.1:0", "--token-file", str(token)],
                                 stdout=log, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL, env=env)
        try:
            def observed():
                require(child.poll() is None, "API 未能初始化专用 PostgreSQL 元数据。")
                log.seek(0)
                return any(line.startswith(b"{") and json.loads(line).get("event") == "api_started"
                           for line in log.read(65536).splitlines() if line.endswith(b"}"))
            wait(observed, 35, "API 初始化 PostgreSQL 元数据超时。")
        finally:
            if child.poll() is None:
                child.send_signal(signal.SIGINT)
            try:
                child.wait(timeout=20)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait(timeout=5)
    return rules.uid(services.sql(rules, metadata,
                                 "SELECT installation_id::text FROM goldenhoop_control.metadata WHERE singleton"))


def apply_scope(kube, config, bundle, state, namespace, scope, *, role="scope", service=None):
    folder = state / role
    scope_path = state / "scope.json"
    wizard = rules.Wizard("gvisor", config, kube.context, namespace, bundle / "bin/goldenhoop-kube-operator",
                          role=role, service_files=service)
    if (folder / "receipt.json").is_file():
        require(protected(folder, directory=True).st_mode & 0o077 == 0, "原计划目录的权限不符。")
        saved = read(folder / "plan.json")
        manifest = read(folder / "manifest.json")
        details = read(folder / "receipt.json")
        require(saved["scope_sha256"] == rules.digest(scope) and rules.digest(saved) == details["plan_sha256"] and
                saved["manifest_sha256"] == rules.digest(manifest) and
                wizard.identity()["namespace_uid"] == saved["namespace_uid"], "已安装的授权范围变化。")
        found = wizard.read_back(manifest)
        require(len(found) == len(manifest["items"]) and all(
            (obj := found.get(rules.key(item))) and rules.includes(obj, item) and not obj["metadata"].get("deletionTimestamp")
            and details["objects"][rules.key(item)] == obj["metadata"]["uid"]
            for item in manifest["items"]), "集群中原授权对象被替换，保留已安装服务。")
        return folder
    if folder.exists():
        # Keep unfinished plans as evidence. Replanning reads back only owned
        # scope objects and completes missing work without issuing a new ID.
        folder.rename(state / (role + "-pending-" + uuid4().hex[:8]))
    private_root(folder)
    plan, manifest = wizard.plan(scope_path)
    for name, value in (("plan.json", plan), ("scope.json", scope), ("manifest.json", manifest)):
        record(folder / name, value)
    wizard.apply(rules.digest(plan), scope_path, folder)
    return folder


def create_crd(kube, binary):
    declared = json.loads(output([str(binary), "crd"]))
    name = "podallocations.goldenhoop.io"
    require(declared["metadata"]["name"] == name, "归档中的 CRD 名称不同。")
    live = kube.get("crd", name, optional=True)
    if live is None:
        kube.cmd("create", "-f", "-", data=serial(declared))
    else:
        spec = declared["spec"]
        require(all(live["spec"].get(k) == spec[k] for k in ("group", "scope")) and
                all(any(x["name"] == want["name"] and x.get("served") for x in live["spec"]["versions"])
                    for want in spec["versions"] if want["served"]), "现有 CRD 不兼容，保留集群配置。")
    kube.cmd("wait", "crd/" + name, "--for=condition=Established", "--timeout=60s", timeout=85)


def create_certs(state):
    ca, ca_key = state / "ca.pem", state / "ca-key.pem"
    if not ca.is_file():
        if not ca_key.exists():
            atomic(ca_key, run(["openssl", "genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:3072"]).stdout)
        protected(ca_key)
        atomic(ca, run(["openssl", "req", "-new", "-x509", "-key", str(ca_key), "-days", "1825",
                        "-subj", "/CN=GoldenHoop installer CA"]).stdout)
    protected(ca)
    protected(ca_key)
    for item, eku in (("node", "serverAuth"), ("controller", "clientAuth")):
        cert, key = state / f"{item}.pem", state / f"{item}-key.pem"
        if not cert.is_file():
            with tempfile.TemporaryDirectory(dir=state, prefix=".tls-") as temp:
                tmp = Path(temp)
                ext = tmp / "extensions"
                ext.write_text(f"extendedKeyUsage={eku}\nsubjectAltName=DNS:goldenhoop-{item}.local\n")
                if not key.exists():
                    atomic(key, run(["openssl", "genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048"]).stdout)
                protected(key)
                run(["openssl", "req", "-new", "-key", str(key), "-subj", f"/CN=goldenhoop-{item}.local",
                     "-out", str(tmp / "csr")])
                run(["openssl", "x509", "-req", "-in", str(tmp / "csr"), "-CA", str(ca), "-CAkey",
                     str(ca_key), "-set_serial", "0x" + uuid4().hex, "-days", "365", "-sha256",
                     "-extfile", str(ext), "-out", str(tmp / "cert")])
                keep(cert, (tmp / "cert").read_bytes())
        protected(cert)
        protected(key)
        run(["openssl", "verify", "-check_ss_sig", "-CAfile", str(ca), str(cert)])
        require(run(["openssl", "pkey", "-in", str(key), "-pubout"]).stdout ==
                run(["openssl", "x509", "-in", str(cert), "-noout", "-pubkey"]).stdout, "节点服务证书与密钥不匹配。")
    return ca


def cert_sha(path):
    return hashlib.sha256(run(["openssl", "x509", "-in", str(path), "-outform", "DER"]).stdout).hexdigest()


def verify_ready(service, bind, token, instance):
    pid = int(unit(service)["MainPID"])
    f = Path(f"/proc/{pid}/task/{pid}/children")
    if not pid or not f.is_file():
        return False
    try:
        for child in map(int, f.read_text().split()):
            health = services.fetch(bind, token, "/healthz", child)
            if health and health.get("installation_id") == instance and health.get("worker_ready") is True:
                profiles = services.fetch(bind, token, "/v1/profiles", child)
                expected = {"kubernetes-gvisor"}
                if health.get("shared_control") is True:
                    expected.add("local-firecracker")
                return (isinstance(profiles, list) and len(profiles) == len(expected)
                        and {p["id"] for p in profiles if p["availability"] == "available"} == expected)
    except (OSError, ValueError):
        return False
    return False


def smoke(bundle, kube, runtime, namespace, receipt, unit_name, port, token, *, pod_pid_limit):
    cli = [bundle / "bin/goldenhoop", "--endpoint", receipt["endpoint"]]
    env = {k: v for k, v in os.environ.items() if not k.startswith("GOLDENHOOP_")}
    env["GOLDENHOOP_API_TOKEN"] = token

    def api(*args):
        require(verify_ready(unit_name, ("127.0.0.1", port), token, receipt["installation_id"]),
                "安装验证期间 API 或 worker 已改变。")
        return run([*cli, *args], env=env, timeout=90).stdout

    key = str(uuid4())
    created = json.loads(api("create", "--profile", "kubernetes-gvisor", "--image", receipt["agent"], "--ttl", "240",
                             "--cpu-millis", "250", "--memory-bytes", str(384 * 1024**2), "--pids", str(pod_pid_limit),
                             "--idempotency-key", key))
    sandbox = rules.uid(created["sandbox"]["id"])
    selector = "goldenhoop.io/sandbox=" + sandbox
    print(f"验证沙箱 {sandbox} 的真实运行时、读写、执行和回收。", flush=True)
    try:
        pods = kube.get("pods", "-n", namespace, "-l", selector)["items"]
        require(len(pods) == 1, "未确认本次沙箱的 Pod。")
        pod = pods[0]
        pod_uid = rules.uid(pod["metadata"]["uid"])
        require(pod["spec"]["runtimeClassName"] == receipt["runtime_class"] and
                kube.get("runtimeclass", receipt["runtime_class"])["handler"] == "runsc-loopback" and
                any(x.get("state", {}).get("terminated", {}).get("exitCode") == 0
                    for x in pod["status"].get("initContainerStatuses", [])), "未确认 runsc-loopback 的 Pod 和 guard。")
        pods = json.loads(output([*runtime.cri, "pods", "--namespace", namespace, "-o", "json"]))["items"]
        native = [p["id"] for p in pods if p["metadata"]["uid"] == pod_uid]
        require(len(native) == 1 and re.fullmatch("[0-9a-f]{64}", native[0]), "CRI 没有本次沙箱的唯一记录。")
        observed = json.loads(output([*runtime.cri, "inspectp", native[0]]))
        require(observed["status"]["state"] == "SANDBOX_READY" and
                observed["info"]["runtimeType"] == "io.containerd.runsc.v1", "CRI 未确认实际使用的 gVisor 运行时。")
        api("exec", sandbox, "--", "/bin/sh", "-ec",
            """test -r /proc/gvisor/kernel_is_gvisor
test "$(awk 'NR>2 {print $1}' /proc/net/dev)" = 'lo:'""")
        policy = kube.get("networkpolicy", "goldenhoop-default-deny", "-n", namespace)["spec"]
        require(policy["podSelector"] == {} and set(policy["policyTypes"]) == {"Ingress", "Egress"}
                and not policy.get("ingress") and not policy.get("egress"), "未确认目标命名空间的默认拒绝策略。")
        with tempfile.TemporaryDirectory(dir=ROOT, prefix=".probe-") as temp:
            src, dst = Path(temp) / "original", Path(temp) / "received"
            data = secrets.token_hex(16).encode()
            src.write_bytes(data)
            api("file-put", sandbox, str(src), "install-proof")
            require(api("exec", sandbox, "--", "/bin/cat", "/workspace/install-proof") == data,
                    "真实命令未读回写入的数据。")
            api("file-get", sandbox, "install-proof", str(dst))
            require(dst.read_bytes() == data, "下载的文件不匹配。")
    finally:
        api("delete", sandbox)
    ended = json.loads(api("get", sandbox))
    require(ended["id"] == sandbox and ended["state"] == "terminated" and ended["cleanup"] == "complete" and
            not kube.get("pods", "-n", namespace, "-l", selector)["items"], "未确认沙箱和 Pod 已回收。")
    # Kubelet can stop a Pod before its periodic GC removes the CRI record.
    cri_states = ["SANDBOX_READY"]

    def collected():
        native = json.loads(output([*runtime.cri, "pods", "--namespace", namespace, "-o", "json"], timeout=5))["items"]
        states = {p["state"] for p in native if p["metadata"]["uid"] == pod_uid}
        require(states <= {"SANDBOX_READY", "SANDBOX_NOTREADY"}, "CRI 返回了未知的沙箱状态。")
        observed = ",".join(sorted(states)) if states else "absent"
        if cri_states[-1] != observed:
            cri_states.append(observed)
        return not states

    wait(collected, 125, "等待 kubelet 回收原沙箱的 CRI 记录超时。")
    return {"sandbox": sandbox, "pod_uid": pod_uid, "guest_marker": True, "loopback_only": True,
            "cri_runtime": "io.containerd.runsc.v1", "pod_pid_limit": pod_pid_limit,
            "cri_states": cri_states, "cleanup": "complete"}


def install_desktop_manager(plan, state, assets, installation, image):
    """Use the committed PostgreSQL identity for the node. Never create a desktop database."""
    prepare_desktop_node()
    source = assets / "desktop" / "goldenhoop-desktop"
    placement = ROOT / "desktop-scheduler" / "placement.json"
    result = run(["bash", source / "install.sh", "--kubernetes-placement", placement,
                  "--control-installation", installation], timeout=1200)
    node = json.loads(result.stdout)
    require(node["mode"] == "kubernetes-node" and node["installation_id"] == installation
            and node["version"] == plan["version"], "KVM node identity or bundle version changed")
    vm = read(installed_private_file(node["firecrackerConfig"]))
    settings = state / "control.json"
    keep(settings, serial({"installation":installation, "public_ip":plan["host"]["address"],
                           "images":{"kubernetes-gvisor":image,"local-firecracker":vm["image"]},
                           "catalog":plan.get("environments",{}),
                           "desktop_environments":plan.get("desktop_environments",[])}) + b"\n")
    return {"controlConfig":str(settings), **{k:node[k] for k in
            ("desktopPlacement","desktopAssets","firecrackerConfig")}}


def install_service(kube, config, plan, state, source, assets, owner, dependencies):
    bundle = state / "bundle"
    stage_assets(source, bundle)
    install_type(bundle / "bin/goldenhoop-cluster.py")
    daemon = bundle / "bin/goldenhoopd"
    operator = bundle / "bin/goldenhoop-kube-operator"
    runtime = Runtime(plan["mode"], plan["cri_socket"])
    runtime.check()
    agent, guard = use_images(runtime, bundle, assets)
    if plan.get("environments"):
        runtime.import_environments(assets / "environments.tar", plan["environments"])
    c = sys.modules[__name__]
    recovery.checkpoint(c, state, 3)
    n = plan["namespace"]
    ns = resource("v1", "Namespace", n, owner)
    ns["metadata"]["labels"] = {"pod-security.kubernetes.io/enforce": "baseline"}
    ns_uid = create(kube, ns)["metadata"]["uid"]
    node = node_details(kube, plan["node"])
    if plan["mode"] == "k3s":
        require(node["pod_pid_limit"] == PID_LIMIT, "K3s kubelet 的实际 Pod PID 限制与配置不符。")
    else:
        require(plan["node_receipt"] == node, "已有集群的节点或 PID 设置发生变化。")
    name = "goldenhoop-" + owner
    schedule = plan.get("runtime_scheduling", {})
    selector = {**schedule.get("nodeSelector", {}), "kubernetes.io/hostname": node["hostname"]}
    rt = resource("node.k8s.io/v1", "RuntimeClass", name, owner, handler="runsc-loopback",
                  scheduling={**schedule, "nodeSelector": selector})
    if plan.get("runtime_overhead") is not None:
        rt["overhead"] = plan["runtime_overhead"]
    cls_uid = create(kube, rt)["metadata"]["uid"]
    recovery.checkpoint(c, state, 4)
    create_crd(kube, operator)
    after = [K3S_UNIT] if plan["mode"] == "k3s" else []
    if not plan["external_storage"]:
        recovery.checkpoint(c, state, 5)
        for filename, image in storage.PINNED.items():
            path = dependencies / filename if dependencies else assets / storage.IMAGES[filename]
            runtime.import_storage(path, image)
    network = {**plan, "hostname": node["hostname"], "after": after}
    spec = storage.private_config(c, plan["external_storage"]) if plan["external_storage"] else (
        storage.pods(c, kube, network, state, owner))
    recovery.checkpoint(c, state, 8)
    storage.journal(c, spec, bundle / "sql/allocation-journal-v1.sql")
    token = state / "api-token"
    bearer = storage.secret(token)
    instance = initialize_metadata(daemon, spec, token)
    scope = {"namespace": n, "namespaceUid": ns_uid, "installationId": instance, "runtimeClasses": {name: cls_uid},
             "gvisorLoopback": {"runtimeClass": name, "guardImage": guard}, "agentImage": agent}
    if plan.get("environments"):
        scope["environments"] = plan["environments"]
    keep(state / "scope.json", serial(scope) + b"\n")
    apply_scope(kube, config, bundle, state, n, scope)
    short = instance.replace("-", "")
    creds = {role: service_credentials(kube, state, owner, n, f"goldenhoop-{role}-{short}")
             for role in ("node-reader", "reservations", "control")}
    ca = create_certs(state)
    node_config = {"node": node["name"], "address": "127.0.0.1:" + str(plan["ports"]["node"]),
                   "tlsName": "goldenhoop-node.local", "certificateSha256": cert_sha(state / "node.pem")}
    routes = state / "routes.json"
    keep(routes, serial([node_config]) + b"\n")
    recovery.checkpoint(c, state, 9)
    nodeservice = name + "-node.service"
    opsservice = name + "-operator.service"
    node_args = [bundle / "bin/goldenhoop-kube-node-route", "--scope", state / "scope.json", "--kubeconfig",
                 creds["node-reader"], "serve", "--node", node["name"], "--listen", node_config["address"],
                 "--cri-socket", plan["cri_socket"], "--controller-ca", ca, "--controller-certificate-sha256",
                 cert_sha(state / "controller.pem"), "--certificate", state / "node.pem", "--key", state / "node-key.pem"]
    systemd_start(nodeservice, node_args, after=after)
    op_routes = state / "operator-routes.json"
    keep(op_routes, serial({"routes": [node_config], "nodeCa": str(ca), "certificate": str(state / "controller.pem"),
                            "key": str(state / "controller-key.pem")}) + b"\n")
    systemd_start(opsservice, [operator, "run", "--scope", state / "scope.json", "--kubeconfig",
                               creds["reservations"], "--exit-routes", op_routes], after=after + [nodeservice])
    worker = state / "worker.json"
    keep(worker, serial({"scope": str(state / "scope.json"), "isolation": "gvisor",
                         "writerKubeconfig": str(creds["control"]), "readerKubeconfig": str(creds["node-reader"]),
                         "journalUrlFile": spec["journalUrlFile"], "routes": str(routes), "nodeCa": str(ca),
                         "certificate": str(state / "controller.pem"), "key": str(state / "controller-key.pem"),
                         "podPidLimit": node["pod_pid_limit"]}) + b"\n")
    service = state / "service.json"
    port = plan["ports"]["api"]
    private = {k: v for k, v in spec.items() if k != "journalUrlFile"}
    if plan.get("shared_control"):
        private.update(install_desktop_manager(plan, state, assets, instance, agent))
        # First install only. Recovery must never replace the key protecting
        # previously written service connections with an unrelated new one.
        key = state / "service-connections.key"
        if not os.path.lexists(key):
            require(not service.exists(), "Service credential key missing from the existing installation")
            run([daemon, "vault-init", key])
        require(installed_private_file(key).stat().st_size == 32, "Invalid service credential key")
        private["credentialKeyFile"] = str(key)
    if plan["mode"] == "k3s" and (not service.exists() or "nodeObserverDir" in read(service)):
        private.update(install_node_observer(kube, state, owner, n, instance, node))
    keep(service, serial({**private, "bind": f"127.0.0.1:{port}", "tokenFile": str(token),
                          "workerConfig": str(worker)}) + b"\n")
    # Ensure the node is answering with the actual controller certificate before
    # the reviewed API/worker plan verifies the route independently.
    def node_ready():
        try:
            return services.node_routes(rules, read(worker), scope) == 1
        except (OSError, rules.Refused):
            return False

    wait(node_ready, 25, "节点的私有 mTLS 路由尚未就绪。")
    recovery.checkpoint(c, state, 10)
    folder = apply_scope(kube, config, bundle, state, n, scope, role="service", service=service)
    unit_name = name + "-service.service"
    unit_after = after + [nodeservice, opsservice]
    if plan.get("shared_control"):
        unit_after.append(f"goldenhoop-firecracker@{instance}.service")
    if not plan["external_storage"]:
        unit_after += [name + "-postgres.service", name + "-s3.service"]
    systemd_start(unit_name, [sys.executable, "-IB", bundle / "bin/goldenhoop-cluster.py", "--serve-from", folder,
                              "--service-files", service], after=unit_after, path=Path(kube.base[0]).parent)
    wait(lambda: verify_ready(unit_name, ("127.0.0.1", port), bearer, instance),
         950 if plan.get("shared_control") else 470, "未读到当前 API/worker 的已验证 gVisor profile；请查看本安装的 systemd 单元。")
    receipt = {"installation_id": instance, "cluster": kube.identity(), "namespace_uid": ns_uid, "mode": plan["mode"],
               "runtime_class": name, "runtime_handler": "runsc-loopback", "node": node["name"],
               "agent": agent, "guard": guard, "endpoint": f"http://127.0.0.1:{port}", "token_file": str(token),
               "service": unit_name, "worker_ready": True}
    if plan.get("shared_control"):
        receipt["control_plane"] = "shared"
        receipt["desktop_environments"]=plan.get("desktop_environments",[])
    if plan.get("environments"):
        receipt["environments"] = plan["environments"]
    recovery.checkpoint(c, state, 11)
    receipt["public_workload_probe"] = smoke(bundle, kube, runtime, n, receipt, unit_name, port, bearer,
                                             pod_pid_limit=node["pod_pid_limit"])
    record(state / "installed.json", receipt)
    (state / "progress.json").unlink(missing_ok=True)
    (state / "withdrawn.json").unlink(missing_ok=True)
    print(f"已验证真实 gVisor 沙箱的读写、执行与回收。API {receipt['endpoint']}；凭据文件：{token}")


def existing_plan(args):
    require(args.kubeconfig and args.context and args.node and args.runtime_class, "请选择已有集群、节点和 RuntimeClass。")
    config = Path(args.kubeconfig).resolve(strict=True)
    protected(config)
    executable = shutil.which("kubectl")
    require(executable, "已有集群需要 kubectl。")
    kube = Kube(executable, config, args.context)
    flattened = kube.config(private=True)
    require(not any("exec" in x.get("user", {}) or "auth-provider" in x.get("user", {}) for x in flattened["users"]),
            "一键路径需要静态、证书校验的 kubeconfig。其他凭据提供方可走单角色路径。")
    identity = kube.identity()
    node = node_details(kube, args.node)
    cls = kube.get("runtimeclass", args.runtime_class)
    meta = cls["metadata"]
    require(cls["handler"] == "runsc-loopback" and not meta.get("deletionTimestamp"),
            "请选择已准备的 runsc-loopback RuntimeClass。")
    schedule = cls.get("scheduling") or {}
    labels = kube.get("node", args.node)["metadata"]["labels"]
    require(all(labels.get(k) == v for k, v in schedule.get("nodeSelector", {}).items()),
            "目标节点不在所选 RuntimeClass 的调度范围。")
    Runtime("existing", args.cri_socket).check()
    return {"kubeconfig": str(config), "kubeconfig_sha256": digest_file(config), "context": args.context,
            "kubectl": executable, "identity": identity, "node_receipt": node, "runtime_class_uid": meta["uid"],
            "runtime_class": args.runtime_class, "runtime_scheduling": schedule, "runtime_overhead": cls.get("overhead")}


def state_path(info):
    if info["mode"] == "k3s":
        cluster = "k3s:" + info["host"]["address"]
    else:
        cluster = info["identity"]["cluster_uid"]
    key = cluster + ":" + info["namespace"]
    return ROOT / ("cluster-" + hashlib.sha256(key.encode()).hexdigest()[:20])


def prepare_downloads(assets):
    retained = os.path.lexists(K3S_HOME / "owner.json") and k3s_preflight()["release"] == RECOVERY_RELEASE
    # Resolve all upstream downloads before apt, service activation or cluster writes.
    for name, installed, url, digest, algorithm in (
        ("gvisor.tar.bz2", GVISOR_DIR, GVISOR_URL, GVISOR_SHA512, "sha512"),
        ("k3s", K3S_HOME / "k3s", K3S_DOWNLOAD + "k3s", K3S_SHA256, "sha256"),
        ("k3s-airgap-images-amd64.tar.zst", K3S_HOME / "data/agent/images/k3s-airgap-images-amd64.tar.zst",
         K3S_DOWNLOAD + "k3s-airgap-images-amd64.tar.zst", K3S_IMAGES_SHA256, "sha256"),
    ):
        if os.path.lexists(installed):
            if installed == GVISOR_DIR:
                verify_gvisor(installed)
            else:
                protected(installed)
                if retained:
                    digest = RECOVERY_BINARY if name == "k3s" else RECOVERY_IMAGES
                require(digest_file(installed, algorithm) == digest, f"本机 {name} 与固定版本不同。")
            continue
        try:
            download(url, assets / name, digest, algorithm)
        except Refused as error:
            raise Refused(f"无法下载或校验 {name}。{error}") from error


def read_plan(args):
    recovery.preflight()
    require(Path("/proc/1/comm").read_text().strip() == "systemd" and Path("/run/systemd/system").is_dir(),
            "完整集群部署需要运行中的 systemd。")
    require(re.fullmatch(r"[a-z][a-z0-9-]{1,41}[a-z0-9]", args.namespace) and args.namespace not in (
        "default", "kube-system", "kube-public", "kube-node-lease"), "请选择长度 3–43 的独占命名空间。")
    packages = [package for program, package in (("openssl", "openssl"), ("psql", "postgresql-client"))
                if not shutil.which(program)]
    require(not packages or tested_ubuntu(), "请先安装系统依赖：" + " ".join(packages))
    if args.dependency_dir:
        offline_apt(args.dependency_dir, packages, args.version, "k3s", check_only=True)
    if args.mode == "k3s":
        require(not args.external_storage and not args.kubeconfig, "新建 K3s 路径使用专用本机存储及 kubeconfig。")
        host = k3s_preflight()
        require(re.fullmatch(r"[a-z0-9][a-z0-9.-]{0,62}", host["node"]), "此 Linux 主机名不能用作 K3s Node。")
        target = {"host": host, "node": host["node"], "cri_socket": K3S_SOCKET, "storage_class": "local-path"}
    else:
        target = existing_plan(args)
        target.update(node=args.node, cri_socket=args.cri_socket, storage_class=args.storage_class)
        kube = Kube(target["kubectl"], target["kubeconfig"], target["context"])
        if not args.external_storage:
            kube.get("storageclass", args.storage_class)
    external = str(installed_private_file(args.external_storage)) if args.external_storage else None
    if external:
        values = storage.private_config(sys.modules[__name__], external)
        require(values["metadataUrlFile"] != values["journalUrlFile"], "请分别选择元数据库和分配数据库。")
        evidence = {k: digest_file(Path(v)) if k.endswith("File") else v for k, v in values.items()}
        target["external_setup"] = hashlib.sha256(serial(evidence)).hexdigest()
    if getattr(args, "shared_control", False):
        require(args.mode == "k3s" and Path("/dev/kvm").is_char_device(),
                "Shared control requires a dedicated Kubernetes KVM node")
        receipt = Path("/etc/goldenhoop-desktop/install.json")
        if os.path.lexists(receipt):
            require(read(installed_private_file(receipt)).get("control_installation"),
                    "Existing standalone desktop must be drained and migrated separately")
        target["shared_control"] = True
    if getattr(args, "environment_catalog", None):
        catalog = read(installed_private_file(args.environment_catalog))
        allowed = {"python", "nodejs", "rust", "browser", "office", "ai-coding", "data-analysis", "vscode"}
        require(type(catalog) is dict and catalog and set(catalog) <= allowed and
                all(isinstance(ref,str) and re.fullmatch(r"[a-z0-9./:_-]{1,255}@sha256:[a-f0-9]{64}",ref)
                    for ref in catalog.values()), "Invalid supervised environment catalog")
        target["environments"] = catalog
        displays=Path(args.environment_catalog).with_name("desktop-environments.json")
        if target.get("shared_control") and os.path.lexists(displays):
            names=read(installed_private_file(displays))
            require(type(names) is list and all(isinstance(name,str) and name in catalog for name in names)
                    and len(names)==len(set(names)), "Invalid graphical environment inventory")
            target["desktop_environments"]=sorted(names)
    stable = {"mode": args.mode, "version": args.version, "namespace": args.namespace,
              "external_storage": external, "offline_storage": bool(args.dependency_dir and not external), **target}
    # Administrator bearer snapshots are used to bind one approval. A later
    # review can use rotated credentials with the same verified cluster/node.
    immutable = {k: v for k, v in stable.items() if k not in ("kubeconfig_sha256", "kubeconfig", "context")}
    state = state_path(stable)
    migrate = False
    if args.resume:
        require(state.name == args.resume and os.path.lexists(state) and not os.path.lexists(state / "installed.json"),
                "原安装已完成或所选目标发生变化，请重新检查。")
    if os.path.lexists(state):
        c = sys.modules[__name__]
        original = recovery.enrollment(c, state)
        migrate = recovery.review(c, state, original, immutable, args.resume)
        if not migrate:
            # A transport switch must not change existing storage policy or its ownership.
            immutable = original["identity"]
        ports = original["ports"]
        owner = original["owner"]
    else:
        owner = None
        if args.mode == "existing":
            for namespace in [args.namespace] + ([] if external else [args.namespace + "-data"]):
                require(kube.get("namespace", namespace, optional=True) is None,
                        f"发现已有命名空间 {namespace}，请另选独占名称或使用原单角色路径。")
        ports = {}
        for name in ("api", "node") if external else DEFAULT_PORTS:
            start = DEFAULT_PORTS[name]
            for port in range(start, start + 20):
                try:
                    port_available(port)
                except Refused:
                    continue
                ports[name] = port
                break
            require(name in ports, f"找不到 {name} 的可用回环端口。")
    return {**stable, "state": str(state), "owner": owner, "immutable": immutable,
            "ports": ports, "packages": packages, "migrate": migrate}


def apply_plan(args, plan):
    with lock("cluster-bootstrap.lock"):
        require(read_plan(args) == plan, "目标集群、依赖、端口或授权已变化，请重新确认。")
        state = Path(plan["state"])
        owner = plan["owner"] or uuid4().hex[:16]
        require(Path(args.bundle).is_dir() and Path(args.assets).is_dir(), "缺少已校验的安装文件。")
        c = sys.modules[__name__]
        row = {"identity": plan["immutable"], "owner": owner, "ports": plan["ports"]}
        if plan["migrate"]:
            recovery.migrate(c, state, row, args.bundle)
        owned_directory(state, row)
        recovery.checkpoint(c, state, 0)
        install_packages(plan["packages"], args.dependency_dir, args.version, scope="k3s")
        recovery.checkpoint(c, state, 1)
        if args.mode == "k3s":
            print(f"启动专用 K3s {plan['host']['release']}，等待 Kubernetes Node 就绪。", flush=True)
            kube, config = bootstrap_k3s(plan["host"], args.dependency_dir or args.assets)
            os.environ["PATH"] = str(K3S_HOME) + ":" + os.environ["PATH"]
        else:
            config = Path(plan["kubeconfig"])
            kube = Kube(plan["kubectl"], config, plan["context"])
            require(kube.identity() == plan["identity"], "Kubernetes 安装身份变化。")
        recovery.checkpoint(c, state, 2)
        print(f"安装 gVisor 范围、存储与服务：{plan['namespace']}（{plan['node']}）。", flush=True)
        install_service(kube, config, plan, state, Path(args.bundle), Path(args.assets), owner, args.dependency_dir)


def prepare_desktop_node():
    """Bind one dedicated KVM worker to the scheduler and the original Node boot."""
    _, _, kube, cluster = managed_k3s_admin()
    host = k3s_preflight()
    node = kube.get("node", host["node"])
    name = node["metadata"]["name"]
    uid = str(UUID(node["metadata"]["uid"]))
    boot = Path("/proc/sys/kernel/random/boot_id").read_text().strip()
    require(node["status"]["nodeInfo"]["bootID"] == boot and Path("/dev/kvm").is_char_device(),
            "The local KVM host must be the registered Kubernetes Node")
    # Use the digest of the pause image in the verified, offline K3s distribution.
    pause = "docker.io/rancher/mirrored-pause@sha256:f548e0e8e3dc1896ca956272154dde3314e8cc4fde0a57577ee9fa1c63f5baf4"
    runtime = Runtime("k3s", K3S_SOCKET)
    require(runtime.target(pause) == pause.partition("@")[2], "Missing pinned reservation image")
    namespace = "goldenhoop-desktops"
    state = ROOT / "desktop-scheduler"
    marker = state / "owner.json"
    if marker.exists():
        protected(marker)
        owner = read(marker)["owner"]
        require(re.fullmatch("[0-9a-f]{16}", owner), "Invalid desktop pool owner")
    else:
        owner = uuid4().hex[:16]
        require(not state.exists() and kube.get("namespace",namespace,optional=True) is None,
                "Refusing to reuse an existing desktop namespace")
    owned_directory(state, {"owner":owner, "node_uid":uid, "cluster_uid":cluster})
    label = "goldenhoop.io.node-restriction.kubernetes.io/firecracker-pool"
    pool = "gh-" + owner
    existing = node["metadata"]["labels"].get(label)
    require(existing is None or existing == pool, "KVM Node already belongs to another pool")
    if existing is None:
        kube.cmd("label","node",name,label+"="+pool,"--resource-version="+node["metadata"]["resourceVersion"])
    target = resource("v1","Namespace",namespace,owner)
    target["metadata"]["labels"] = {"pod-security.kubernetes.io/enforce":"restricted"}
    ns = create(kube,target)["metadata"]["uid"]
    create(kube,resource("networking.k8s.io/v1","NetworkPolicy","isolation",owner,namespace,
                         spec={"podSelector":{}, "policyTypes":["Ingress","Egress"]}))
    settings={"node":name,"scope":{"namespace":namespace,"namespaceUid":ns,"pool":pool,
              "reservationImage":pause,"eligibleNodes":{name:uid}}}
    rbac = "rbac.authorization.k8s.io"
    for role, verbs in (("reader",["get"]), ("writer",["get","create","patch","delete"])):
        account="gh-desktop-"+role+"-"+owner
        create(kube, resource("v1","ServiceAccount",account,owner,namespace,automountServiceAccountToken=False))
        rules=[{"apiGroups":[""],"resourceNames":[namespace],"resources":["namespaces"],"verbs":["get"]}]
        if role=="reader":
            rules.append({"apiGroups":[""],"resourceNames":[name],"resources":["nodes"],"verbs":["get"]})
        for kind, scope, grants in (("ClusterRole",None,rules),
                    ("Role",namespace,[{"apiGroups":[""],"resources":["pods"],"verbs":verbs}])):
            create(kube,resource(rbac+"/v1",kind,account,owner,scope,rules=grants))
            create(kube,resource(rbac+"/v1",kind+"Binding",account,owner,scope,
                roleRef={"kind":kind,"name":account,"apiGroup":rbac},
                subjects=[{"kind":"ServiceAccount","name":account,"namespace":namespace}]))
        settings[role+"Kubeconfig"] = str(service_credentials(kube,state,owner,namespace,account))
    keep(state / "placement.json", serial(settings) + b"\n")
    print(state / "placement.json")


def main():
    if len(sys.argv)==4 and sys.argv[1]=="--stage-environments":
        archive=installed_private_file(Path(sys.argv[2])/"environments.tar")
        path=Path(sys.argv[3])/"environments.tar"
        with archive.open("rb") as src, path.open("xb") as dest:
            shutil.copyfileobj(src,dest,1024*1024)
        return
    if sys.argv[1:] == ["--prepare-desktop-node"]:
        with lock("cluster-bootstrap.lock"):
            return prepare_desktop_node()
    if sys.argv[1:] == ["--inventory"]:
        return recovery.inventory(sys.modules[__name__])
    if len(sys.argv) == 3 and sys.argv[1] == "--diagnose":
        return recovery.diagnose(sys.modules[__name__], sys.argv[2])
    if len(sys.argv) == 3 and sys.argv[1] == "--withdraw":
        return recovery.withdraw(sys.modules[__name__], sys.argv[2])
    if len(sys.argv) == 3 and sys.argv[1] == "--check-bundle":
        return recovery.check_bundle(Path(sys.argv[2]))
    if len(sys.argv) == 3 and sys.argv[1] == "--prepare-downloads":
        return prepare_downloads(Path(sys.argv[2]))
    if len(sys.argv) == 3 and sys.argv[1] == "--missing-storage":
        plan = read(Path(sys.argv[2]))
        if not plan["external_storage"]:
            # During K3s bootstrap the socket can appear before its private
            # clients are installed. Cache discovery must not block this retry.
            inspectable = Path(plan["cri_socket"]).is_socket()
            if plan["mode"] == "k3s":
                inspectable = inspectable and (K3S_HOME / "ctr").is_file() and unit(K3S_UNIT)["ActiveState"] == "active"
            runtime = Runtime(plan["mode"], plan["cri_socket"]) if inspectable else None
            for filename, image in storage.PINNED.items():
                if not runtime or not runtime.target(image):
                    print(storage.IMAGES[filename])
        return
    if len(sys.argv) == 4 and sys.argv[1] == "--join-k3s-agent-offline":
        bundle, raw = sys.argv[2:]
        directory = Path(raw)
        require(directory.is_absolute() and directory.resolve() == directory, "离线依赖目录路径无效。")
        protected(directory, directory=True)
        join_k3s_agent(bundle, directory / "k3s", directory / "k3s-airgap-images-amd64.tar.zst",
                       dependency_dir=directory)
        print("agent 已启动且本机 CRI 报告 runsc-loopback；请返回控制节点核对 Ready、UID 并撤销凭据。")
        return
    if len(sys.argv) == 3 and sys.argv[1] == "--join-k3s-agent-online":
        join_k3s_agent_online(sys.argv[2])
        print("agent 已启动且本机 CRI 报告 runsc-loopback；请返回控制节点核对 Ready、UID 并撤销凭据。")
        return
    if len(sys.argv) == 5 and sys.argv[1] == "--join-token-create-bound":
        name, machine, address = sys.argv[2:]
        require(re.fullmatch(r"[a-z0-9](?:[a-z0-9.-]{0,251}[a-z0-9])?", name) is not None and
                re.fullmatch(r"[0-9a-f]{32}", machine) is not None, "目标节点名称或 machine-id 无效。")
        target = ipaddress.IPv4Address(address)
        require(any(target in ipaddress.IPv4Network(net) for net in
                    ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16")), "目标节点需要私网 IPv4。")
        journal, _token_file, data = create_join_token()
        try:
            bundle = bind_join_target(journal.stem, name, machine, address)
        except BaseException:
            try:
                finish_join_token(journal.stem, remove_bound_files=False)
            except Exception:
                raise Refused("绑定失败且无法确认撤销；请按凭据记录核查。") from None
            raise
        print(f"已生成 root 私有加入文件：{bundle}；记录编号 {journal.stem}，到期 {data['expires']}。")
        print("凭据在撤销或到期前可重复使用；请安全传送，并在节点就绪后确认和撤销。")
        return
    if len(sys.argv) == 4 and sys.argv[1] == "--agent-retire-local":
        retire_local_agent(sys.argv[2], sys.argv[3])
        print("已确认本机 agent 停止并写入私有回执；原数据目录保留。")
        return
    if len(sys.argv) == 3 and sys.argv[1] == "--agent-retire-prepare":
        path = retirement_challenge(sys.argv[2])
        print(f"退役请求已写入 root 私有文件：{path}；请通过受保护的渠道交给目标机。")
        return
    if len(sys.argv) == 4 and sys.argv[1] == "--agent-retire-confirm":
        retire_confirm(sys.argv[2], sys.argv[3])
        print("已按记录中的 UID 确认删除节点对象；目标机的数据目录保留。")
        return
    if len(sys.argv) == 5 and sys.argv[1] == "--join-k3s-agent":
        join_k3s_agent(*sys.argv[2:])
        print("agent 已启动且本机 CRI 报告 runsc-loopback；请返回控制节点核对 Ready、UID 并撤销凭据。")
        return
    if sys.argv[1:] == ["--join-token-create"]:
        journal, token_file, data = create_join_token()
        print(f"短时 agent 凭据已写入 root 私有文件：{token_file}")
        print(f"记录编号 {journal.stem}，token ID {data['token_id']}，到期 {data['expires']}。")
        print("到期或撤销前凭据可重复使用；请安全传送，完成后立即撤销。")
        return
    if len(sys.argv) == 3 and sys.argv[1] == "--join-token-revoke":
        finish_join_token(sys.argv[2])
        print("已确认撤销凭据并清除本机凭据文件。")
        return
    if sys.argv[1:] == ["--join-token-records"]:
        for request, status in list_join_token_records():
            print(f"记录编号 {request} 状态 {status}")
        return
    if len(sys.argv) == 6 and sys.argv[1] == "--join-target-bind":
        bundle = bind_join_target(*sys.argv[2:])
        print(f"已生成 root 私有加入文件：{bundle}；请通过受保护的离线渠道传送。")
        return
    if len(sys.argv) == 3 and sys.argv[1] == "--join-target-confirm":
        uid = confirm_join_target(sys.argv[2])
        print(f"已确认节点 Ready 并撤销凭据，节点 UID：{uid}。")
        return
    if len(sys.argv) == 3 and sys.argv[1] in ("--agent-cordon", "--agent-drain", "--agent-resume"):
        action = {"--agent-cordon": cordon_managed_agent, "--agent-drain": drain_managed_agent,
                  "--agent-resume": resume_managed_agent}[sys.argv[1]]
        action(sys.argv[2])
        print("节点维护操作已确认；排空不会驱逐 DaemonSet 或镜像 Pod。")
        return
    if sys.argv[1:] == ["--list-managed-k3s-nodes"]:
        _binary, _config, kube, cluster_uid = managed_k3s_admin()
        nodes = kube.get("nodes")["items"]
        print(f"集群 UID：{cluster_uid}；节点列表只读，不授予排空或删除权限。")
        for node in nodes:
            meta = node["metadata"]
            name, uid = meta["name"], meta["uid"]
            require(re.fullmatch(r"[a-z0-9][a-z0-9.-]{0,252}", name) is not None and
                    str(UUID(uid)) == uid, "节点身份无效。")
            labels = meta.get("labels", {})
            control = any(key in labels for key in ("node-role.kubernetes.io/control-plane",
                                                     "node-role.kubernetes.io/master"))
            ready = any(item.get("type") == "Ready" and item.get("status") == "True"
                        for item in node.get("status", {}).get("conditions", []))
            print(f"{name} UID={uid} Ready={ready} control_plane={control}")
        return
    if sys.argv[1:] in (["--check-k3s"], ["--check-k3s", "--offline"]):
        require(Path("/proc/1/comm").read_text().strip() == "systemd" and Path("/run/systemd/system").is_dir(),
                "新建 K3s 需要运行中的 systemd。")
        require(shutil.which("ip"), "请先安装 iproute2。")
        require("--offline" in sys.argv or shutil.which("curl"), "联网需要 curl。")
        recovery.preflight()
        host = k3s_preflight()
        if (K3S_HOME / "installation-kubeconfig.json").is_file() and unit(K3S_UNIT)["ActiveState"] == "active":
            print("可用。发现由向导管理的 K3s 实例，可继续同版安装。")
        else:
            require(tested_ubuntu() or all(shutil.which(t) for t in ("psql", "openssl")),
                    "请先准备 psql 和 openssl。")
            print(f"确认后可自动补齐。可使用私网地址 {host['address']} 创建专用 K3s/gVisor。")
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=["k3s", "existing"])
    parser.add_argument("--version", required=True)
    parser.add_argument("--plan", type=Path, required=True)
    parser.add_argument("--namespace", required=True)
    parser.add_argument("--kubeconfig")
    parser.add_argument("--context")
    parser.add_argument("--node")
    parser.add_argument("--runtime-class")
    parser.add_argument("--cri-socket", default="/run/containerd/containerd.sock")
    parser.add_argument("--storage-class", default="local-path")
    parser.add_argument("--external-storage")
    parser.add_argument("--shared-control", action="store_true")
    parser.add_argument("--environment-catalog", type=Path, help="Root-owned JSON mapping approved environments to digest-pinned supervised images")
    parser.add_argument("--bundle", type=Path)
    parser.add_argument("--assets", type=Path)
    parser.add_argument("--dependency-dir", type=Path)
    parser.add_argument("--resume")
    parser.add_argument("--apply", action="store_true")
    args = parser.parse_args()
    os.umask(0o077)
    if args.apply:
        return apply_plan(args, read(args.plan))
    plan = read_plan(args)
    with args.plan.open("xb") as file:
        file.write(serial(plan) + b"\n")
    if plan["migrate"]:
        print("核对了原版程序和集群归属。确认后备份 beta.4 安装记录及程序，沿用原命名空间、端口和运行时。")
    if args.mode == "k3s":
        action = "继续" if plan["owner"] else "新建"
        print(f"{action}专用 K3s {plan['host']['release']}：{plan['host']['address']}:6443，节点 {plan['node']}。")
        print(f"Pod 网络 {POD_NETWORK}，服务网络 {SERVICE_NETWORK}；使用专用 containerd 和 runsc-loopback。")
    else:
        target = plan["identity"]
        print(f"已有集群：{target['server']} / {target['context']}，安装身份 {target['user']}，节点 {plan['node']}。")
        print(f"复用 {plan['runtime_class']} 的 runsc-loopback；不改现有节点 daemon。")
    print(f"命名空间 {plan['namespace']}，将应用 GoldenHoop CRD（仅缺失时）、独占范围、节点路由与 API/worker。")
    if plan["external_storage"]:
        print("使用已选的独立外部 PostgreSQL 和 S3，复用其账号、数据库和桶。")
    else:
        print("PostgreSQL 和 RustFS 使用已校验的本地镜像，缺失时从同版发行制品导入。")
        print(f"将在 {plan['namespace']}-data 创建专用 PostgreSQL/S3 和 {plan['storage_class']} 持久卷。")
    print("本机回环端口：" + " ".join(f"{k}={v}" for k, v in plan["ports"].items()))
    if plan["packages"]:
        print("将从系统签名软件源安装：" + " ".join(plan["packages"]))
    print("配置、凭据和收据保存在 " + plan["state"] + "。")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, TypeError, Refused, subprocess.TimeoutExpired) as error:
        print("GoldenHoop：" + (str(error) if isinstance(error, Refused) else
              f"安装失败（{type(error).__name__}）。请检查启动阶段和已记录的服务状态。"), file=sys.stderr)
        sys.exit(1)
