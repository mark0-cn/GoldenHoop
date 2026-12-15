"""Bounded source comparison inside the selected unprivileged workload.

No repository scripts, Git configuration or project dependencies are executed.
The text baseline is capped separately from the project and its dependency cache.
"""
import difflib
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import sys
import tempfile
from zipfile import ZIP_DEFLATED, ZipFile

MAX_FILE = 16 * 1024 * 1024
MAX_TREE = 256 * 1024 * 1024
MAX_TEXT = 512 * 1024
MAX_BASELINE = 8 * 1024 * 1024
SKIP = {".git", ".hg", ".svn", ".ssh", ".aws", ".azure", ".gcloud", ".docker", ".config",
        ".gnupg", ".kube", ".codex", ".npmrc", ".netrc", ".pypirc", ".git-credentials",
        ".github-secrets", "target", "node_modules", ".venv", "venv", ".cache", "__pycache__",
        ".terraform", ".dev-cache", "credentials.json", "credentials.toml", "secrets.json"}


def allowed(name):
    return (isinstance(name, str) and 0 < len(name) < 490
            and not re.search(r'[\x00-\x1f\\:*?"<>|]', name)
            and all(s and not s.endswith((".", " ")) and s not in SKIP
                    and not s.startswith((".env", "id_rsa", "id_ed25519"))
                    and not s.endswith((".pem", ".key", ".p12", ".pfx", ".jks", ".kdbx"))
                    and not re.fullmatch(r"(aux|con|nul|prn|com[0-9]|lpt[0-9])(?:[.].*)?", s)
                    for s in name.casefold().split("/")))


def read(path, limit=MAX_FILE):
    if path.resolve() != path.absolute():
        raise ValueError("linked source")
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as f:
        if not stat.S_ISREG(os.fstat(f.fileno()).st_mode):
            raise ValueError("expected regular file")
        body = f.read(limit + 1)
    if len(body) > limit:
        raise ValueError("file limit")
    return body


def text(data):
    if len(data) > MAX_TEXT or b"\0" in data:
        return None
    try:
        return data.decode("utf-8")
    except UnicodeError:
        return None


def tree(project):
    total, seen = 0, set()
    def failed(exc):
        raise exc
    for root, directories, files in os.walk(project, onerror=failed):
        directories[:] = sorted(d for d in directories if allowed(d) and not (Path(root) / d).is_symlink())
        for item in sorted(files):
            path = Path(root) / item
            name = path.relative_to(project).as_posix()
            if not allowed(name) or not stat.S_ISREG(path.lstat().st_mode):
                continue
            if name.casefold() in seen or len(seen) >= 4000:
                raise ValueError("too many paths or case collision")
            seen.add(name.casefold())
            data = read(path)
            total += len(data)
            if total > MAX_TREE:
                raise ValueError("source size limit")
            yield name, data, hashlib.sha256(data).hexdigest()


def baseline(cache):
    path = cache / "source.json"
    if not path.exists():
        return {}
    values = json.loads(read(path, 4 * 1024 * 1024))
    if (not isinstance(values, dict) or len(values) > 12000 or
            any(not allowed(k) or not isinstance(v, str) or not re.fullmatch("[a-f0-9]{64}", v)
                for k, v in values.items())):
        raise ValueError("invalid source manifest")
    return values


def scan(project, cache, mode):
    digests, original, left = {}, {}, MAX_BASELINE
    for name, data, digest in tree(project):
        digests[name] = digest
        if mode == "baseline" and len(data) <= left and (value := text(data)) is not None:
            original[name] = value
            left -= len(data)
    if mode == "baseline":
        for filename, content in (("workbench-original.json", original), ("source.json", digests)):
            with tempfile.NamedTemporaryFile("w", dir=cache, delete=False, encoding="utf-8") as f:
                json.dump(content, f, sort_keys=True, ensure_ascii=False)
            os.replace(f.name, cache / filename)
    return digests


def package(project, cache, output):
    before = baseline(cache)
    path = cache / "workbench-original.json"
    old = json.loads(read(path, MAX_BASELINE * 6 + 4 * 1024 * 1024)) if path.exists() else {}
    changed, removed, patches, unpatched = {}, set(before), [], []
    source_bytes = 0

    def patch(name, new):
        prior = old.get(name)
        if name in before and (not isinstance(prior, str) or hashlib.sha256(prior.encode()).hexdigest() != before[name]):
            unpatched.append(name)
            return
        if new is None:
            unpatched.append(name)
            return
        lines = difflib.unified_diff((prior or "").splitlines(True), new.splitlines(True),
                    "a/" + name if name in before else "/dev/null",
                    "b/" + name if name not in removed else "/dev/null")
        for line in lines:
            patches.append(line if line.endswith("\n") else line + "\n\\ No newline at end of file\n")

    for name, data, digest in tree(project):
        removed.discard(name)
        if before.get(name) == digest:
            continue
        source_bytes += len(data)
        if source_bytes > MAX_FILE:
            raise ValueError("use a saved project archive for large changes")
        changed[name] = digest
        patch(name, text(data))
    for name in sorted(removed):
        patch(name, "")
    with ZipFile(output, "x", compression=ZIP_DEFLATED) as z:
        for name, digest in changed.items():
            data = read(project / name)
            if hashlib.sha256(data).hexdigest() != digest:
                raise ValueError("file changed while exporting")
            z.writestr("files/" + name, data)
        z.writestr("changes.patch", "".join(patches).encode())
        z.writestr("manifest.json", json.dumps(dict(changed=changed, removed=sorted(removed),
                                                   not_in_patch=unpatched), ensure_ascii=False))
    if output.stat().st_size > MAX_FILE:
        raise ValueError("compressed changes exceed the limit")


def main():
    mode, name = sys.argv[1:]
    if mode not in ("baseline", "inspect", "export") or not re.fullmatch(r"source-[a-f0-9]{32}", name):
        raise ValueError("unexpected request")
    project, cache, output = Path("project"), Path(".dev-cache"), Path(name)
    if any(not d.is_dir() or d.is_symlink() for d in (project, cache)):
        raise ValueError("invalid project layout")
    if mode == "export":
        package(project, cache, output)
    else:
        with output.open("x", encoding="utf-8") as f:
            json.dump({"files": scan(project, cache, mode)}, f, ensure_ascii=False, sort_keys=True)


if __name__ == "__main__":
    main()
