"""Boot disposable raw and qcow2 disks and verify writable generations.

Uses a tiny self-contained BIOS guest, no user image, network, upload or catalog.
TCG is used only in this explicitly selected emulator test. Not a KVM gate.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def run(*args):
    return subprocess.run(args, check=True, capture_output=True, text=True, timeout=60).stdout


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def guest():
    # INT 13h reads sector two and increments its first byte on disk. A second
    # boot sees the previous boot's change only when the disk was retained.
    code = bytearray.fromhex(
        "fa 31 c0 8e d8 8e c0 8e d0 bc 00 7c fb "
        "bb 00 06 b8 01 02 b9 02 00 b6 00 cd 13 72 30 "
        "8a 07 50 fe 07 b8 01 03 b9 02 00 b6 00 cd 13 72 20 "
        "58 50 ba e9 00 b0 47 ee b0 48 ee b0 2d ee 58 ee "
        "ba f4 00 b0 2a ee fa f4 eb fd")
    # On failed disk I/O, stop without a successful debug-exit status.
    for index in (26, 43):
        assert code[index] == 0x72
        code[index+1] = len(code) - 4 - (index+2)
    return bytes(code).ljust(510, b"\0") + b"\x55\xaa" + b"0"


def boot(path, fmt, expected, accel):
    args = ["qemu-system-x86_64", "-nodefaults", "-no-user-config",
            "-machine", "pc", "-accel", accel, "-m", "32M", "-display", "none",
            "-nic", "none", "-serial", "none", "-monitor", "none",
            "-no-reboot", "-boot", "c", "-debugcon", "stdio",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
            "-drive", f"file={path},if=ide,format={fmt},cache=writethrough"]
    if os.getenv("GH_QEMU_BIOS"):
        args.extend(["-bios", os.environ["GH_QEMU_BIOS"]])
    p = subprocess.run(args, capture_output=True, timeout=35)
    assert p.returncode == 85 and p.stdout == b"GH-" + str(expected).encode(), (
        p.returncode, p.stdout[:128], p.stderr[:500])
    return p.stdout.decode()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--accel", choices=["kvm", "tcg"], required=True)
    args = parser.parse_args()
    for tool in ["qemu-img", "qemu-system-x86_64"]:
        assert shutil.which(tool), f"Missing {tool}"
    report = {"accelerator": args.accel, "qemu": run("qemu-img", "--version").splitlines()[0]}
    with tempfile.TemporaryDirectory(prefix="goldenhoop-disk-") as tmp:
        root = Path(tmp)
        raw, qcow = root/"test.raw", root/"test.qcow2"
        with raw.open("xb") as f:
            f.write(guest())
            f.truncate(8 << 20)
        run("qemu-img", "convert", "-f", "raw", "-O", "qcow2", raw, qcow)
        run("qemu-img", "compare", "-f", "raw", "-F", "qcow2", raw, qcow)
        for fmt, base in [("raw", raw), ("qcow2", qcow)]:
            assert json.loads(run("qemu-img","info","--output=json",base))["format"] == fmt
            before = digest(base)
            direct = root/("direct." + fmt)
            shutil.copyfile(base, direct)
            results = [boot(direct, fmt, 0, args.accel)]
            for suffix, expected in [("a", [0, 1]), ("b", [0])]:
                disk = root/f"{fmt}-{suffix}.qcow2"
                run("qemu-img","create","-f","qcow2","-b",base,"-F",fmt,disk)
                results.extend(boot(disk,"qcow2",n,args.accel) for n in expected)
                run("qemu-img","check","-f","qcow2",disk)
            assert digest(base) == before
            report[fmt] = {"boot_results": results, "base_unchanged": True}
    assert not root.exists()
    report["cleanup"] = "complete"
    print(json.dumps(report))


if __name__ == "__main__":
    main()
