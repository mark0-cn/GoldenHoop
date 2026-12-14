"""Linux dependency provisioning for the rendered GoldenHoop installer."""

import argparse
from contextlib import contextmanager
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import socket
import stat
import subprocess
import sys
import tarfile
import tempfile
import time


ROOT = Path("/var/lib/goldenhoop-installer")
DOCKER_CONFIG = Path("/etc/docker/daemon.json")
DOCKER_SOCKET = Path("/run/docker.sock")
GVISOR_RELEASE = "20261123.2"
GVISOR_SHA512 = (
    "bd0c27a0ad9489d5df82bce740512311db01755e2bc5be66564bbdf8febddf8eec4"
    "6881a1d02fc79f7b2d167b6a320dc7596259df4d20f2e8dcf36db2273e967"
)
GVISOR_URL = f"https://storage.googleapis.com/gvisor/releases/release/{GVISOR_RELEASE}/x86_64/gvisor.tar.bz2"
GVISOR_DIR = ROOT / f"gvisor-{GVISOR_RELEASE}"
PENDING_RUNSC = ROOT / "docker-runsc-pending.json"


class Refused(RuntimeError):
    pass


def serial(obj):
    """Canonical JSON bytes used by cluster receipts and OCI content digests."""
    return json.dumps(obj, separators=(",", ":"), sort_keys=True).encode()


def require(condition, message):
    if not condition:
        raise Refused(message)


def run(args, *, data=None, env=None, timeout=30, check=True):
    try:
        result = subprocess.run(args, input=data, capture_output=True, env=env, timeout=timeout)
    except (OSError, subprocess.TimeoutExpired):
        if not check:
            return None
        raise Refused(f"{Path(args[0]).name} 无法运行或超时：{args[1]}") from None
    if check and result.returncode:
        raise Refused(f"{Path(args[0]).name} {args[1]} 失败（{result.returncode}）。")
    return result


def output(args, **kwargs):
    return run(args, **kwargs).stdout.decode().strip()


def protected(path, *, directory=False):
    info = path.lstat()
    require(info.st_uid == 0 and info.st_mode & 0o022 == 0
            and (stat.S_ISDIR(info.st_mode) if directory else stat.S_ISREG(info.st_mode)),
            f"{path} 必须是 root 所有且仅由 root 写入的普通" + ("目录。" if directory else "文件。"))
    return info


def private_root(path=ROOT):
    protected(path.parent, directory=True)
    path.mkdir(mode=0o700, exist_ok=True)
    require(stat.S_IMODE(protected(path, directory=True).st_mode) == 0o700,
            f"{path} 须为 root:0700。")


@contextmanager
def lock(name):
    private_root()
    fd = os.open(ROOT / name, os.O_CREAT | os.O_NOFOLLOW | os.O_RDWR, 0o600)
    try:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise Refused("此主机正在执行另一个同类安装操作。") from None
        yield
    finally:
        os.close(fd)


def atomic(path, data, mode=0o600):
    with tempfile.NamedTemporaryFile(dir=path.parent, prefix=f".{path.name}.", delete=False) as out:
        temp = Path(out.name)
        try:
            out.write(data)
            os.fchmod(out.fileno(), mode)
            out.flush()
            os.fsync(out.fileno())
            os.replace(temp, path)
        finally:
            temp.unlink(missing_ok=True)


def tested_ubuntu():
    fields = dict(line.split("=", 1) for line in Path("/etc/os-release").read_text().splitlines() if "=" in line)
    return fields.get("ID", "").strip('"') == "ubuntu" and fields.get("VERSION_ID", "").strip('"') in {"22.04", "24.04"}


def offline_apt(directory, names, release, scope, *, check_only):
    # The other renderer-owned helpers are in the same private directory.
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    from offline_deps import install
    install(directory, names, release, scope, check_only=check_only)


def apt_step(args, phase, env, timeout):
    result = run(args, env=env, timeout=timeout, check=False)
    if result is None:
        raise Refused(f"APT {phase}无法运行或超时。")
    if not result.returncode:
        return result.stdout
    # Package-manager output can contain private repository URLs or proxy
    # credentials. Report fixed reasons, never the underlying output.
    errors = (result.stderr[-8192:] + b"\n" + result.stdout[-8192:]).decode(errors="replace").lower()
    reasons = (
        (r"could not get lock|unable to acquire .*lock", "APT 锁被其他进程占用"),
        (r"no_pubkey|expkeysig|badsig|is not signed|signatures couldn't be verified", "软件源签名未通过验证"),
        (r"\b(?:401\s+unauthorized|403\s+forbidden)\b", "软件源拒绝访问"),
        (r"\b404\s+not found\b|does not have a release file", "软件源索引或软件包不存在"),
        (r"hash sum mismatch|file has unexpected size", "下载的软件包或索引未通过完整性检查"),
        (r"temporary failure resolving|could not resolve", "无法解析软件源的主机名"),
        (r"\b(?:429\s+too many requests|500\s+internal server error|502\s+bad gateway|"
         r"503\s+service unavailable|504\s+gateway time-?out)\b", "软件源限流或返回服务错误"),
        (r"could not connect|connection timed out|network is unreachable", "无法连接软件源"),
        (r"unable to locate package|has no installation candidate", "当前软件源中没有所需软件包"),
        (r"unmet dependencies|held broken packages|packages need to be removed", "软件包依赖冲突或需要移除已有软件包"),
        (r"dpkg: error|sub-process .{0,100}dpkg.{0,100} error code", "dpkg 执行失败"),
    )
    reason = next((message for pattern, message in reasons if re.search(pattern, errors)),
                  "APT 没有返回可识别的原因，请检查本机的软件源、软件包状态和 APT 日志")
    raise Refused(f"APT {phase}失败（{result.returncode}）：{reason}。")


def install_packages(names, directory=None, release=None, scope="docker"):
    if directory:
        return offline_apt(directory, names, release, scope, check_only=False)
    if not names:
        return
    require(tested_ubuntu() and shutil.which("apt-get"), "自动安装系统软件包支持 Ubuntu 22.04 和 24.04。")
    env = {**os.environ, "DEBIAN_FRONTEND": "noninteractive", "LC_ALL": "C"}
    apt_step(["apt-get", "-q", "-o", "Acquire::Retries=2", "update"], "更新软件源索引", env, 300)
    install = ["apt-get", "-q", "--no-remove", "--no-install-recommends", "install", *names]
    simulation = apt_step([*install[:1], "-s", *install[1:]], "模拟依赖安装", env, 90).decode()
    require(not any(re.match(r"^(?:Remv |Inst \S+ \[)", row) for row in simulation.splitlines()),
            "软件包操作会替换已安装的系统软件；请先检查 APT 计划。")
    apt_step([*install[:1], "-y", *install[1:]], "安装依赖", env, 420)


def digest_file(path, algorithm="sha256"):
    digest = hashlib.new(algorithm)
    with path.open("rb") as file:
        for chunk in iter(lambda: file.read(1024**2), b""):
            digest.update(chunk)
    return digest.hexdigest()


def download(url, target, expected, algorithm="sha256"):
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import installer_download
    try:
        installer_download.download(url, target, expected, algorithm)
    except KeyboardInterrupt:
        print("下载已暂停，重新运行向导可继续。", file=sys.stderr)
        sys.exit(130)
    except (installer_download.DownloadError, ValueError) as error:
        raise Refused(str(error)) from error


def verify_gvisor(path):
    protected(path, directory=True)
    for name in ("runsc", "containerd-shim-runsc-v1"):
        protected(path / name)
    require(f"release-{GVISOR_RELEASE}" in output([str(path / "runsc"), "--version"]),
            "已有 gVisor 安装的发行版本不同。")


def install_gvisor(directory=None):
    if os.path.lexists(GVISOR_DIR):
        verify_gvisor(GVISOR_DIR)
        return
    with tempfile.TemporaryDirectory(dir=ROOT, prefix=".gvisor-") as work:
        work = Path(work)
        archive, stage = work / "gvisor.tar.bz2", work / "runtime"
        if directory:
            archive = directory / "gvisor.tar.bz2"
            require(digest_file(archive, "sha512") == GVISOR_SHA512, "离线 gVisor 与本版固定上游摘要不符。")
        else:
            download(GVISOR_URL, archive, GVISOR_SHA512, "sha512")
        stage.mkdir(mode=0o700)
        (stage / "gvisor-bin").mkdir(mode=0o700)
        with tarfile.open(archive, "r:bz2") as source:
            for entry in source:
                if entry.name.rstrip("/") == "gvisor-bin" and entry.isdir():
                    continue
                require(entry.isfile() and (entry.name in {"runsc", "containerd-shim-runsc-v1"}
                        or re.fullmatch(r"gvisor-bin/[A-Za-z0-9_-]+", entry.name))
                        and 0 < entry.size < 128 * 1024 * 1024, "gVisor 归档包含未知文件。")
                path = stage / entry.name
                with source.extractfile(entry) as src, path.open("xb") as dst:
                    shutil.copyfileobj(src, dst)
                path.chmod(0o700)
        verify_gvisor(stage)
        stage.rename(GVISOR_DIR)


def unit(name):
    result = run(["systemctl", "show", name, "-p", "LoadState", "-p", "ActiveState", "-p", "MainPID"], check=False)
    require(result is not None, "无法读取 systemd 状态。")
    fields = dict(line.split("=", 1) for line in result.stdout.decode().splitlines() if "=" in line)
    require("LoadState" in fields and (result.returncode == 0 or fields["LoadState"] == "not-found"),
            "无法确定 systemd 单元是否可用。")
    return {"MainPID": "0", "ActiveState": "inactive", **fields}


def local_docker(*args, check=True):
    env = {k: v for k, v in os.environ.items() if not k.startswith(("DOCKER_", "COMPOSE_"))}
    return run(["docker", "--host", f"unix://{DOCKER_SOCKET}", *args], env=env, check=check)


def runtime_map():
    result = local_docker("info", "--format", "{{json .Runtimes}}", check=False)
    require(result is not None and result.returncode == 0, "无法读取本机 Docker 的运行时。")
    return json.loads(result.stdout)


def dockerd_pid(pid):
    path = Path(f"/proc/{pid}")
    require(pid.isdecimal() and int(pid) > 1 and path.stat().st_uid == 0
            and (path / "exe").resolve().name == "dockerd", "无法确认本机 root Docker 服务的进程。")
    argv = (path / "cmdline").read_bytes().split(b"\0")
    for index, a in enumerate(argv):
        if a == b"--config-file":
            require(argv[index + 1] == os.fsencode(DOCKER_CONFIG), "Docker 使用自定义配置路径，请在原服务注册 runsc。")
        if a.startswith(b"--config-file="):
            require(a.split(b"=", 1)[1] == os.fsencode(DOCKER_CONFIG), "Docker 使用自定义配置路径，请在原服务注册 runsc。")
    return str((path / "exe").resolve())


def docker_config():
    if os.path.lexists(DOCKER_CONFIG.parent):
        protected(DOCKER_CONFIG.parent, directory=True)
    if not os.path.lexists(DOCKER_CONFIG):
        return None, 0o644, {}
    info = protected(DOCKER_CONFIG)
    require(info.st_size < 1024**2, "Docker 配置过大。")
    raw = DOCKER_CONFIG.read_bytes()
    def unique(entries):
        value = dict(entries)
        require(len(entries) == len(value), "Docker 配置包含同名字段。")
        return value
    config = json.loads(raw, object_pairs_hook=unique)
    require(isinstance(config, dict) and isinstance(config.get("runtimes", {}), dict), "Docker 运行时配置无效。")
    return raw, stat.S_IMODE(info.st_mode), config


def config_hash(raw):
    return hashlib.sha256(raw).hexdigest() if raw is not None else None


def runsc_pending(raw, config):
    if not os.path.lexists(PENDING_RUNSC):
        return None
    protected(ROOT, directory=True)
    require(stat.S_IMODE(protected(PENDING_RUNSC).st_mode) == 0o600, "Docker 续跑收据权限不符。")
    pending = json.loads(PENDING_RUNSC.read_bytes())
    require(set(pending) == {"format", "before", "target", "mode"} and pending["format"] == 1 and
            (pending["before"] is None or re.fullmatch(r"[a-f0-9]{64}", pending["before"])) and
            re.fullmatch(r"[a-f0-9]{64}", pending["target"]) and pending["mode"] & 0o022 == 0,
            "Docker 续跑收据无效。")
    current = config_hash(raw)
    require(current in (pending["before"], pending["target"]), "Docker 配置在未完成的安装后已改变，请检查该收据。")
    if current == pending["target"]:
        require(config.get("runtimes", {}).get("runsc") == {"path": str(GVISOR_DIR / "runsc")},
                "未生效的 runsc 不是本向导的配置。")
    return pending


def port_available(port):
    with socket.socket() as probe:
        probe.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        try:
            probe.bind(("127.0.0.1", port))
            probe.listen()
        except OSError:
            raise Refused(f"127.0.0.1:{port} 已被占用。") from None


def docker_plan(offline, directory=None, release=None):
    docker = shutil.which("docker")
    visible_socket = os.path.lexists(DOCKER_SOCKET) and stat.S_ISSOCK(DOCKER_SOCKET.stat().st_mode)
    compose = local_docker("compose", "version", check=False) if docker else None
    systemd = Path("/proc/1/comm").read_text().strip() == "systemd" and Path("/run/systemd/system").is_dir()
    service = unit("docker.service") if systemd else None
    active = service is not None and service["ActiveState"] == "active"
    # Query a working manually started daemon without triggering service activation.
    live_socket = not systemd or active or (visible_socket and unit("docker.socket")["ActiveState"] != "active")
    prepared = bool(live_socket and docker and visible_socket and compose and compose.returncode == 0
                    and "runsc" in runtime_map())
    if not os.path.lexists(ROOT / "docker"):
        port_available(18080)
    packages = [package for binary, package in (("jq", "jq"), ("openssl", "openssl"), ("flock", "util-linux"))
                if not shutil.which(binary)]
    if prepared and not packages:
        return {"packages": [], "start_docker": False, "ensure_runsc": False}

    require(systemd, "Docker 自动准备需要运行中的 systemd；也可使用已工作的本机 Docker。")
    exists = service["LoadState"] == "loaded"
    require(exists or (not docker and not os.path.lexists(DOCKER_SOCKET) and not os.path.lexists(DOCKER_CONFIG)),
            "发现未知 Docker 安装或配置；请先让原 Docker 服务可用。")
    require(not exists or docker, "Docker 服务已安装，但没有找到原 Docker CLI。")
    if not exists:
        packages.append("docker.io")
    if not compose or compose.returncode:
        packages.append("docker-compose-v2")
    if packages:
        require(not offline or directory, "离线安装需要准备 Docker Engine、Compose v2 或同版离线依赖包。")
        require(tested_ubuntu(), "此系统需要预装依赖；自动补齐支持 Ubuntu 22.04 和 24.04。")
    runtimes = runtime_map() if active else {}
    update = "runsc" not in runtimes
    config = None
    if update:
        raw, _, current = docker_config()
        config = config_hash(raw)
        pending = runsc_pending(raw, current)
        if active:
            dockerd_pid(service["MainPID"])
            require("runsc" not in current.get("runtimes", {}) or pending and pending["target"] == config,
                    "配置中的 runsc 尚未生效；请检查原 Docker 服务。")
        if not os.path.lexists(GVISOR_DIR) and "runsc" not in current.get("runtimes", {}):
            require(not offline or directory, "离线安装需要提前注册 runsc 或使用同版离线依赖包。")
    plan = {"packages": packages, "start_docker": not active, "ensure_runsc": update,
            "docker_pid": service["MainPID"], "daemon_json": config}
    if update and pending:
        plan["resume_runsc"] = pending["target"]
    if directory:
        offline_apt(directory, packages, release, "docker", check_only=True)
    return plan


def rollback_runsc(pending, pid):
    if config_hash(docker_config()[0]) != pending["target"] or unit("docker.service")["MainPID"] != pid:
        return
    old = pending["before"]
    if old is None:
        DOCKER_CONFIG.unlink()
    else:
        backup = ROOT / f"docker-daemon.{old}.json"
        protected(backup)
        require(digest_file(backup) == old, "Docker 配置备份与原摘要不符。")
        atomic(DOCKER_CONFIG, backup.read_bytes(), pending["mode"])
    run(["systemctl", "reload", "docker.service"])
    PENDING_RUNSC.unlink()


def reload_runsc(pending, pid):
    try:
        run(["systemctl", "reload", "docker.service"])
        for _ in range(25):
            require(unit("docker.service")["MainPID"] == pid, "Docker 进程在配置期间改变。")
            if runtime_map().get("runsc", {}).get("path") == str(GVISOR_DIR / "runsc"):
                require(config_hash(docker_config()[0]) == pending["target"], "Docker 配置在 reload 期间改变。")
                PENDING_RUNSC.unlink()
                return
            time.sleep(1)
        raise Refused("Docker reload 后仍未读到受验的 runsc 路径。")
    except (OSError, ValueError, Refused):
        rollback_runsc(pending, pid)
        raise


def register_runsc(directory=None):
    raw, mode, config = docker_config()
    pending = runsc_pending(raw, config)
    if "runsc" in runtime_map():
        if pending and pending["target"] == config_hash(raw):
            require(runtime_map()["runsc"].get("path") == str(GVISOR_DIR / "runsc"), "现有 runsc 与续跑收据不一致。")
            PENDING_RUNSC.unlink()
        return
    install_gvisor(directory)
    pid = unit("docker.service")["MainPID"]
    daemon = dockerd_pid(pid)
    if pending and pending["target"] == config_hash(raw):
        reload_runsc(pending, pid)
        return
    runtimes = config.setdefault("runtimes", {})
    require("runsc" not in runtimes, "Docker 配置已经包含未生效的 runsc。")
    runtimes["runsc"] = {"path": str(GVISOR_DIR / "runsc")}
    staged = (json.dumps(config, indent=2, sort_keys=True) + "\n").encode()
    DOCKER_CONFIG.parent.mkdir(mode=0o755, exist_ok=True)
    protected(DOCKER_CONFIG.parent, directory=True)
    with tempfile.NamedTemporaryFile(dir=DOCKER_CONFIG.parent, prefix=".goldenhoop-") as file:
        file.write(staged)
        file.flush()
        run([daemon, "--validate", "--config-file", file.name])
    require(docker_config()[0] == raw and unit("docker.service")["MainPID"] == pid,
            "Docker 进程或配置已改变，保留现有服务。")
    old = config_hash(raw)
    if raw is not None:
        backup = ROOT / f"docker-daemon.{old}.json"
        if not os.path.lexists(backup):
            atomic(backup, raw)
        protected(backup)
        require(digest_file(backup) == old, "原 Docker 配置备份摘要不符。")
    receipt = {"format": 1, "before": old, "target": config_hash(staged), "mode": mode}
    require(not pending or pending == receipt, "Docker 续跑收据与重新计算的配置不同。")
    if not pending:
        atomic(PENDING_RUNSC, json.dumps(receipt, sort_keys=True).encode())
    atomic(DOCKER_CONFIG, staged, mode)
    reload_runsc(receipt, pid)


def docker_action(args):
    if args.apply:
        with lock("docker-bootstrap.lock"):
            saved = json.loads(args.plan.read_bytes())
            require(docker_plan(args.offline, args.dependency_dir, args.release) == saved, "Docker 安装计划已变化，请重新查看。")
            install_packages(saved["packages"], args.dependency_dir, args.release)
            if saved["start_docker"]:
                run(["systemctl", "start", "docker.service"], timeout=90)
            if "runsc" not in runtime_map() or os.path.lexists(PENDING_RUNSC):
                require(not args.offline or GVISOR_DIR.exists() or args.dependency_dir, "离线安装未准备 gVisor。")
                register_runsc(args.dependency_dir)
            local_docker("compose", "version")
        return
    plan = docker_plan(args.offline, args.dependency_dir, args.release)
    if args.plan:
        with args.plan.open("x") as file:
            json.dump(plan, file)
    if not any((plan["packages"], plan["start_docker"], plan["ensure_runsc"])):
        print("可用。Docker Engine、Compose v2 和 runsc 已就绪。")
    elif args.check:
        print("确认后可自动补齐。实际缺项如下。")
    if plan["packages"]:
        print(("从已校验的离线依赖包安装：" if args.dependency_dir else "将从系统签名软件源安装：") + " ".join(plan["packages"]))
    if plan["start_docker"]:
        print("将启动本机 docker.service。")
    if plan["ensure_runsc"]:
        if plan.get("resume_runsc"):
            print("确认后继续本向导已记录的 runsc 注册，并在同一 Docker 进程上完成 reload。")
        else:
            print(f"缺少已生效的 runsc 时，准备 gVisor {GVISOR_RELEASE}，仅增加 {DOCKER_CONFIG} 中的 runsc 并 reload Docker。")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", choices=["docker"])
    parser.add_argument("--plan", type=Path)
    parser.add_argument("--offline", action="store_true")
    parser.add_argument("--dependency-dir", type=Path)
    parser.add_argument("--release")
    action = parser.add_mutually_exclusive_group()
    action.add_argument("--apply", action="store_true")
    action.add_argument("--check", action="store_true")
    args = parser.parse_args()
    if not args.check and not args.plan:
        parser.error("--plan is required outside --check")
    if args.dependency_dir and not args.offline:
        parser.error("A dependency bundle requires offline mode")
    os.umask(0o077)
    docker_action(args)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, Refused) as error:
        print(f"GoldenHoop：{error}", file=sys.stderr)
        sys.exit(1)
