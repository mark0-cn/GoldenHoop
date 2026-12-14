"""Journal and resume a reviewed cluster installation without adopting unrelated resources."""

import os
import re
import shutil
import subprocess
from uuid import uuid4

from bootstrap import Refused, digest_file, lock, protected, require, run


# SHA256SUMS inside the published v0.1.0-beta.4 Kubernetes archive, not a
# checksum supplied by the interrupted installation.
BETA4 = "0.1.0-beta.4"
BETA4_SUMS = "c693b2c6fe04b6bce2da0698ed6bfc9a0626e0be4cfc274b8485b396ccb5e924"
STEPS = ("系统依赖", "K3s 和 gVisor", "集群程序和基础镜像", "命名空间和运行时",
         "Operator 和 CRD", "存储镜像", "PostgreSQL", "RustFS", "数据库和访问权限",
         "节点路由和 Operator", "API 和 Worker", "沙箱执行与回收")


LEGACY_STAGES = ("系统依赖", "K3s 和 gVisor", "集群程序和基础镜像", "命名空间和运行时",  # persisted
                 "Operator 和 CRD", "存储镜像", "PostgreSQL", "RustFS", "数据库和访问权限",  # persisted
                 "节点路由和 Operator", "API 和 Worker", "沙箱执行与回收")  # persisted


def enrollment(c, state):
    require(state.parent == c.ROOT and re.fullmatch("cluster-[0-9a-f]{20}", state.name),
            "集群安装目录无效。")
    for folder in (c.ROOT, state):
        require(protected(folder, directory=True).st_mode & 0o077 == 0, "集群安装目录必须由 root 独占。")
    path = state / "owner.json"
    require(protected(path).st_mode & 0o077 == 0, "安装记录权限无效。")
    row = c.read(path)
    info = row["identity"]
    require(re.fullmatch("[0-9a-f]{16}", row["owner"]) and info["mode"] in ("existing", "k3s") and
            re.fullmatch(r"[a-z][a-z0-9-]{1,41}[a-z0-9]", info["namespace"]) and
            re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-(?:alpha|beta|rc)\.[0-9]+)?", info["version"]),
            "安装记录的版本、命名空间或归属无效。")
    ports = row["ports"]
    keys = {"api", "node"} if info["external_storage"] else set(c.DEFAULT_PORTS)
    require(set(ports) == keys and len(set(ports.values())) == len(keys) and all(
        type(value) is int and value in range(c.DEFAULT_PORTS[key], c.DEFAULT_PORTS[key] + 20)
        for key, value in ports.items()), "安装记录的端口无效。")
    require(state == c.state_path(info), "安装目录与原集群和命名空间不匹配。")
    return row


def checkpoint(c, state, index):
    # The receipt is committed only after the real workload and collection probe.
    # A repeated verification of a complete installation never demotes it.
    if os.path.lexists(state / "installed.json"):
        return
    require(index in range(len(STEPS)), "未知安装阶段。")
    c.record(state / "progress.json", {"stage": STEPS[index], "step_index": index})
    print(f"[{index + 1}/{len(STEPS)}] {STEPS[index]}", flush=True)


def status(c, state, row):
    info = row["identity"]
    if os.path.lexists(state / "installed.json"):
        protected(state / "installed.json")
        item = c.read(state / "installed.json")
        port = row["ports"]["api"]
        token = state / "api-token"
        service = f"goldenhoop-{row['owner']}-service.service"
        require(item["service"] == service and item["endpoint"] == f"http://127.0.0.1:{port}"
                and item["token_file"] == str(token) and item["worker_ready"] is True
                and item["public_workload_probe"]["cleanup"] == "complete", "实例回执与安装记录不匹配。")
        if c.unit(service)["ActiveState"] == "active" and protected(token).st_mode & 0o077 == 0:
            # Check socket ownership using the same code as the original acceptance.
            folder = state / "bundle" / "bin"
            for directory in (folder.parent, folder):
                protected(directory, directory=True)
            for name in ("goldenhoop-cluster.py", "goldenhoop-cluster-service.py"):
                protected(folder / name)
            c.install_type(folder / "goldenhoop-cluster.py")
            if c.verify_ready(service, ("127.0.0.1", port), token.read_text().strip(), item["installation_id"]):
                return "ready", "已就绪"
        return "unhealthy", "服务异常，请检查日志"
    stage = "已回滚本机程序，等待重新部署" if (state / "withdrawn.json").is_file() else "系统依赖"
    if (state / "progress.json").is_file():
        protected(state / "progress.json")
        saved = c.read(state / "progress.json")
        index = saved.get("step_index")
        if index is None:
            # Older receipts contain the original display label only.
            index = LEGACY_STAGES.index(saved["stage"])
        require(type(index) is int and index in range(len(STEPS)), "安装阶段记录无效。")
        stage = STEPS[index]
    elif info["version"] == BETA4 and (state / "bundle").is_dir():
        stage = "旧版程序兼容性检查"
    return "pending", stage


def inventory(c):
    for state in sorted(c.ROOT.glob("cluster-*")):
        if not re.fullmatch("cluster-[0-9a-f]{20}", state.name):
            continue
        try:
            row = enrollment(c, state)
            info = row["identity"]
            kind, stage = status(c, state, row)
            print(kind, state.name, info["mode"], info["namespace"], info["version"], row["ports"]["api"], stage)
        except (Refused, OSError, ValueError, KeyError, TypeError, subprocess.TimeoutExpired):
            print("invalid", state.name, "-", "-", "-", "-", "记录或服务校验失败，请核对文件和服务状态")


def diagnose(c, key):
    state = c.ROOT / key
    row = enrollment(c, state)
    info = row["identity"]
    kind, detail = status(c, state, row)
    print(f"{info['namespace']}    v{info['version']}    {detail}")
    print("安装记录", state)
    print("本机运行库", os.confstr("CS_GNU_LIBC_VERSION") or "未知")
    if info["version"] == BETA4 and (state / "bundle").is_dir():
        legacy_files(c, state / "bundle")
        print("已核对 beta.4 程序清单。该版需要 glibc 2.38，Ubuntu 22.04 可使用修复向导。")
    if info["mode"] == "k3s":
        if not (c.K3S_HOME / "installation-kubeconfig.json").is_file():
            print("K3s 尚未完成初始化。可检查 sudo journalctl -u goldenhoop-k3s -n 80")
            return
        _, _, kube, _ = c.managed_k3s_admin()
        c.node_details(kube, info["node"])
        print("K3s 节点已就绪")
        runtime = c.Runtime("k3s", c.K3S_SOCKET)
        runtime.check()
        print("gVisor 运行时已登记")
        for name, ref in c.storage.PINNED.items():
            print(name, "已缓存" if runtime.target(ref) else "待从发行包导入")
        if kind == "pending":
            for resource, name in (("namespace", info["namespace"]),
                                   ("runtimeclass", "goldenhoop-" + row["owner"]),
                                   ("crd", "podallocations.goldenhoop.io"),
                                   ("namespace", info["namespace"] + "-data")):
                obj = kube.get(resource, name, optional=True)
                if obj and resource != "crd":
                    require(obj["metadata"].get("annotations", {}).get(c.OWNER) == row["owner"],
                            "发现归属不同的资源，请检查集群。")
                print(name, "已创建" if obj else "尚未创建")


def legacy_files(c, bundle):
    protected(bundle, directory=True)
    manifest = bundle / "SHA256SUMS"
    protected(manifest)
    require(digest_file(manifest) == BETA4_SUMS, "原程序清单与 beta.4 官方制品不符。")
    entries = {line.split("  ", 1)[1] for line in manifest.read_text().splitlines()}
    files = set()
    for path in bundle.rglob("*"):
        protected(path, directory=path.is_dir())
        if path.is_file():
            files.add(path.relative_to(bundle).as_posix())
    require(files == entries | {"SHA256SUMS"}, "原程序目录含有缺失或额外的文件。")
    c.stage_assets(bundle, bundle)


def early_install(c, state, row):
    """A program swap is allowed only before creating storage, credentials or services."""
    info = row["identity"]
    require(info["mode"] == "k3s" and not info["external_storage"], "此恢复方式只适用于向导创建的 K3s。")
    require(all(p.name in {"owner.json", "progress.json", "bundle", "previous", "withdrawn.json"}
                for p in state.iterdir()), "已创建持久化数据或服务配置。请使用原版向导续装。")
    owner = row["owner"]
    n = info["namespace"]
    require(not list(c.SYSTEMD_UNIT_DIR.glob(f"goldenhoop-{owner}-*.service")), "该实例已有服务单元。")
    require(c.k3s_preflight() == info["host"], "原 K3s 控制节点已变化。")
    if not os.path.lexists(c.K3S_HOME / "owner.json"):
        require(not (state / "bundle").exists(), "缺少已登记的 K3s 记录。")
        return
    _, _, kube, _ = c.managed_k3s_admin()
    node = c.node_details(kube, info["node"])
    require(node["pod_pid_limit"] == c.PID_LIMIT, "目标节点的 Pod PID 上限已变化。")
    require(kube.get("namespace", n + "-data", optional=True) is None, "已发现持久化存储命名空间。")
    for kind, name in (("namespace", n), ("runtimeclass", "goldenhoop-" + owner)):
        obj = kube.get(kind, name, optional=True)
        if obj is None:
            continue
        meta = obj["metadata"]
        require(meta.get("annotations", {}).get(c.OWNER) == owner and not meta.get("deletionTimestamp"),
                "集群中存在其他安装的资源，已停止恢复。")
        if kind == "runtimeclass":
            require(obj["handler"] == "runsc-loopback" and
                    obj["scheduling"]["nodeSelector"] == {"kubernetes.io/hostname": node["hostname"]},
                    "原 RuntimeClass 与目标节点不符。")
        else:
            require(not kube.get("pods", "-n", n)["items"], "原命名空间仍有工作负载。")


def review(c, state, original, identity, resume):
    previous = original["identity"]
    if previous == identity:
        return False
    require(resume == state.name and not os.path.lexists(state / "installed.json") and
            {**previous, "version": identity["version"], "offline_storage": identity["offline_storage"]} == identity,
            "集群、主机、版本或存储与原记录不符。未完成的安装请从首页选择修复。")
    if previous["version"] == identity["version"]:
        return False
    require(previous["version"] == BETA4, "该版本需要使用原版向导续装。")
    early_install(c, state, original)
    # An interruption between the two renames leaves the verified original here.
    backup = state / "previous"
    if os.path.lexists(backup):
        protected(backup, directory=True)
        if (backup / "owner.json").exists():
            protected(backup / "owner.json")
            require(c.read(backup / "owner.json") == original, "备份属于其他安装。")
    old = backup / "bundle" if os.path.lexists(backup / "bundle") else state / "bundle"
    if os.path.lexists(old):
        legacy_files(c, old)
    return True


def migrate(c, state, row, source):
    previous = state / "previous"
    c.private_root(previous)
    c.keep(previous / "owner.json", (state / "owner.json").read_bytes())
    bundle = state / "bundle"
    if os.path.lexists(bundle) and not os.path.lexists(previous / "bundle"):
        legacy_files(c, bundle)
        bundle.rename(previous / "bundle")
    # Commit the new identity last. A retry can verify both trees independently.
    c.stage_assets(source, bundle)
    c.record(state / "owner.json", row)


def withdraw(c, key):
    with lock("cluster-bootstrap.lock"):
        state = c.ROOT / key
        row = enrollment(c, state)
        early_install(c, state, row)
        previous = state / "previous"
        bundle = state / "bundle"
        if os.path.lexists(previous):
            protected(previous, directory=True)
            protected(previous / "owner.json")
            old = c.read(previous / "owner.json")
            before, after = old["identity"], row["identity"]
            require(before["version"] == BETA4 and old["owner"] == row["owner"] and old["ports"] == row["ports"]
                    and {**before, "version": after["version"], "offline_storage": after["offline_storage"]} == after,
                    "本次更新的备份与原安装不匹配。")
            if (previous / "bundle").exists():
                legacy_files(c, previous / "bundle")
            c.record(state / "owner.json", old)
        # Never remove shared K3s, namespace, RuntimeClass, or data on rollback.
        if bundle.exists() and (not previous.exists() or (previous / "bundle").exists()):
            protected(bundle, directory=True)
            archive = c.ROOT / (".withdrawn-" + uuid4().hex)
            bundle.rename(archive)
            print("已撤回的程序保存在", archive)
        if (previous / "bundle").exists():
            (previous / "bundle").rename(bundle)
        if previous.exists():
            (previous / "owner.json").unlink()
            previous.rmdir()
        (state / "progress.json").unlink(missing_ok=True)
        c.record(state / "withdrawn.json", {"owner": row["owner"]})
        print("已撤回本机程序部署。保留集群、资源归属和原安装记录，可重新选择修复。")


def preflight():
    require(shutil.which("ip") and shutil.which("sha256sum") and shutil.which("tar"),
            "集群安装需要 iproute2、coreutils 和 tar。")
    version = os.confstr("CS_GNU_LIBC_VERSION") or "未知"
    match = re.match(r"glibc (\d+)\.(\d+)", version)
    require(match and tuple(map(int, match.groups())) >= (2, 35),
            f"集群程序需要 glibc 2.35 或更高版本，本机为 {version}。")
    require(shutil.disk_usage("/var/lib").free >= 2 * 1024**3, "请为集群程序和镜像在 /var/lib 留出 2 GiB 空间。")


def check_bundle(source):
    for name in ("goldenhoop-kube-operator", "goldenhoopd", "goldenhoop-kube-node-route"):
        result = run([str(source / "bin" / name), "--help"], check=False)
        if result is None or result.returncode:
            missing = re.search(rb"GLIBC_[0-9.]+", result.stderr) if result else None
            detail = missing[0].decode() if missing else "程序无法启动或缺少动态库"
            raise Refused(f"{name} 兼容性检查失败（{detail}）。请核对发行包与主机系统。")
