"""Offline Cargo sources for workspace images that predate sparse registries.

This module is sent as a workload and runs only in the selected project.
"""
import concurrent.futures
import hashlib
import json
from pathlib import Path
import re
import shutil
import tarfile
import tempfile
import tomllib
import urllib.request


def prepare(item):
    name, version = item["name"], item["version"]
    if not re.fullmatch("[A-Za-z0-9_-]+", name) or not re.fullmatch(r"[0-9][0-9A-Za-z.+-]*", version):
        raise ValueError("Invalid package name or version")
    digest = item["checksum"]
    if not re.fullmatch("[a-f0-9]{64}", digest):
        raise ValueError("Cargo.lock is missing a SHA-256 checksum")
    folder = f"{name}-{version}"
    destination = cache / folder
    if (destination / ".cargo-checksum.json").is_file():
        receipt = json.loads((destination / ".cargo-checksum.json").read_bytes())
        if receipt["package"] == digest:
            return
    with tempfile.TemporaryDirectory(dir=cache) as stage:
        url = f"https://static.crates.io/crates/{name}/{folder}.crate"
        with urllib.request.urlopen(url, timeout=60) as response:
            data = response.read(16777217)
        if len(data) > 16777216 or hashlib.sha256(data).hexdigest() != digest:
            raise ValueError("Locked crate checksum mismatch or size limit exceeded")
        source = Path(stage, "source.crate")
        source.write_bytes(data)
        files, size = {}, 0
        with tarfile.open(source, "r:gz") as package:
            for entry in package:
                parts = entry.name.split("/")
                if parts[0] != folder or any(p in ("", ".", "..") for p in parts[1:]):
                    raise ValueError("Invalid crate path")
                if entry.isdir():
                    continue
                size += entry.size
                if not entry.isfile() or size > 128 * 1024 * 1024 or len(parts) < 2:
                    raise ValueError("Unsupported crate member or uncompressed size limit")
                target = Path(stage, *parts)
                target.parent.mkdir(parents=True, exist_ok=True)
                with package.extractfile(entry) as f, target.open("xb") as out:
                    shutil.copyfileobj(f, out)
                if entry.mode & 0o111:
                    target.chmod(0o755)
                files["/".join(parts[1:])] = hashlib.sha256(target.read_bytes()).hexdigest()
        root = Path(stage, folder)
        (root / ".cargo-checksum.json").write_text(json.dumps({"files": files, "package": digest}))
        root.rename(destination)


if __name__ == "__main__":
    lock = tomllib.loads(Path("Cargo.lock").read_text())
    packages = [p for p in lock["package"] if "source" in p]
    if any(p["source"] != "registry+https://github.com/rust-lang/crates.io-index" for p in packages):
        raise ValueError("Only locked crates.io packages can be fetched")
    cache = Path("/workspace/.dev-cache/vendor")
    cache.mkdir(exist_ok=True, parents=True)
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        list(pool.map(prepare, packages))
    print("Verified", len(packages), "locked dependencies")
