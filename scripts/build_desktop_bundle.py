"""Package the already exercised native desktop guest and host tools; no network or rebuild."""
import argparse
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile

from release_version import ROOT, SHA, parse, require


def encode(value):
    return (json.dumps(value, sort_keys=True, indent=2) + "\n").encode("utf-8")


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def elf(path):
    with path.open("rb") as stream:
        h = stream.read(20)
    require(len(h) == 20 and h[:6] == b"\x7fELF\x02\x01" and h[18:20] == b">\0",
            f"expected x86-64 ELF: {path}")


def check_upstream(pins, inputs, archive):
    require(digest(archive) == pins["firecracker"]["sha256"], "wrong upstream Firecracker archive")
    require(inputs["kernel"].stat().st_size == pins["kernel"]["size"]
            and digest(inputs["kernel"]) == pins["kernel"]["sha256"], "wrong upstream kernel")
    with tarfile.open(archive, "r:gz") as tar:
        for name in ("firecracker", "jailer"):
            expected = f"{name}-v{pins['firecracker']['version']}-x86_64"
            members = [m for m in tar if m.name.split("/")[-1] == expected]
            require(len(members) == 1 and members[0].isfile(), f"upstream {name} missing")
            with tar.extractfile(members[0]) as entry:
                require(digest(inputs[name]) == hashlib.file_digest(entry, "sha256").hexdigest(),
                        f"{name} differs from pinned upstream release")


def verify_launcher(data):
    # A cached disk from a previous revision can boot successfully yet start a
    # probe editor before the user connects. Bind the launcher to this checkout.
    require(data == (ROOT / "images/microvm/desktop/desktop.py").read_bytes(),
            "desktop launcher differs from the reviewed source; rebuild the guest image")


def packages(rootfs):
    # Read directly from the exact offline disk to be shipped, not a running container.
    def debug(command):
        return subprocess.run(["debugfs", "-R", command, str(rootfs)], check=True, stdout=subprocess.PIPE,
                              stderr=subprocess.DEVNULL, timeout=45).stdout
    for paths in (("/usr/local/bin/goldenhoop-desktop",), ("/usr/local/bin/goldenhoop-agent",),
                  ("/sbin/goldenhoop-init", "/usr/sbin/goldenhoop-init")):
        require(any(b"Type: regular" in debug("stat " + path) for path in paths), f"desktop disk lacks {paths[0]}")
    verify_launcher(debug("cat /usr/local/bin/goldenhoop-desktop"))
    raw = debug("cat /var/lib/dpkg/status").decode()
    rows = []
    for stanza in raw.split("\n\n"):
        fields = dict(line.split(": ", 1) for line in stanza.splitlines()
                      if line and not line.startswith((" ", "\t")) and ": " in line)
        if fields.get("Status") == "install ok installed":
            rows.append({k.lower():fields[k] for k in ("Package", "Architecture", "Version")})
    require({"mousepad", "xfdesktop4", "xfwm4", "x11vnc", "chromium", "firefox-esr"} <= {r["package"] for r in rows},
            "missing Xfce desktop packages")
    return sorted(rows, key=lambda r:(r["package"], r["architecture"]))


def build(args):
    parse(args.version)
    require(SHA.fullmatch(args.revision), "expected full lower-case source commit")
    inputs = {k:getattr(args, k).resolve(strict=True) for k in
              ("control", "cli", "supervisor", "firecracker", "jailer", "kernel", "rootfs", "viewer")}
    for name in ("control", "cli", "supervisor", "firecracker", "jailer", "kernel"):
        elf(inputs[name])
    for name in ("control", "cli", "supervisor"):
        value = subprocess.check_output([str(inputs[name]), "--version"], text=True, timeout=15)
        require(value.strip().split()[-1:] == [args.version], f"{name}: different product version")
    pins = json.loads((ROOT / "images/microvm/upstream.json").read_bytes())
    check_upstream(pins, inputs, args.firecracker_archive or (inputs["firecracker"].parent / "firecracker.tgz"))
    require(digest(inputs["viewer"]) == "b2f53eb00e7ec13b3c5112e66042d7a3ae49ab4b44fd341e33a294a4f6fc110e",
            "unexpected noVNC offline asset bundle")
    deps = {"upstream":pins, "novnc":"1.7.0", "guest_packages":packages(inputs["rootfs"]),
            "host":{"architecture":"linux/amd64", "python":">=3.10", "systemd":">=254",
                    "requires":["KVM", "unified cgroup v2", "same host and boot"],
                    "docker":"only for the optional combined worker"}}
    src = ROOT / "packaging/desktop"
    # Explicit ASCII member list, regular files only. The installer uses the same allowlist.
    files = {"bin/goldenhoopd":inputs["control"], "bin/goldenhoop":inputs["cli"],
             "bin/goldenhoop-firecracker":inputs["supervisor"], "boot/firecracker":inputs["firecracker"],
             "boot/jailer":inputs["jailer"], "boot/kernel":inputs["kernel"], "boot/rootfs.ext4":inputs["rootfs"],
             "viewer.json":inputs["viewer"], "config/policy.json":src/"policy.json", "LICENSE":ROOT/"LICENSE", "USAGE.txt":src/"USAGE.txt",
             "config/firecracker-instance.service":ROOT/"packaging/systemd/goldenhoop-firecracker@.service",
             "dependencies.json":encode(deps), "install.sh":src/"install.sh", "desktopctl.py":src/"desktopctl.py"}
    # Reproducible bytes on Windows checkouts as well, for the POSIX launcher.
    files["install.sh"] = files["install.sh"].read_bytes().replace(b"\r\n", b"\n")
    return write_archive(args.output_dir, args.version, args.revision, files)


def write_archive(output_dir, version, revision, files):
    parse(version)
    require(SHA.fullmatch(revision), "invalid archive revision")
    files = dict(files)
    manifest = {"schema":1, "product":"goldenhoop-desktop", "platform":"linux-amd64",
                "version":version, "source_commit":revision, "files":{}}
    for name, payload in files.items():
        data = isinstance(payload, bytes)
        manifest["files"][name] = {"size":len(payload) if data else payload.stat().st_size,
                                   "sha256":hashlib.sha256(payload).hexdigest() if data else digest(payload)}
    files["manifest.json"] = encode(manifest)
    output_dir.mkdir(parents=True, exist_ok=True)
    output = output_dir / f"goldenhoop-desktop-linux-amd64-{version}.tar.gz"
    with tempfile.NamedTemporaryFile(dir=output_dir, delete=False) as temp:
        staging = Path(temp.name)
    try:
        with staging.open("wb") as raw, gzip.GzipFile(fileobj=raw, filename="", mode="wb", mtime=0, compresslevel=3) as zipped:
            with tarfile.open(fileobj=zipped, mode="w|", format=tarfile.USTAR_FORMAT) as tar:
                for name, payload in sorted(files.items()):
                    entry = tarfile.TarInfo("goldenhoop-desktop/" + name)
                    entry.mode = 0o755 if name.startswith("bin/") or name in (
                        "install.sh", "desktopctl.py", "boot/jailer", "boot/firecracker") else 0o644
                    entry.size = len(payload) if isinstance(payload, bytes) else payload.stat().st_size
                    with io.BytesIO(payload) if isinstance(payload, bytes) else payload.open("rb") as stream:
                        tar.addfile(entry, stream)
        staging.chmod(0o644)
        os.link(staging, output)  # no partial archive and no overwriting an existing candidate
        return output
    finally:
        staging.unlink(missing_ok=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("version", "revision"):
        parser.add_argument("--" + key, required=True)
    for key in ("output-dir", "control", "cli", "supervisor", "firecracker", "jailer", "kernel", "rootfs", "viewer"):
        parser.add_argument("--" + key, required=True, type=Path)
    parser.add_argument("--firecracker-archive", type=Path, help="default: firecracker.tgz alongside Firecracker")
    print(build(parser.parse_args()))
