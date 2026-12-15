"""Consume an independently checksummed Ubuntu installer dependency bundle."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile


SHA = re.compile(r"[a-f0-9]{64}")
DEB = re.compile(r"[a-z0-9][a-z0-9.+-]*_[A-Za-z0-9.%+~:-]+_(?:amd64|all)\.deb")
SNAPSHOT = re.compile(r"20[0-9]{6}T[0-9]{6}Z")
ALLOWED = {"manifest.json", "Packages", "gvisor.tar.bz2"}
ROOT_NAMES = {
    "docker": {"docker.io", "docker-compose-v2", "jq", "openssl", "util-linux"},
    "k3s": {"openssl", "postgresql-client"},
    "both": {"docker.io", "docker-compose-v2", "jq", "openssl", "util-linux", "postgresql-client"},
}
K3S_INPUTS = {"k3s", "k3s-airgap-images-amd64.tar.zst", "postgres.oci.tar", "s3.oci.tar"}
MAX_ARCHIVE = 2**31


def need(ok, message):
    if not ok:
        raise ValueError(message)


def sha256(path):
    h = hashlib.sha256()
    with path.open("rb") as file:
        for chunk in iter(lambda: file.read(1024**2), b""):
            h.update(chunk)
    return h.hexdigest()


def ubuntu():
    values = dict(line.split("=", 1) for line in Path("/etc/os-release").read_text().splitlines() if "=" in line)
    need(values["ID"].strip('"') == "ubuntu", "依赖包用于 Ubuntu。")
    version = values["VERSION_ID"].strip('"')
    need(version in {"22.04", "24.04"}, "依赖包用于 Ubuntu 22.04 或 24.04。")
    return version


def filename(release, distro, mode):
    need(re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-(?:alpha|beta|rc)\.[1-9][0-9]*)?", release)
         and distro in {"22.04", "24.04"} and mode in ROOT_NAMES, "依赖包名称的发行版本、系统或模式不符。")
    return f"goldenhoop-deps-ubuntu-{distro}-amd64-{mode}-{release}.tar.gz"


def allowed(name):
    return name in ALLOWED | K3S_INPUTS or DEB.fullmatch(name) is not None


def apt_origin(obj, distro):
    """Validate either the original snapshot or an explicit signed archive receipt."""
    basic = {"format", "release", "ubuntu", "arch", "mode", "base_status_sha256", "files"}
    if not isinstance(obj, dict) or type(obj.get("format")) is not int:
        return False
    if obj["format"] == 1:
        return (set(obj) == basic | {"apt_snapshot"} and isinstance(obj["apt_snapshot"], str)
                and SNAPSHOT.fullmatch(obj["apt_snapshot"]) is not None)
    if obj["format"] != 2 or set(obj) != basic | {"apt_archive"}:
        return False
    source = obj["apt_archive"]
    suite = {"22.04": "jammy", "24.04": "noble"}.get(distro)
    if not suite or not isinstance(source, dict) or set(source) != {"base", "requested_snapshot", "inrelease_sha256"}:
        return False
    hashes = source["inrelease_sha256"]
    return (source["base"] == "https://archive.ubuntu.com/ubuntu/"
            and isinstance(source["requested_snapshot"], str) and SNAPSHOT.fullmatch(source["requested_snapshot"]) is not None
            and isinstance(hashes, dict) and set(hashes) == {suite, suite+"-updates", suite+"-security"}
            and all(isinstance(h, str) and SHA.fullmatch(h) for h in hashes.values()))


def read_manifest(path, release, distro):
    need(path.is_file() and path.stat().st_size <= 1024**2, "依赖包的清单缺失或超出大小限制。")
    obj = json.loads(path.read_bytes())
    need(apt_origin(obj, distro)
         and obj["release"] == release and obj["ubuntu"] == distro and obj["arch"] == "amd64"
         and obj["mode"] in ROOT_NAMES and SHA.fullmatch(obj["base_status_sha256"]), "依赖包对应的发行、系统、模式或来源不符。")
    files = obj["files"]
    need(isinstance(files, dict) and len(files) <= 512 and {"Packages", "gvisor.tar.bz2"} <= files.keys()
         and (files.keys() & K3S_INPUTS) == (K3S_INPUTS if obj["mode"] in {"k3s", "both"} else set()),
         "依赖包缺少计划所需的制品或包含其他模式。")
    for name, item in files.items():
        need(name != "manifest.json" and allowed(name) and set(item) == {"size", "sha256"}
             and type(item["size"]) is int and 0 < item["size"] < MAX_ARCHIVE and SHA.fullmatch(item["sha256"]),
             "依赖包包含未知文件或无效的制品摘要。")
    return obj


def unpack(archive, checksum, directory, release, distro):
    need(SHA.fullmatch(checksum), "需要可信的离线依赖包 SHA-256。")
    need(directory.is_dir() and not directory.is_symlink() and not any(directory.iterdir()), "需提供空的私有暂存目录。")
    if os.name == "posix":
        for path in (directory, directory.parent):
            info = path.lstat()
            need(path.resolve() == path.absolute() and stat.S_ISDIR(info.st_mode)
                 and info.st_uid == os.geteuid() and info.st_mode & 0o077 == 0, "暂存目录须为当前安装用户独占。")
    flags = os.O_RDONLY | getattr(os, "O_BINARY", 0) | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0)
    with os.fdopen(os.open(archive, flags), "rb") as original, tempfile.TemporaryFile(dir=directory.parent) as private:
        info = os.fstat(original.fileno())
        need(stat.S_ISREG(info.st_mode) and 0 < info.st_size <= MAX_ARCHIVE, "离线依赖包须为大小受限的普通文件。")
        size = 0
        digest = hashlib.sha256()
        for block in iter(lambda: original.read(1024**2), b""):
            size += len(block)
            need(size <= MAX_ARCHIVE, "离线依赖包超过大小限制。")
            digest.update(block)
            private.write(block)
        need(digest.hexdigest() == checksum, "离线依赖包与提供的可信 SHA-256 不符。")
        private.seek(0)
        return unseal(private, directory, release, distro)


def unseal(archive, directory, release, distro):
    with tarfile.open(fileobj=archive, mode="r|gz") as source:
        first = source.next()
        need(first and first.isfile() and first.name == "manifest.json" and first.size <= 1024**2,
             "离线依赖包须先提供清单。")
        with source.extractfile(first) as data, (directory / "manifest.json").open("xb") as manifest:
            shutil.copyfileobj(data, manifest)
        index = read_manifest(directory / "manifest.json", release, distro)
        expected = dict(index["files"])
        need(sum(item["size"] for item in expected.values()) <= MAX_ARCHIVE, "依赖包解开后超过大小限制。")
        for entry in iter(source.next, None):
            need(entry.isfile() and entry.name in expected, "依赖包包含未知、重复或非普通文件。")
            want = expected.pop(entry.name)
            need(want["size"] == entry.size, "依赖文件大小不符。")
            path = directory / entry.name
            with source.extractfile(entry) as data, path.open("xb") as dest:
                shutil.copyfileobj(data, dest)
            need(sha256(path) == want["sha256"], f"依赖文件摘要不符：{entry.name}")
        need(not expected, "依赖包不完整。")
    return index


def apt_environment(work, sources, status):
    for name in ("lists/partial", "cache/partial"):
        (work / name).mkdir(parents=True, exist_ok=True)
    for text in (str(work), str(status)):
        need(not re.search(r'[\x00-\x20"\\]', text), "APT 私有暂存路径不可包含空白或控制字符。")
    conf = work / "apt.conf"
    source = work / "sources.list"
    source.write_text(sources)
    conf.write_text(f'''Dir::Etc::main "-";
Dir::Etc::parts "-";
Dir::Etc::sourceparts "-";
Dir::Etc::sourcelist "{source}";
Dir::State::status "{status}";
Dir::State::lists "{work / 'lists'}";
Dir::Cache::archives "{work / 'cache'}";
Dir::Cache::pkgcache "";
Dir::Cache::srcpkgcache "";
APT::Architecture "amd64";
Acquire::Languages "none";
Acquire::Retries "2";
APT::Update::Error-Mode "any";
''')
    env = {k: v for k, v in os.environ.items() if k not in {"APT_CONFIG", "DPKG_ROOT", "DPKG_ADMINDIR"}}
    env.update(APT_CONFIG=str(conf), DEBIAN_FRONTEND="noninteractive", LC_ALL="C")
    return env


class AptFailure(ValueError):
    """Expose a bounded diagnosis, never raw package-manager stderr or proxy details."""

    def __init__(self, args, status, output):
        phase = ("update" if "update" in args else "resolve" if "-s" in args
                 else "download" if "--download-only" in args else "install")
        self.phase = phase
        operation = {"update": "刷新软件源索引", "resolve": "解析软件包依赖",
                     "download": "下载依赖包", "install": "安装依赖包"}[phase]
        self.transient = False
        if re.search(r"(?i)NO_PUBKEY|EXPKEYSIG|BADSIG|signatures?|not signed|hash sum mismatch|certificate verification|not valid yet|expired|unauthenticated|size mismatch", output):
            detail = "软件源或软件包校验未通过"
        elif re.search(r"(?i)temporary failure resolving|connection (?:failed|timed out|refused)|could not (?:resolve|connect)|timeout was reached", output):
            detail = "无法连接软件源"
            self.transient = True
        elif match := re.search(r"(?i)(?<!\d)(429|500|502|503|504)\s+(?:too many requests|bad gateway|service unavailable|gateway time-?out|internal server error)", output):
            detail = "软件源限流或返回服务错误" + " (HTTP " + match[1] + ")"
            self.transient = True
        elif match := re.search(r"(?m)^E: Unable to locate package ([a-z0-9][a-z0-9.+-]{0,99})$", output):
            detail = "当前软件源中没有所需软件包" + " " + match[1]
        elif "unmet dependencies" in output or "held broken packages" in output:
            detail = "软件包依赖冲突或需要移除已有软件包"
        else:
            detail = "请检查软件源索引、软件包选择和可用磁盘空间"
        super().__init__(f"APT {operation}失败（{status}）。{detail}。")


def apt(env, *args, timeout=420):
    try:
        result = subprocess.run(["apt-get", "-q", *args], env=env, stdin=subprocess.DEVNULL,
                                capture_output=True, text=True, errors="replace", timeout=timeout)
    except subprocess.TimeoutExpired:
        raise AptFailure(args, "timeout", "connection timed out") from None
    if result.returncode:
        raise AptFailure(args, result.returncode, result.stderr + "\n" + result.stdout)
    return result.stdout


def check_plan(text):
    need(not any(re.match(r"^(?:Remv |Inst \S+ \[)", line) for line in text.splitlines()),
         "APT 将删除或更新已有系统包，保留原主机配置。")


def install(directory, packages, release, scope, *, check_only=False):
    info = read_manifest(directory / "manifest.json", release, ubuntu())
    need(info["mode"] in {scope, "both"} and set(packages) <= ROOT_NAMES[scope],
         "此依赖包未涵盖所选安装路径。")
    if not packages:
        return
    with tempfile.TemporaryDirectory(prefix="apt-", dir=directory.parent) as temp:
        work = Path(temp)
        # The file source is private to this invocation. Its entire contents
        # were authenticated by the approved outer digest and per-file hashes.
        env = apt_environment(work, f"deb [trusted=yes arch=amd64] file:{directory} ./\n",
                              Path("/var/lib/dpkg/status"))
        for name in info["files"]:
            if DEB.fullmatch(name):
                os.link(directory / name, work / "cache" / name)
        apt(env, "update")
        opts = ["--no-download", "--no-remove", "--no-install-recommends", "install", *packages]
        check_plan(apt(env, "-s", *opts))
        if not check_only:
            apt(env, "-y", *opts)


def main():
    if len(sys.argv) == 4 and sys.argv[1] == "--name":
        print(filename(sys.argv[2], ubuntu(), sys.argv[3]))
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("sha256")
    parser.add_argument("destination", type=Path)
    parser.add_argument("release")
    args = parser.parse_args()
    os.umask(0o077)
    meta = unpack(args.archive, args.sha256, args.destination, args.release, ubuntu())
    print(f"已校验 Ubuntu {meta['ubuntu']} amd64 的 {meta['mode']} 依赖包。")


if __name__ == "__main__":
    try:
        main()
    except (OSError, TypeError, ValueError, KeyError, tarfile.TarError, subprocess.TimeoutExpired) as e:
        print(f"GoldenHoop 离线依赖：{e}", file=sys.stderr)
        sys.exit(1)
