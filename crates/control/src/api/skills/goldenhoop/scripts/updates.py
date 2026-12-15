"""Check the installed Skill against its origin. No token, installs, or remote code execution."""
import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path, PureWindowsPath
import re
import stat
import sys
import tempfile
import time
from urllib.error import HTTPError

from discover import read_manifest, service_root

ROOT = Path(__file__).resolve().parents[1]
TAG = re.compile(r'"[a-f0-9]{64}"')
DIGEST = re.compile("[a-f0-9]{64}")
MAX_TOTAL = 32 * 1024 * 1024


def validate(manifest):
    if (not isinstance(manifest, dict) or manifest.get("name") != "goldenhoop"
            or type(manifest.get("schema_version")) is not int or manifest["schema_version"] != 1
            or not re.fullmatch(r"[0-9A-Za-z][0-9A-Za-z.+-]{0,79}", str(manifest.get("version", "")))
            or not isinstance(manifest.get("version"), str) or manifest.get("archive") != "bundle.tar"
            or type(manifest.get("bytes")) is not int or not 0 < manifest["bytes"] <= MAX_TOTAL
            or not isinstance(manifest.get("sha256"), str) or not DIGEST.fullmatch(manifest["sha256"])
            or not isinstance(manifest.get("files"), list) or len(manifest["files"]) > 256):
        raise ValueError("unrecognized manifest")
    paths = set()
    size = 0
    for entry in manifest["files"]:
        if not isinstance(entry, dict):
            raise ValueError("invalid manifest file")
        name = entry.get("path")
        if (not isinstance(name, str) or len(name) > 240 or name.casefold() in paths
                or any(not re.fullmatch(r"[A-Za-z0-9_-][A-Za-z0-9._-]*", p) or p.endswith(".")
                       or PureWindowsPath(p).is_reserved() for p in name.split("/"))
                or not isinstance(entry.get("sha256"), str) or not DIGEST.fullmatch(entry["sha256"])
                or type(entry.get("bytes")) is not int or entry["bytes"] < 0):
            raise ValueError("invalid manifest entry")
        paths.add(name.casefold())
        size += entry["bytes"]
    if size > manifest["bytes"] or "skill.md" not in paths:
        raise ValueError("incomplete manifest")
    return manifest


def changes(root, manifest):
    """Inspect only ordinary files listed by a validated manifest. Preserve all local files."""
    validate(manifest)
    result = []
    for entry in manifest["files"]:
        path = root
        try:
            for part in entry["path"].split("/"):
                path = path / part
                info = path.lstat()
                if stat.S_ISLNK(info.st_mode) or getattr(info, "st_file_attributes", 0) & 0x400:
                    raise ValueError("link in the installed Skill")
            if (not stat.S_ISREG(info.st_mode) or info.st_nlink != 1 or info.st_size != entry["bytes"]
                    or not path.resolve().is_relative_to(root)):
                result.append(entry["path"])
                continue
            with path.open("rb") as handle:
                if hashlib.file_digest(handle, "sha256").hexdigest() != entry["sha256"]:
                    result.append(entry["path"])
        except FileNotFoundError:
            result.append(entry["path"])
    return sorted(result)


def state_path(root, endpoint):
    # Separate mirrors, prefixes and multiple installed copies. Persist no URL or bearer.
    key = hashlib.sha256((endpoint + "\0" + str(root)).encode()).hexdigest()
    folder = Path(os.getenv("LOCALAPPDATA") or os.getenv("XDG_STATE_HOME") or Path.home() / ".local" / "state")
    if not folder.is_absolute():
        raise ValueError("state directory must be absolute")
    return folder / "goldenhoop" / ("skill-" + key + ".json")


def load(path, now):
    try:
        info = path.lstat()
        if not stat.S_ISREG(info.st_mode) or info.st_size > 256 * 1024 or info.st_nlink != 1:
            return {}
        state = json.loads(path.read_bytes())
        if (not isinstance(state, dict) or type(state.get("checked")) is not int
                or not 0 < state["checked"] <= now
                or (state.get("etag") is not None and not TAG.fullmatch(str(state["etag"])))):
            return {}
        validate(state["manifest"])
        return state
    except (OSError, ValueError, TypeError, KeyError, RecursionError):
        return {}


def save(path, data):
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    if path.parent.resolve() != path.parent.absolute() or path.is_symlink():
        raise ValueError("unsafe state path")
    with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=path.parent, delete=False) as out:
        temporary = Path(out.name)
        try:
            json.dump(data, out, ensure_ascii=True)
            out.flush()
            os.fsync(out.fileno())
            out.close()
            os.replace(temporary, path)
        finally:
            temporary.unlink(missing_ok=True)


def utc(seconds):
    return datetime.fromtimestamp(seconds, timezone.utc).isoformat()


def check(hours=24, *, force=False, root=ROOT, now=None):
    """Return the last verified remote state. Failed checks never move the successful timestamp."""
    if type(hours) is not int or not 1 <= hours <= 720:
        raise ValueError("invalid interval")
    now = int(time.time()) if now is None else now
    endpoint = service_root()
    path = state_path(root, endpoint)
    state = load(path, now)
    due = force or not state or now >= state["checked"] + hours * 3600
    manifest = state.get("manifest")
    previous = manifest["sha256"] if manifest else None
    pending = state.get("pending") is True
    if due:
        fresh, tag = read_manifest(endpoint, state.get("etag"))
        if fresh is not None:
            manifest = validate(fresh)
        elif not manifest:
            raise ValueError("unverified manifest")
        state = {"manifest": manifest, "checked": now,
                 "etag": tag if isinstance(tag, str) and TAG.fullmatch(tag) else None,
                 "pending": pending}
    different = changes(root, manifest)
    # Track the previous public archive independently of local edits. A
    # customized install may never have matched the published files.
    remote_changed = previous is not None and previous != manifest["sha256"]
    state["pending"] = bool(different) and (pending or remote_changed)
    result = dict(status="current" if not different else
                  "update_available" if state["pending"] else "different", remote_changed=remote_changed,
                  checked_now=bool(due), checked_at=utc(state["checked"]),
                  next_check_at=utc(state["checked"] + hours * 3600), interval_hours=hours,
                  version=manifest["version"], bundle_sha256=manifest["sha256"], changed_files=different)
    if due or pending != state["pending"]:
        try:
            save(path, state)
        except (OSError, ValueError):
            result["cache_saved"] = False
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--interval-hours", type=int, default=os.environ.get("GOLDENHOOP_SKILL_CHECK_HOURS", "24"),
                        help="1 to 720 hours, default 24")
    parser.add_argument("--force", action="store_true", help="contact the origin immediately")
    parser.add_argument("--watch", action="store_true", help="keep checking in this foreground process")
    args = parser.parse_args()
    if not 1 <= args.interval_hours <= 720:
        parser.error("interval must be between 1 and 720 hours")
    while True:
        try:
            report = check(args.interval_hours, force=args.force)
            delay = max(1, int(datetime.fromisoformat(report["next_check_at"]).timestamp()) - int(time.time()))
            code = 10 if report["changed_files"] else 0
        except (OSError, ValueError, TypeError, KeyError, HTTPError):
            report = {"status": "unavailable", "error": "Check the trusted service URL, certificate and Skill manifest."}
            code, delay = 1, 300
        print(json.dumps(report, ensure_ascii=False), flush=True)
        if not args.watch:
            return code
        args.force = False
        time.sleep(delay)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        sys.exit(130)
