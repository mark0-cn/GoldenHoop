#!/usr/bin/env python3
"""Assemble pinned, offline control and relay OCI archives on a trusted Linux/amd64 builder.

No registry login, Docker socket, build-time credentials or private kubeconfigs
are used. Only reviewed executable paths, public assets and system libraries
are copied. Inputs are verified against an independently reviewed manifest.
"""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import re
import stat
import subprocess
import tarfile
import tempfile

OCI = "application/vnd.oci.image."
ARCH = "x86_64-linux-gnu"
CLIENT = re.compile(r"goldenhoop-(linux-x86_64|windows(?:-guest)?-x86_64)-([0-9a-f]{64})(\.exe)?")
REQUIRED = {"goldenhoopd", "goldenhoop-kube-operator", "viewer.json", "haproxy"}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as f:
        for block in iter(lambda: f.read(1024 * 1024), b""):
            h.update(block)
    return h.hexdigest()


def reviewed(folder):
    files = {}
    clients = set()
    manifest = folder / "SHA256SUMS"
    require(folder.is_dir() and not folder.is_symlink() and manifest.is_file()
            and not manifest.is_symlink() and manifest.stat().st_size <= 4096,
            "expected a local input directory and manifest")
    for line in manifest.read_text(encoding="ascii").splitlines():
        sha, name = line.split("  ", 1)
        match = CLIENT.fullmatch(name)
        require(name in REQUIRED or match, "unexpected file in shared image recipe")
        require(name not in files, "duplicate input")
        if match:
            arch, claimed, extension = match.groups()
            require(arch not in clients and claimed == sha, "inconsistent client publication")
            require(bool(extension) == arch.startswith("windows"), "wrong client extension")
            clients.add(arch)
        path = folder / name
        require(path.is_file() and not path.is_symlink() and 0 < path.stat().st_size <= 256 * 1024**2,
                "invalid input type or size")
        if os.name == "posix":
            require(not path.stat().st_mode & 0o022, "writable image input")
        require(digest(path) == sha, "input verification failed for " + name)
        files[name] = path
    require(REQUIRED <= files.keys(), "missing required binary or desktop viewer")
    return files


def dependencies(executables):
    """Inspect ELF headers without executing any of the supplied programs."""
    files = {}
    # glibc opens the unwinder lazily when HAProxy finishes a thread.
    # This dependency does not appear in the executable's DT_NEEDED list.
    unwinder = Path("/lib") / ARCH / "libgcc_s.so.1"
    real = unwinder.resolve(strict=True)
    require(real.is_relative_to("/usr/lib/" + ARCH) and real.stat().st_uid == 0
            and not real.stat().st_mode & 0o022, "untrusted GCC runtime")
    files[str(unwinder)] = real
    work = [*executables, real]
    env = {"LANG": "C", "PATH": "/usr/bin:/bin"}
    while work:
        exe = work.pop()
        meta = subprocess.check_output(["readelf", "-W", "-h", "-l", "-d", str(exe)], text=True, env=env)
        require(re.search(r"Machine:\s+Advanced Micro Devices X86-64", meta), "expected an AMD64 ELF")
        paths = re.findall(r"Requesting program interpreter: ([^\]]+)", meta)
        for lib in re.findall(r"\(NEEDED\)\s+Shared library: \[([^\]]+)\]", meta):
            require(re.fullmatch("[A-Za-z0-9_.+-]+", lib), "invalid ELF dependency")
            paths.append("/lib/" + ARCH + "/" + lib)
        for path in paths:
            require(path.startswith(("/lib64/", "/lib/" + ARCH + "/")), "unexpected interpreter")
            require(".." not in Path(path).parts, "unexpected library path")
            if path in files:
                continue
            src = Path(path).resolve(strict=True)
            require(src.is_relative_to("/usr/lib/" + ARCH) and src.is_file(), "untrusted system library")
            require(src.stat().st_uid == 0 and not src.stat().st_mode & 0o022, "writable system library")
            files[path] = src
            work.append(src)
    return files


def add(tf, name, data, mode=0o444):
    info = tarfile.TarInfo(name)
    info.mode = mode
    if isinstance(data, Path):
        info.size = data.stat().st_size
        with data.open("rb") as f:
            tf.addfile(info, f)
    else:
        info.size = len(data)
        tf.addfile(info, io.BytesIO(data))


def layer(files, path):
    libs = dependencies(f for f, mode in files.values() if mode & stat.S_IXUSR)
    files.update({p: (f, 0o555) for p, f in libs.items()})
    files["/etc/passwd"] = (b"goldenhoop:x:65532:65532::/:/bin/false\n", 0o444)
    files["/etc/group"] = (b"goldenhoop:x:65532:\n", 0o444)
    files["/etc/nsswitch.conf"] = (b"hosts: files dns\npasswd: files\ngroup: files\n", 0o444)
    with tarfile.open(path, "x", format=tarfile.GNU_FORMAT) as tf:
        for name, (data, mode) in sorted(files.items()):
            add(tf, name.lstrip("/"), data, mode)


def document(data):
    return json.dumps(data, sort_keys=True, separators=(",", ":")).encode("utf8")


def image(folder, repository, revision, entry, files):
    name = repository + ":" + revision[:16]
    with tempfile.TemporaryDirectory(dir=folder) as work:
        blob = Path(work) / "layer.tar"
        layer(files, blob)
        path = folder / (repository.split("/")[-1] + ".tar")
        with tarfile.open(path, "x") as tf:
            def obj(media, data):
                if isinstance(data, Path):
                    sha, size = digest(data), data.stat().st_size
                else:
                    sha, size = hashlib.sha256(data).hexdigest(), len(data)
                add(tf, "blobs/sha256/" + sha, data)
                return {"mediaType": OCI + media, "digest": "sha256:" + sha, "size": size}

            fs = obj("layer.v1.tar", blob)
            config = obj("config.v1+json", document({
                "architecture": "amd64", "os": "linux",
                "rootfs": {"type": "layers", "diff_ids": [fs["digest"]]},
                "config": {"Entrypoint": [entry], "User": "65532:65532",
                           "Env": ["PATH=/usr/local/bin:/usr/bin:/bin"], "StopSignal": "SIGINT",
                           "Labels": {"org.opencontainers.image.revision": revision}},
            }))
            ref = obj("manifest.v1+json", document({"schemaVersion": 2, "mediaType": OCI + "manifest.v1+json",
                                                   "config": config, "layers": [fs]}))
            ref["annotations"] = {"io.containerd.image.name": name,
                                  "org.opencontainers.image.ref.name": revision[:16]}
            add(tf, "oci-layout", document({"imageLayoutVersion": "1.0.0"}))
            add(tf, "index.json", document({"schemaVersion": 2, "mediaType": OCI + "index.v1+json",
                                            "manifests": [ref]}))
        return repository + "@" + ref["digest"]


def system_file(name):
    path = Path(name).resolve(strict=True)
    info = path.stat()
    require(path.is_file() and info.st_uid == 0 and not info.st_mode & 0o022,
            "expected a trusted system file")
    return path


def build(args):
    require(platform.system() == "Linux" and platform.machine() == "x86_64", "use an amd64 Linux builder")
    require(re.fullmatch("[a-f0-9]{40}", args.revision), "use a full source revision")
    require(re.fullmatch(r"[a-z0-9.-]+(?::[0-9]{1,5})?(/[a-z0-9]+(?:[._-][a-z0-9]+)*)+",
                         args.repository), "use registry/project")
    os.umask(0o077)
    inputs = reviewed(args.input)
    control = {"/usr/local/bin/" + n: (inputs[n], 0o555) for n in ("goldenhoopd", "goldenhoop-kube-operator")}
    for p in ("/bin/sh", "/usr/bin/install", "/usr/bin/cmp", "/usr/bin/find", "/usr/bin/mkdir", "/usr/bin/chmod"):
        control[p] = (system_file(p), 0o555)
    control["/etc/ssl/certs/ca-certificates.crt"] = (system_file("/etc/ssl/certs/ca-certificates.crt"), 0o444)
    control["/public/viewer.json"] = (inputs["viewer.json"], 0o444)
    for name in inputs.keys() - REQUIRED:
        control["/public/clients/" + name] = (inputs[name], 0o444)
    args.output.mkdir(mode=0o700)
    refs = {}
    for key, kind, exe, payload in [
        ("image", "control", "goldenhoopd", control),
        ("proxyImage", "transport", "haproxy", {"/usr/local/bin/haproxy": (inputs["haproxy"], 0o555)}),
    ]:
        refs[key] = image(args.output, args.repository + "/" + kind, args.revision,
                          "/usr/local/bin/" + exe, payload)
    (args.output / "images.json").write_bytes(document(refs))
    print(json.dumps(refs))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--repository", required=True)
    build(parser.parse_args())
