"""Prepare the disposable runner's two shared directories, or check the cold-install tree read-only."""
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
    "/var/lib/goldenhoop-installer",
    *("/etc/systemd/system/" + unit for unit in UNITS),
)))
ROOT = PurePosixPath("/")
HOSTED_DIRS = (PurePosixPath("/opt"), PurePosixPath("/usr/local/bin"))
OPTIONAL = PurePosixPath("/var/lib/private")  # systemd creates this parent on demand
PARENTS = sorted({p for target in TARGETS for p in target.parents}, key=lambda p: (len(p.parts), str(p)))


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def runner_only():
    require(sys.argv[1:] in ([], ["--check"]) and sys.platform == "linux" and os.geteuid() == 0
            and os.environ.get("GITHUB_ACTIONS") == "true" and os.environ.get("GH_TEST_RUNNER") == "github-hosted"
            and platform.freedesktop_os_release()["ID"] == "ubuntu",
            "requires root on a disposable GitHub-hosted Ubuntu runner; only optional argument: --check")
    return sys.argv[1:] == ["--check"]


def no_units():
    for unit in UNITS:
        result = subprocess.run(["/usr/bin/systemctl", "show", "--property=LoadState,ActiveState", unit],
                                capture_output=True, text=True, timeout=15)
        require(result.returncode in (0, 4) and set(result.stdout.splitlines()) ==
                {"LoadState=not-found", "ActiveState=inactive"}, f"cannot confirm absence of {unit}")


def record(path, info, phase, *, error=None):
    entry = {"phase": phase, "path": str(path), "type": "absent"}
    if error is not None:
        entry.update(type="unavailable", error=error)
    elif info is not None:
        entry.update(type=stat.filemode(info.st_mode)[0], uid=info.st_uid, gid=info.st_gid,
                     mode=f"{stat.S_IMODE(info.st_mode):04o}", dev=info.st_dev, ino=info.st_ino)
    print(json.dumps(entry, sort_keys=True), flush=True)


def trusted(info):
    return stat.S_ISDIR(info.st_mode) and info.st_uid == 0 and not info.st_mode & 0o022


def prepare(root_fd, *, check_only=False):
    import fcntl

    flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
    dirs = {ROOT: root_fd}

    def lookup(path):
        if path == ROOT:
            return os.fstat(root_fd)
        try:
            return os.stat(path.name, dir_fd=dirs[path.parent], follow_symlinks=False)
        except FileNotFoundError:
            return None

    with ExitStack() as stack:
        # Inspect the entire fixed tree before deciding to repair anything. Never
        # follow a bad component just to report on its descendants.
        failures = []
        absent = set()
        for path in (*PARENTS, *TARGETS):
            if path.parent in absent:
                info = None
            elif path.parent not in dirs:
                record(path, None, "before", error=f"cannot inspect through {path.parent}")
                continue  # the ancestor failure already blocks all writes
            else:
                try:
                    info = lookup(path)
                except OSError as e:
                    record(path, None, "before", error=str(e))
                    failures.append(f"cannot inspect {path}: {e}")
                    continue
            record(path, info, "before")
            if path in TARGETS:
                if info is not None:
                    failures.append(f"pre-existing installation path: {path}")
                continue
            if info is None or not stat.S_ISDIR(info.st_mode):
                if info is None:
                    absent.add(path)
                if path != OPTIONAL or info is not None:
                    failures.append(f"missing or non-directory parent: {path}")
                continue
            if (check_only or path not in HOSTED_DIRS) and not trusted(info):
                failures.append(f"untrusted installation parent: {path}")
            if path != ROOT:
                try:
                    fd = os.open(path.name, flags, dir_fd=dirs[path.parent])
                    stack.callback(os.close, fd)
                    if not os.path.samestat(info, os.fstat(fd)):
                        failures.append(f"directory changed: {path}")
                        continue
                    dirs[path] = fd
                except OSError as e:
                    failures.append(f"cannot pin {path}: {e}")
        require(not failures, "; ".join(failures))

        def recheck(strict):
            for path in PARENTS:
                current = lookup(path)
                fd = dirs.get(path)
                if fd is None:
                    require(current is None, f"parent appeared: {path}")
                else:
                    require(current is not None and os.path.samestat(os.fstat(fd), current),
                            f"parent replaced: {path}")
                    require((not strict and path in HOSTED_DIRS) or trusted(current),
                            f"untrusted installation parent: {path}")
            for path in TARGETS:
                if path.parent in dirs:
                    require(lookup(path) is None, f"pre-existing installation path: {path}")

        fcntl.flock(dirs[PurePosixPath("/etc")], fcntl.LOCK_EX | fcntl.LOCK_NB)  # same lock as the installer
        no_units()
        recheck(strict=check_only)
        if check_only:
            return
        for path in HOSTED_DIRS:
            fd = dirs[path]
            before = os.fstat(fd)
            mode = stat.S_IMODE(before.st_mode) & ~0o022
            if before.st_uid != 0:
                os.fchown(fd, 0, -1)
            if stat.S_IMODE(os.fstat(fd).st_mode) != mode:
                os.fchmod(fd, mode)
            after = os.fstat(fd)
            record(path, after, "after")
            require(after.st_uid == 0 and after.st_gid == before.st_gid and stat.S_IMODE(after.st_mode) == mode,
                    f"{path} does not satisfy the installer trust policy")
        recheck(strict=True)


if __name__ == "__main__":
    try:
        check_only = runner_only()
        root = os.open("/", os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        try:
            prepare(root, check_only=check_only)
        finally:
            os.close(root)
    except (OSError, RuntimeError, subprocess.SubprocessError) as error:
        sys.exit(f"desktop CI preparation refused: {error}")
