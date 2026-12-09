"""Prepare only /opt on an empty GitHub-hosted Ubuntu runner, before a native cold install."""
from contextlib import ExitStack
import json
import os
from pathlib import PurePosixPath
import platform
import stat
import subprocess
import sys


UNITS = ("goldenhoop-desktop-api.service", "goldenhoop-desktop-worker.service")
TARGETS = tuple(map(PurePosixPath, (
    "/opt/goldenhoop-desktop", "/etc/goldenhoop-desktop", "/usr/local/bin/goldenhoop-desktop",
    "/var/lib/gh-desktop", "/var/lib/goldenhoop-desktop-api", "/var/lib/private/goldenhoop-desktop-api",
    *("/etc/systemd/system/" + unit for unit in UNITS),
)))
OPT = PurePosixPath("/opt")
ROOT = PurePosixPath("/")


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def runner_only():
    require(len(sys.argv) == 1 and sys.platform == "linux" and os.geteuid() == 0
            and os.environ.get("GITHUB_ACTIONS") == "true" and os.environ.get("GH_TEST_RUNNER") == "github-hosted"
            and platform.freedesktop_os_release()["ID"] == "ubuntu",
            "requires root on a disposable GitHub-hosted Ubuntu runner; takes no arguments")


def no_units():
    for unit in UNITS:
        result = subprocess.run(["/usr/bin/systemctl", "show", "--property=LoadState,ActiveState", unit],
                                capture_output=True, text=True, timeout=15)
        require(result.returncode in (0, 4) and set(result.stdout.splitlines()) ==
                {"LoadState=not-found", "ActiveState=inactive"}, f"cannot confirm absence of {unit}")


def record(path, info, phase):
    entry = {"phase": phase, "path": str(path), "type": "absent"}
    if info is not None:
        entry.update(type=stat.filemode(info.st_mode)[0], uid=info.st_uid, gid=info.st_gid,
                     mode=f"{stat.S_IMODE(info.st_mode):04o}", dev=info.st_dev, ino=info.st_ino)
    print(json.dumps(entry, sort_keys=True), flush=True)


def prepare(root_fd):
    import fcntl

    # All path components are fixed and opened relative to a pinned directory.
    # Nothing under /opt is enumerated, followed, created, chowned or chmodded.
    flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
    dirs = {ROOT: root_fd}
    root_info = os.fstat(root_fd)
    record(ROOT, root_info, "before")
    require(stat.S_ISDIR(root_info.st_mode) and root_info.st_uid == 0 and not root_info.st_mode & 0o022,
            "untrusted filesystem root")
    with ExitStack() as stack:
        def lookup(path):
            parent = dirs.get(path.parent)
            if parent is not None:
                try:
                    return os.stat(path.name, dir_fd=parent, follow_symlinks=False)
                except FileNotFoundError:
                    pass
            return None

        parents = {p for target in TARGETS for p in target.parents if p != ROOT}
        for path in sorted(parents, key=lambda p: (len(p.parts), str(p))):
            info = lookup(path)
            record(path, info, "before")
            if info is None and path == PurePosixPath("/var/lib/private"):
                continue  # systemd creates this parent on demand
            require(info is not None and stat.S_ISDIR(info.st_mode), f"missing or non-directory parent: {path}")
            fd = os.open(path.name, flags, dir_fd=dirs[path.parent])
            stack.callback(os.close, fd)
            dirs[path] = fd
            require(os.path.samestat(info, os.fstat(fd)), f"directory changed: {path}")
            if path != OPT:
                require(info.st_uid == 0 and not info.st_mode & 0o022, f"untrusted installation parent: {path}")
            if path == PurePosixPath("/etc"):
                fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)  # same lock as the installer

        def verify_absence(phase):
            for path in parents:
                current = lookup(path)
                fd = dirs.get(path)
                if fd is None:
                    require(current is None, f"parent appeared: {path}")
                else:
                    require(current is not None and os.path.samestat(os.fstat(fd), current),
                            f"parent replaced: {path}")
            for path in TARGETS:
                info = lookup(path)
                if phase:
                    record(path, info, phase)
                require(info is None, f"pre-existing installation path: {path}")

        verify_absence("before")
        no_units()
        verify_absence(None)
        fd = dirs[OPT]
        before = os.fstat(fd)
        mode = stat.S_IMODE(before.st_mode) & ~0o022
        if before.st_uid != 0:
            os.fchown(fd, 0, -1)
        if stat.S_IMODE(os.fstat(fd).st_mode) != mode:
            os.fchmod(fd, mode)
        after = os.fstat(fd)
        record(OPT, after, "after")
        require(after.st_uid == 0 and after.st_gid == before.st_gid and stat.S_IMODE(after.st_mode) == mode,
                "/opt does not satisfy the installer trust policy")
        verify_absence("after")


if __name__ == "__main__":
    try:
        runner_only()
        root = os.open("/", os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        try:
            prepare(root)
        finally:
            os.close(root)
    except (OSError, RuntimeError, subprocess.SubprocessError) as error:
        sys.exit(f"desktop CI preparation refused: {error}")
