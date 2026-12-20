"""Create two disposable, bootable disks from a local kernel and static BusyBox.

No download, external network, persistent mount, catalog or image upload.
The boot program proves that the kernel and independent userspace ran.
"""
import argparse
import gzip
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile


def archive(busybox):
    # Linux initramfs newc records. Use the kernel's built-in devtmpfs.
    data = bytearray()
    def item(name, mode, body, inode):
        tag = name.encode() + b"\0"
        fields = (inode, mode, 0, 0, 1, 0, len(body), 0, 0, 0, 0, len(tag), 0)
        data.extend(b"070701" + "".join(f"{n:08x}" for n in fields).encode())
        data.extend(tag)
        data.extend(b"\0" * (-len(data) % 4))
        data.extend(body)
        data.extend(b"\0" * (-len(data) % 4))
    item("bin", 0o40755, b"", 1)
    item("dev", 0o40755, b"", 2)
    item("bin/busybox", 0o100755, busybox.read_bytes(), 3)
    item("bin/sh", 0o120777, b"busybox", 4)
    item("init", 0o100755, b"""#!/bin/sh
/bin/busybox mount -t devtmpfs none /dev
exec </dev/console >/dev/console 2>&1
set -eu
/bin/busybox mkdir -p /proc /tmp
/bin/busybox mount -t proc proc /proc
echo 42 > /tmp/result
test "$(/bin/busybox cat /tmp/result)" = "42"
echo "GH-QEMU-BOOT $(/bin/busybox uname -srm) PID=$$ RESULT=42"
/bin/busybox poweroff -f
""", 5)
    item("TRAILER!!!", 0, b"", 6)
    return gzip.compress(bytes(data), mtime=0)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--kernel", type=Path, required=True)
    parser.add_argument("--busybox", type=Path, required=True)
    parser.add_argument("--ldlinux", type=Path, required=True)
    parser.add_argument("--accel", choices=["kvm", "tcg"], required=True)
    parser.add_argument("--cli", type=Path)
    args = parser.parse_args()
    results = {}
    with tempfile.TemporaryDirectory(prefix="gh-qemu-linux-") as temp:
        d = Path(temp)
        def run(*cmd):
            p=subprocess.run(cmd, stdin=subprocess.DEVNULL, capture_output=True, cwd=d, timeout=45)
            if p.returncode: raise RuntimeError((cmd[0],p.returncode,p.stderr[-350:]))
            return p.stdout
        raw, qcow = d/"boot.raw", d/"boot.qcow2"
        with raw.open("xb") as f:
            f.truncate(64 * 1024**2)
        run("mformat","-i",raw,"-h","16","-s","63","-T",str(64*2048),"::")
        (d/"init.gz").write_bytes(archive(args.busybox))
        (d/"syslinux.cfg").write_text(
            "DEFAULT test\nPROMPT 0\nTIMEOUT 1\nSERIAL 0 115200\nLABEL test\n"
            " KERNEL linux\n APPEND initrd=init.gz console=ttyS0,115200 quiet panic=1\n",
            encoding="ascii")
        for src,dst in [(args.ldlinux,"ldlinux.c32"),(args.kernel,"linux"),(d/"init.gz","init.gz"),(d/"syslinux.cfg","syslinux.cfg")]:
            run("mcopy","-o","-i",raw,src,"::"+dst)
        # Install last. Some SYSLINUX builds create a hidden, read-only
        # ldlinux.c32, which would otherwise prompt mcopy for confirmation.
        run("syslinux","--install",raw)
        run("qemu-img","convert","-f","raw","-O","qcow2",raw,qcow)
        run("qemu-img","compare","-f","raw","-F","qcow2",raw,qcow)
        for kind, disk in [("raw",raw),("qcow2",qcow)]:
            before=hashlib.sha256(disk.read_bytes()).hexdigest()
            if args.cli:
                receipt=json.loads(run(args.cli,"qemu","inspect",disk))
                assert receipt["format"]==kind and receipt["virtual_bytes"]==raw.stat().st_size
                assert receipt["sha256"]==before and not receipt["uploaded"]
            cmd=["qemu-system-x86_64","-no-user-config","-nodefaults","-machine","pc","-accel",args.accel,
                 "-m","512M","-smp","2","-nic","none","-display","none","-monitor","none",
                 "-serial","stdio","-boot","c","-no-reboot","-drive",f"file={disk},if=ide,format={kind},snapshot=on"]
            if os.environ.get("GH_QEMU_BIOS"):
                cmd.extend(["-bios",os.environ["GH_QEMU_BIOS"]])
            p=subprocess.run(cmd,cwd=d,capture_output=True,timeout=150)
            output=p.stdout.decode("utf-8","replace").replace("\r","")
            okay=[s for s in output.splitlines() if "GH-QEMU-BOOT Linux" in s and "PID=1 RESULT=42" in s]
            assert p.returncode==0 and okay,(p.returncode,output[-700:],p.stderr[-400:])
            assert hashlib.sha256(disk.read_bytes()).hexdigest()==before
            results[kind]=okay[0][-120:]
    assert not d.exists()
    print(json.dumps({"boot":results,"accel":args.accel,"cli_inspection":bool(args.cli),"cleanup":"complete"}))


if __name__=="__main__":
    main()
