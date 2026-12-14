"""Fetch pinned release inputs for the standalone installer using the host curl."""

from concurrent.futures import ThreadPoolExecutor, as_completed
from contextlib import contextmanager
from dataclasses import dataclass
import fcntl
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import threading
import time
from urllib.parse import urlsplit


MAX_BYTES = 2**31
SAMPLE = 32 * 1024
PARALLEL_AT = 8 * 1024**2
WORKERS = 4
RETRY_DELAYS = (1, 2, 4)
STALL_SECONDS = 45
PROTOCOLS = ((), ("--http1.1", "-4"), ("--http1.1", "-6"))


class DownloadError(RuntimeError):
    pass


class TransferError(DownloadError):
    """Another attempt, transport or mirror may succeed."""


def message(text):
    print(text, file=sys.stderr, flush=True)


def mirrors(value):
    roots = []
    for raw in value.splitlines():
        if not raw:
            continue
        url = urlsplit(raw)
        if (url.scheme != "https" or not url.hostname or url.username is not None
                or url.query or url.fragment or url.port == 0 or not re.fullmatch(r"https://[a-zA-Z0-9._~:/%+\[\]-]+", raw)):
            raise DownloadError("镜像地址必须以 https:// 开头，不能含凭据、查询参数或片段。")
        root = raw.rstrip("/")
        if root not in roots:
            roots.append(root)
    if len(roots) > 8:
        raise DownloadError("最多可配置 8 个镜像源。")
    return roots


def checksum(path, algorithm):
    digest = hashlib.new(algorithm)
    with path.open("rb") as stream:
        for data in iter(lambda: stream.read(1024**2), b""):
            digest.update(data)
    return digest.hexdigest()


def private_directory(path):
    path.mkdir(mode=0o700, exist_ok=True)
    info = path.lstat()
    if (path.resolve() != path or info.st_uid != os.geteuid()
            or not stat.S_ISDIR(info.st_mode) or info.st_mode & 0o077):
        raise DownloadError(f"下载缓存必须是当前用户独占的目录：{path}")


def size(path):
    try:
        info = path.lstat()
    except FileNotFoundError:
        return 0
    if not stat.S_ISREG(info.st_mode) or info.st_uid != os.geteuid() or info.st_nlink != 1:
        raise DownloadError(f"发现不安全的缓存文件：{path}")
    return info.st_size


def cache_root():
    return Path("/var/cache/goldenhoop") if os.geteuid() == 0 else Path.home() / ".goldenhoop-cache"


@contextmanager
def cache_location(version, name):
    if not re.fullmatch(r"[0-9A-Za-z][0-9A-Za-z.-]*", version) or not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.-]*", name):
        raise DownloadError("缓存版本或文件名无效。")
    base = cache_root()
    folder = base / version
    for directory in (base, folder):
        private_directory(directory)
    # A per-asset lock is shared across wizard processes and released on exit.
    lock = folder / (name + ".lock")
    size(lock)
    fd = os.open(lock, os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o600)
    try:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            message(f"正在等待另一安装进程完成 {name}。")
            fcntl.flock(fd, fcntl.LOCK_EX)
        yield folder / name
    finally:
        os.close(fd)


@dataclass(frozen=True)
class Source:
    url: str
    total: int
    ranged: bool
    speed: float
    protocol: int


def response(stream):
    # Redirects and proxy tunnels can each emit a separate header block.
    while True:
        line = stream.readline(4096)
        match = re.match(rb"HTTP/\S+ (\d{3})", line)
        if not match:
            raise TransferError("未收到有效的 HTTP 响应。")
        code = int(match[1])
        headers = http.client.parse_headers(stream)
        if code in (200, 206) and b"connection established" not in line.lower():
            return code, headers
        if not (100 <= code < 200 or 300 <= code < 400 or b"connection established" in line.lower()):
            raise TransferError(f"HTTP {code}")


@contextmanager
def request(url, byte_range, protocol, probe=False):
    command = ["curl", "-q", "--globoff", "--silent", "--fail", "--location", "--max-redirs", "8",
               "--proto", "=https", "--proto-redir", "=https", "--connect-timeout", "10",
               "--speed-time", str(STALL_SECONDS), "--speed-limit", "1", "--dump-header", "-",
               "--header", "Accept-Encoding: identity", *PROTOCOLS[protocol]]
    if url.startswith("https://api.github.com/") and "/releases/assets/" in url:
        command.extend(["--header", "Accept: application/octet-stream"])
    if probe:
        command.extend(["--max-time", "15"])
    if byte_range:
        command.extend(["--range", f"{byte_range[0]}-{byte_range[1]}"])
    # Never print curl stderr or redirected URLs: release URLs may be signed.
    with subprocess.Popen([*command, url], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                          stdin=subprocess.DEVNULL) as child:
        try:
            code, headers = response(child.stdout)
            if headers.get("Content-Encoding", "identity").lower() != "identity":
                raise TransferError("下载源改变了文件编码。")
            length = int(headers.get("Content-Length", "0"))
            if not 0 <= length < MAX_BYTES:
                raise TransferError("下载文件大小超出限制。")
            if code == 206:
                match = re.fullmatch(r"bytes (\d+)-(\d+)/(\d+)", headers.get("Content-Range", ""))
                if not byte_range or not match:
                    raise TransferError("分片响应缺少有效范围。")
                start, end, total = map(int, match.groups())
                if not (0 <= start <= end < total < MAX_BYTES and start == byte_range[0]
                        and end == min(byte_range[1], total - 1) and length in (0, end - start + 1)):
                    raise TransferError("返回的分片范围与请求不符。")
            else:
                total = length
            yield child.stdout, code, total
            if not probe and child.wait() != 0:
                raise TransferError(f"curl {child.returncode}")
        except (ValueError, http.client.HTTPException) as error:
            raise TransferError("下载源返回了无效的响应头。") from error
        finally:
            if child.poll() is None:
                child.terminate()


def probe_source(url):
    for protocol in range(len(PROTOCOLS)):
        started = time.monotonic()
        try:
            with request(url, (0, SAMPLE - 1), protocol, probe=True) as (stream, code, total):
                sample = stream.read(min(total or SAMPLE, SAMPLE))
                if not sample:
                    continue
                elapsed = max(time.monotonic() - started, 0.001)
                return Source(url, total, code == 206, len(sample) / elapsed, protocol)
        except TransferError:
            continue
    return None


def github_asset(url, expected):
    # A second official entry point can serve the pinned asset when the
    # browser redirect is blocked. Never follow a URL supplied by metadata.
    match = re.fullmatch(r"https://github\.com/(mark0-cn/GoldenHoop|k3s-io/k3s)/releases/download/([^/]+)/([^/]+)", url)
    if not match:
        return None
    repo, tag, name = match.groups()
    prefix = "https://api.github.com/repos/" + repo + "/releases/"
    try:
        with request(prefix + "tags/" + tag, None, 0, probe=True) as (stream, _, _):
            metadata = json.loads(stream.read(2**20))
        for asset in metadata["assets"]:
            if (asset["name"] == name and type(asset["id"]) is int and asset["id"] > 0
                    and asset.get("digest") in (None, "sha256:" + expected)):
                return prefix + "assets/" + str(asset["id"])
    except (KeyError, TypeError, ValueError, TransferError):
        return None
    return None


def source_list(urls, expected):
    with ThreadPoolExecutor(max_workers=4) as pool:
        api = pool.submit(github_asset, urls[-1], expected)
        probes = [pool.submit(probe_source, url) for url in urls]
        alternate = api.result()
        if alternate and alternate not in urls:
            urls.append(alternate)
            probes.append(pool.submit(probe_source, alternate))
        found = [probe.result() for probe in probes]
    for url, source in zip(urls, found):
        host = urlsplit(url).netloc
        if source:
            message(f"  {host}  {source.speed / 1024:.0f} KiB/s")
        else:
            message(f"  {host}  暂时无法连接")
    return sorted((s for s in found if s), key=lambda s: s.speed, reverse=True)


class Progress:
    def __init__(self, name, total, saved):
        self.name = name
        self.total = total
        self.saved = self.done = saved
        self.start = self.last = time.monotonic()
        self.lock = threading.Lock()
        if saved:
            message(f"继续下载 {name}，已保留 {saved / 1048576:.1f} MiB。")

    def add(self, count, final=False):
        with self.lock:
            self.done += count
            now = time.monotonic()
            if not final and now - self.last < (0.5 if sys.stderr.isatty() else 5):
                return
            self.last = now
            speed = max(0, self.done - self.saved) / max(0.001, now - self.start)
            line = f"{self.name}  {self.done / 1048576:.1f} MiB"
            if self.total:
                line += f" / {self.total / 1048576:.1f} MiB  {self.done * 100 / self.total:.1f}%"
            line += f"  {speed / 1024:.0f} KiB/s"
            if speed and self.total and not final:
                line += f"  预计剩余 {max(0, self.total - self.done) / speed:.0f} s"
            if sys.stderr.isatty():
                print("\r\033[K" + line, file=sys.stderr, end="\n" if final else "", flush=True)
            else:
                message(line)


def transfer(source, path, begin, end, progress, stop):
    for attempt in range(len(RETRY_DELAYS) + 1):
        saved = size(path)
        start = begin + saved if source.ranged else 0
        if end and start == end:
            return
        if stop.is_set():
            raise TransferError("下载已暂停。")
        # curl uses Happy Eyeballs by default. Retry HTTP/2 or connection failures
        # with HTTP/1.1 on each address family, then retry the original transport.
        protocol = (source.protocol + attempt) % len(PROTOCOLS)
        bounds = (start, end - 1) if source.ranged else None
        try:
            with request(source.url, bounds, protocol) as (stream, code, total):
                if total != source.total or source.ranged != (code == 206):
                    raise TransferError("下载期间文件大小或分片支持发生变化。")
                if not source.ranged:
                    progress.add(-saved)
                pos = start
                with path.open("ab" if source.ranged else "wb", buffering=0) as dest:
                    while data := stream.read1(128 * 1024):
                        if stop.is_set():
                            raise TransferError("下载已暂停。")
                        pos += len(data)
                        if pos >= MAX_BYTES or (end and pos > end):
                            raise TransferError("响应内容超出文件范围。")
                        if dest.write(data) != len(data):
                            raise OSError("缓存写入不完整。")
                        progress.add(len(data))
            if pos == 0 or (end and pos != end):
                raise TransferError("连接提前关闭。")
            return
        except TransferError as error:
            if attempt == len(RETRY_DELAYS) or stop.is_set():
                raise
            message(f"下载中断，正在重试 {path.name}（{attempt + 1}/3）  {error}")
            stop.wait(RETRY_DELAYS[attempt])


def fetch_parts(source, folder, name):
    count = WORKERS if source.ranged and source.total >= PARALLEL_AT else 1
    spans = []
    for i in range(count):
        begin = source.total * i // count
        end = source.total * (i + 1) // count
        path = folder / f"{begin}-{end}.part"
        if not source.ranged:
            # A plain 200 response must never be appended to a ranged prefix.
            path = folder / "full.part"
        if size(path) > end - begin or (not source.ranged and path.exists()):
            path.unlink()
        spans.append((path, begin, end))
    progress = Progress(name, source.total, sum(size(p) for p, _, _ in spans))
    stop = threading.Event()
    with ThreadPoolExecutor(max_workers=count) as pool:
        tasks = [pool.submit(transfer, source, *span, progress, stop) for span in spans]
        try:
            for task in as_completed(tasks):
                task.result()
        finally:
            stop.set()
    progress.add(0, final=True)
    return [p for p, _, _ in spans], progress.saved


def join_parts(parts, cache, algorithm, expected):
    digest = hashlib.new(algorithm)
    staged = cache.with_name(cache.name + ".pending")
    if os.path.lexists(staged):
        size(staged)
        staged.unlink()
    try:
        with staged.open("xb") as out:
            for part in parts:
                with part.open("rb") as raw:
                    for data in iter(lambda: raw.read(1024**2), b""):
                        out.write(data)
                        digest.update(data)
            out.flush()
            os.fsync(out.fileno())
        if digest.hexdigest() != expected:
            raise TransferError("文件摘要与发行清单不匹配。")
        staged.replace(cache)
    finally:
        staged.unlink(missing_ok=True)


def retrieve(cache, urls, algorithm, expected):
    if size(cache) and checksum(cache, algorithm) == expected:
        message(f"复用已校验缓存  {cache.name}")
        return
    folder = cache.parent / (cache.name + "." + expected + ".parts")
    private_directory(folder)
    sources = source_list(urls, expected)
    for source in sources:
        message(f"下载 {cache.name}  {urlsplit(source.url).netloc}")
        if not source.ranged:
            message("此下载源不支持分片，将用单个连接从头下载。")
        # If a failed source supplied a bad prefix, give the next source one
        # clean attempt even when it is the only remaining mirror.
        while True:
            try:
                parts, resumed = fetch_parts(source, folder, cache.name)
            except TransferError as error:
                message(f"下载源暂不可用  {error}")
                break
            try:
                join_parts(parts, cache, algorithm, expected)
            except TransferError as error:
                message(f"{cache.name}  {error}")
                for part in parts:
                    part.unlink()
                if resumed:
                    continue
                break
            shutil.rmtree(folder)
            return
    raise DownloadError(f"{cache.name} 下载失败。已保留可续传的分片。可重试、配置镜像源或选择离线包。")


def candidates(url, version, name):
    urls = [f"{base}/v{version}/{name}" for base in mirrors(os.environ.get("GOLDENHOOP_MIRRORS", ""))]
    return [candidate for candidate in urls if candidate != url] + [url]


def download(url, target, expected, algorithm="sha256"):
    if (algorithm not in ("sha256", "sha512") or len(expected) != hashlib.new(algorithm).digest_size * 2
            or not re.fullmatch("[a-f0-9]+", expected)):
        raise DownloadError("下载文件缺少可信摘要。")
    version = os.environ.get("GOLDENHOOP_INSTALL_VERSION", "upstream")
    name = target.name
    urls = candidates(url, version, name)
    with cache_location(version, name) as cache:
        retrieve(cache, urls, algorithm, expected)
        with tempfile.NamedTemporaryFile(dir=target.parent, delete=False) as tmp:
            staged = Path(tmp.name)
            try:
                with cache.open("rb") as raw:
                    shutil.copyfileobj(raw, tmp, 1024**2)
                tmp.flush()
                if checksum(staged, algorithm) != expected:
                    raise DownloadError("复制后的文件摘要不符。")
                staged.replace(target)
            finally:
                staged.unlink(missing_ok=True)


if __name__ == "__main__":
    os.umask(0o077)
    try:
        if sys.argv[1] == "--check-mirrors":
            mirrors(os.environ.get("GOLDENHOOP_MIRRORS", ""))
        elif sys.argv[1] == "--probe":
            url, digest = sys.argv[2:]
            urls = candidates(url, os.environ["GOLDENHOOP_INSTALL_VERSION"], url.rsplit("/", 1)[1])
            if not source_list(urls, digest):
                raise DownloadError("无法连接任何下载源。")
        else:
            url, dest, digest = sys.argv[1:]
            download(url, Path(dest), digest)
    except KeyboardInterrupt:
        message("下载已暂停，重新运行向导可继续。")
        sys.exit(130)
    except (DownloadError, OSError, ValueError) as error:
        sys.exit(f"GoldenHoop：{error}")
