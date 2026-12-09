"""Free only this disposable hosted runner's retired installation for the next cold test."""
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
from uuid import UUID

ETC = Path("/etc/goldenhoop-desktop")
OPT = Path("/opt/goldenhoop-desktop")
DATA = Path("/var/lib/gh-desktop")
API = Path("/var/lib/goldenhoop-desktop-api")
PRIVATE = Path("/var/lib/private/goldenhoop-desktop-api")
ROOTS = (ETC, OPT, DATA, API, PRIVATE)


def check(condition, description):
    if not condition:
        raise RuntimeError(description)


def paths():
    state = {}
    for path in ROOTS:
        if not os.path.lexists(path):
            continue
        info = path.lstat()
        if path == API and path.is_symlink():
            check(path.resolve(strict=True) == PRIVATE, "unexpected systemd StateDirectory link")
        else:
            check(stat.S_ISDIR(info.st_mode), f"unexpected fixture path: {path}")
        state[str(path)] = [info.st_dev, info.st_ino, stat.S_IFMT(info.st_mode)]
    return state


def main(action, scratch_arg):
    scratch = Path(scratch_arg)
    check(os.getuid() == 0 and os.environ.get("GH_TEST_RUNNER") == "github-hosted",
          "fresh-mode acceptance requires a disposable GitHub-hosted runner")
    check(scratch.resolve(strict=True) == scratch and re.fullmatch(r"/var/tmp/gh-desktop-install\.[A-Za-z0-9]{8}", str(scratch))
          and scratch.stat().st_uid == 0 and stat.S_IMODE(scratch.stat().st_mode) == 0o700, "unexpected scratch path")
    initial = scratch/"empty.json"
    if action == "empty":
        check(not paths(), "test refuses to adopt an existing native install")
        with initial.open("x") as out:
            json.dump({"source_commit":os.environ["GITHUB_SHA"], "run_id":os.environ["GITHUB_RUN_ID"]}, out)
        return
    check(json.loads(initial.read_bytes()) == {"source_commit":os.environ["GITHUB_SHA"],"run_id":os.environ["GITHUB_RUN_ID"]},
          "missing original clean-runner receipt")
    roots = paths()
    check(all(str(p) in roots for p in (ETC,OPT,DATA,API)), "missing installed root")
    marker = json.loads((ETC/"install.json").read_bytes())
    manifest_path = OPT / marker["version"] / "manifest.json"
    check(marker["product"] == "goldenhoop-desktop" and not marker["commands_only"] and not marker["both"]
          and manifest_path.resolve(strict=True).parent.parent == OPT
          and marker["manifest"] == hashlib.sha256(manifest_path.read_bytes()).hexdigest()
          and json.loads(manifest_path.read_bytes())["source_commit"] == os.environ["GITHUB_SHA"], "fixture manifest mismatch")
    installation = str(UUID((ETC/"installation-id").read_text().strip()))
    record = {"roots":roots, "installation":installation, "manifest":marker["manifest"]}
    original = scratch/"owned.json"
    if action == "capture":
        with original.open("x") as out:
            json.dump(record, out)
        return
    check(action == "detach" and json.loads(original.read_bytes()) == record, "original paths changed")
    check(json.loads((scratch/"first-retired.json").read_bytes())["retired"] == installation
          and (ETC/"retiring").read_text().strip() == installation, "first installation not retired")
    receipt = json.loads((DATA/"n/installation-mount-namespace.json").read_bytes())
    check(receipt["installation"] == installation and receipt["phase"] == "retired", "native resources still owned")
    for unit in ("goldenhoop-desktop-api.service","goldenhoop-desktop-worker.service",f"goldenhoop-firecracker@{installation}.service"):
        result = subprocess.run(["systemctl","show","-p","ActiveState","-p","LoadState",unit], capture_output=True, text=True)
        check(result.returncode in (0, 4) and set(result.stdout.splitlines()) == {"ActiveState=inactive", "LoadState=not-found"},
              "unit has not unloaded: " + unit)
    for line in Path("/proc/self/mountinfo").read_text().splitlines():
        mount = Path(line.split()[4].replace("\\040", " "))
        check(not any(mount.is_relative_to(p) for p in ROOTS), "installation contains a live mount")
    retired = scratch/"retired"
    retired.mkdir(mode=0o700)
    check(all(dev == retired.stat().st_dev for dev, _, _ in roots.values()), "cannot quarantine fixture atomically")
    for idx, path in enumerate(ROOTS):
        if str(path) in roots:
            path.rename(retired/str(idx))
    check(not paths(), "fixture namespace is not empty")


if __name__ == "__main__":
    main(*sys.argv[1:])
