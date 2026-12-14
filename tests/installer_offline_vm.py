"""Boot the offline dependency and release acceptance on a disposable QEMU VM."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import tempfile
import time


SOURCES = ("installer_offline_vm_guest.py", "installer_bootstrap_contract.py",
           "kubernetes_runtime_policy_contract.py")
SIGNAL = "GOLDENHOOP_OFFLINE_RESULT "


def sha(path):
    h = hashlib.sha256()
    with path.open("rb") as file:
        for block in iter(lambda: file.read(1024**2), b""):
            h.update(block)
    return h.hexdigest()


def checked_inputs(args):
    assert re.fullmatch(r"[0-9a-f]{64}", args.image_sha256) and sha(args.image) == args.image_sha256
    assert re.fullmatch(r"[0-9a-f]{64}", args.dependency_sha256) and sha(args.dependencies) == args.dependency_sha256
    assert re.fullmatch(r"[0-9a-f]{64}", args.release_sha256) and sha(args.release) == args.release_sha256
    assert re.fullmatch(r"[0-9a-f]{64}", args.entry_sha256) and sha(args.entry) == args.entry_sha256
    assert re.fullmatch(r"goldenhoop-deps-ubuntu-[0-9.]+-amd64-(?:docker|k3s|both)-[0-9a-z.-]+\.tar\.gz", args.dependency_name)
    assert not args.output.exists() and not args.output.with_suffix(".console.txt").exists()


def cmd(*args, **kw):
    return subprocess.run(args, stdin=subprocess.DEVNULL, check=True, timeout=kw.pop("timeout", 90), **kw)


def vm(args, root):
    media = root / "payload"
    media.mkdir()
    sources = Path(__file__).resolve().parent
    for filename in SOURCES:
        shutil.copy(sources / filename, media / filename)
    for src, dest in ((args.entry, "goldenhoop-install.sh"), (args.release, "release.tar.gz"),
                      (args.dependencies, args.dependency_name)):
        shutil.copyfile(src, media / dest)
    payload = root / "goldenhoop.iso"
    cmd("genisoimage", "-quiet", "-iso-level", "3", "-R", "-V", "GHOFMEDIA", "-o", payload, media, timeout=240)
    access = "/srv/goldenhoop-fixture"
    script = ("set -euo pipefail\numask 077\nexec </dev/null >/var/log/goldenhoop-offline-fixture.log 2>&1\n"
              f"install -d {access}\n"
              f"mount -o ro,nosuid,nodev LABEL=GHOFMEDIA {access}\n"
              + shlex.join(["python3", "-B", access + "/installer_offline_vm_guest.py", args.mode, access,
                            access + "/release.tar.gz", access + "/" + args.dependency_name, args.dependency_sha256]))
    user = root / "user-data"
    user.write_text("#cloud-config\n" + json.dumps({"ssh_pwauth": False, "disable_root": True,
        "ssh": {"emit_keys_to_console": False}, "package_update": False, "package_upgrade": False,
        "runcmd": [["/bin/bash", "-c", script]], "power_state": {"mode": "poweroff", "timeout": 15}}))
    meta = root / "meta-data"
    meta.write_text("instance-id: goldenhoop-offline-fixture\nlocal-hostname: gh-offline-fixture\n")
    seed = root / "seed.iso"
    mac = "52:54:00:02:00:15"
    network = root / "network-config"
    network.write_text(json.dumps({"version": 2, "ethernets": {"fixture": {
        "match": {"macaddress": mac}, "dhcp4": False, "dhcp6": False, "accept-ra": False,
        "addresses": ["10.0.2.15/24"], "routes": [{"to": "default", "via": "10.0.2.2"}],
    }}}) + "\n")
    cmd("cloud-localds", "--network-config", network, seed, user, meta)
    disk = root / "guest.qcow2"
    source = args.image.resolve(strict=True)
    formats = json.loads(cmd("qemu-img", "info", "--output=json", source, capture_output=True).stdout)
    assert formats["format"] in {"qcow2", "raw"} and "backing-filename" not in formats
    cmd("qemu-img", "create", "-q", "-f", "qcow2", "-F", formats["format"], "-b", source, disk, "28G")
    firmware = Path("/usr/share/OVMF")
    code, template = firmware / "OVMF_CODE_4M.fd", firmware / "OVMF_VARS_4M.fd"
    assert code.is_file() and template.is_file()
    variables = root / "nvram.fd"
    shutil.copyfile(template, variables)
    console = root / "console.txt"
    qemu = ["qemu-system-x86_64", "-enable-kvm", "-cpu", "host", "-smp", "4", "-m", "6144",
            "-display", "none", "-monitor", "none", "-serial", "file:" + str(console), "-no-reboot",
            "-netdev", "user,id=offline,restrict=on,ipv6=off", "-device", f"virtio-net-pci,netdev=offline,mac={mac}",
            "-drive", f"if=pflash,unit=0,format=raw,readonly=on,file={code}",
            "-drive", f"if=pflash,unit=1,format=raw,file={variables}",
            "-drive", f"file={disk},if=virtio,format=qcow2", "-drive", f"file={seed},format=raw,media=cdrom,readonly=on",
            "-drive", f"file={payload},format=raw,media=cdrom,readonly=on"]
    with (root / "qemu-errors.txt").open("wb") as errors:
        proc = subprocess.Popen(qemu, stdin=subprocess.DEVNULL, stdout=errors, stderr=errors)
        try:
            end = time.monotonic() + args.timeout
            while proc.poll() is None and time.monotonic() < end:
                time.sleep(1)
            assert proc.poll() == 0, "Offline VM did not shut down normally."
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait(timeout=5)
            if console.is_file():
                shutil.copyfile(console, args.output.with_suffix(".console.txt"))
        guest_env = {**os.environ, "LIBGUESTFS_BACKEND": "direct"}
        def guest_file(name):
            result = subprocess.run(["virt-cat", "-a", disk, "/var/log/" + name], capture_output=True,
                                    env=guest_env, timeout=100)
            return result.stdout if result.returncode == 0 else b""

        log = guest_file("goldenhoop-offline-fixture.log") or guest_file("cloud-init-output.log")
        secrets = re.compile(r"password|authorization|private key|s3secretkey|access token|postgres(?:ql)?://", re.I)
        redacted = "\n".join(x for x in log.decode(errors="replace").splitlines() if not secrets.search(x))
        args.output.with_suffix(".guest.txt").write_text(redacted[-65000:] + "\n", encoding="utf-8")
        recorded = guest_file("goldenhoop-offline-fixture.json")
        assert recorded, "Offline guest did not write its receipt"
        report = json.loads(recorded)
        assert report["mode"] == args.mode and report["archive_sha256"] == args.dependency_sha256
        report.update(entry_sha256=args.entry_sha256, release_sha256=args.release_sha256, vm_image_sha256=args.image_sha256,
                      network="qemu-user-restrict-ipv4")
        args.output.write_text(json.dumps(report, indent=2) + "\n")
        assert report["result"] == "passed"


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("mode", choices=("docker", "k3s", "both"))
    for name in ("image", "entry", "release", "dependencies", "output"):
        p.add_argument("--" + name, required=True, type=Path)
    for name in ("image", "entry", "release", "dependency"):
        p.add_argument("--" + name + "-sha256", required=True)
    p.add_argument("--dependency-name", required=True)
    p.add_argument("--timeout", type=int, default=2100)
    args = p.parse_args()
    assert os.environ.get("GITHUB_ACTIONS") == "true" and os.environ.get("GH_TEST_RUNNER") == "github-hosted"
    assert Path("/dev/kvm").is_char_device()
    checked_inputs(args)
    with tempfile.TemporaryDirectory(prefix="gh-offline-vm-") as temp:
        vm(args, Path(temp))


if __name__ == "__main__":
    main()
