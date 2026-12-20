"""Remote developer workflows. Local operations are limited to explicit source exchange."""

import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import stat
import subprocess
import time

from ._protocol import ProtocolError, identity

BASE = "v1/dev-workspaces"
_UNSAFE = {".git", ".github-secrets", ".ssh", ".aws", ".azure", ".kube", ".gnupg",
           ".codex", ".npmrc", ".pypirc", ".netrc", ".git-credentials", "id_rsa", "id_ed25519",
           "node_modules", "target", "venv", ".venv", "__pycache__", ".terraform", ".cache",
           ".dev-cache", "credentials.toml", "credentials.json", "secrets.json"}
_LIMIT = 16 * 1024 * 1024
_TOTAL = 192 * 1024 * 1024


def source_path(path):
    """Reject special names on both Windows and Linux, including ignored secrets and build trees."""
    if not isinstance(path, str) or not 0 < len(path) < 490 or any(ord(c) < 32 or c in '\\:*?"<>|' for c in path):
        return False
    for part in path.casefold().split("/"):
        if (not part or part.endswith((".", " ")) or part in _UNSAFE
                or part.startswith(".env") or part.endswith((".pem", ".key", ".p12", ".pfx"))
                or re.fullmatch(r"(aux|con|nul|prn|com[0-9]|lpt[0-9])(?:[.].*)?", part)):
            return False
    return True


def _hash(data):
    return hashlib.sha256(data).hexdigest()


def _read(root, name):
    p = root
    for piece in name.split("/"):
        p = p / piece
        info = p.lstat()
        if stat.S_ISLNK(info.st_mode) or getattr(info, 'st_file_attributes', 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT:
            raise ValueError("Refusing linked workspace path " + name)
    if not stat.S_ISREG(info.st_mode) or info.st_size > _LIMIT or info.st_nlink != 1:
        raise ValueError("Expected a regular source file up to 16 MiB " + name)
    with p.open("rb") as f:
        if not os.path.samestat(info, os.fstat(f.fileno())):
            raise ValueError("Source changed identity " + name)
        value = f.read(_LIMIT + 1)
        if len(value) != info.st_size:
            raise ValueError("Source changed during read " + name)
        return value


def source_manifest(directory):
    """Preview an authorized Git checkout including non-ignored untracked files, without uploading it."""
    root = Path(directory).resolve(strict=True)
    if not (root / ".git").exists():
        raise ValueError("Choose the root of a trusted Git checkout")
    raw = subprocess.run(["git", "-c", "core.fsmonitor=false", "-C", str(root), "ls-files",
                          "-z", "--cached", "--others", "--exclude-standard"], capture_output=True, check=True).stdout
    manifest = {}
    total = 0
    folded = set()
    for rel in sorted(set(raw.decode("utf8").split("\0"))):
        if not source_path(rel):
            continue
        try:
            data = _read(root, rel)
        except FileNotFoundError:
            continue
        total += len(data)
        if total > _TOTAL or len(manifest) >= 12000 or rel.casefold() in folded:
            raise ValueError("Source tree too large or duplicate case-insensitive paths")
        manifest[rel] = _hash(data)
        folded.add(rel.casefold())
    return manifest


def detect_environment(directory):
    """Read declarative devcontainer hints. Never execute checkout hooks or lifecycle commands."""
    root = Path(directory).resolve(strict=True)
    for name in (".devcontainer/devcontainer.json", ".devcontainer.json"):
        if (root / name).is_file():
            data = json.loads(_read(root, name))
            forbidden = {"build", "dockerFile", "dockerComposeFile", "mounts", "features", "runArgs",
                         "privileged", "initializeCommand", "postCreateCommand", "postStartCommand",
                         "onCreateCommand", "postAttachCommand", "updateContentCommand", "capAdd"}
            if forbidden.intersection(data):
                raise ValueError("Only declarative environment settings are supported. Choose an approved image explicitly.")
            env = data.get("customizations", {}).get("goldenhoop", {}).get("environment")
            if not env:
                image = data.get("image", "").split("/")[-1].split(":")[0]
                env = {"javascript-node": "nodejs", "typescript-node": "nodejs", "node": "nodejs",
                       "python": "python", "rust": "rust", "cpp": "ai-coding", "base": "ai-coding"}.get(image)
            if not env:
                raise ValueError("No approved development environment for this devcontainer image")
            variables = data.get("containerEnv", {})
            if not isinstance(variables, dict) or any(not isinstance(x, str) or "${" in x for x in variables.values()):
                raise ValueError("Environment variables must be literal non-secret strings")
            return env, variables
    for name, env in [("Cargo.toml", "rust"), ("package.json", "nodejs"),
                      ("pyproject.toml", "python"), ("requirements.txt", "python")]:
        if (root / name).is_file():
            return env, {}
    return "ai-coding", {}


def changes(base, local, remote):
    """Compute a three-way incremental push. Preserve divergent remote edits."""
    put, remove, conflict = [], [], []
    for name in sorted(set(base) | set(local)):
        before, current, there = base.get(name), local.get(name), remote.get(name)
        if current in (there, before):
            continue
        if there != before:
            conflict.append(name)
        elif current is None:
            remove.append(name)
        else:
            put.append(name)
    return {"upload": put, "remove": remove, "conflicts": conflict}


_TREE = """import hashlib,json,os,sys,stat
skip=set(json.loads(sys.argv[1]))
entries={}
for root,dirs,files in os.walk("."):
 dirs[:]=[d for d in dirs if d.lower() not in skip and not os.path.islink(os.path.join(root,d))]
 for name in files:
  p=os.path.join(root,name)
  if name.lower() in skip or not stat.S_ISREG(os.lstat(p).st_mode):continue
  with open(p,"rb") as f:
   h=hashlib.sha256()
   while data:=f.read(262144):h.update(data)
  entries[p[2:]]=h.hexdigest()
  if len(entries)>12000:raise ValueError("Too many files")
print(json.dumps(entries))
"""

def _receipt(result):
    job = result.execution
    if (job.get("state") != "succeeded" or job.get("exit_code") != 0
            or job.get("cleanup") != "complete" or job.get("output_truncated")):
        raise ProtocolError("Remote operation failed or was truncated, inspect execution " + job["id"])
    return result


class Development:
    """Remote commands never fall back to local execution. Source exchange is always explicit."""

    def __init__(self, client, workspace_id):
        self.client = client
        self.id = identity(workspace_id)
        self.path = BASE + "/" + self.id
        self.sandbox_id = None

    @classmethod
    def create(cls, client, name, *, directory=None, environment=None, network="offline", **resources):
        variables = {}
        if directory is not None and environment is None:
            environment, variables = detect_environment(directory)
        request = {"name": name, "environment": environment or "ai-coding", "network": network,
                   "variables": variables, **resources}
        w = client._request("POST", BASE, request)
        if w["settings"]["name"] != name or w["settings"]["network"] != network:
            raise ProtocolError("Development settings changed")
        return cls(client, w["id"])

    def open(self):
        w = self.client._request("POST", self.path + "/open", {}, timeout=320)
        if w["id"] != self.id or w.get("ready") is not True:
            raise ProtocolError("Development workspace not ready")
        sid = identity(w["sandbox"])
        current = self.client.sandbox(sid)
        if current["state"] != "running" or current["id"] != sid or current["profile"] != "kubernetes-gvisor":
            raise ProtocolError("Development session identity or placement differs")
        self.sandbox_id = sid
        return self

    def _active(self):
        if not self.sandbox_id:
            raise ProtocolError("Open a remote session first")
        return self.sandbox_id

    def run(self, argv, *, key=None, timeout=900, save=True):
        """Send literal argv to the sandbox. A failure never launches a local process."""
        if not isinstance(argv, list) or not argv or any(not isinstance(s, str) for s in argv):
            raise ValueError("Pass a nonempty argument list")
        command = {"argv": argv, "cwd": "/workspace/project", "timeout_seconds": timeout}
        result = self.client.run(self._active(), command, key)
        if result.execution["sandbox_id"] != self.sandbox_id:
            raise ProtocolError("Unexpected execution owner")
        if save:
            self.save()
        return _receipt(result)

    def save(self, *, close=False):
        sid = self._active()
        action = "/close" if close else "/save"
        w = self.client._request("POST", self.path + action, {"sandbox_id": sid}, timeout=320)
        if w["id"] != self.id or w["version"] < 1 or w["sandbox"] != (None if close else sid):
            raise ProtocolError("Unexpected checkpoint response")
        if close:
            if self.client.sandbox(sid)["cleanup"] != "complete":
                raise ProtocolError("Remote compute collection unconfirmed")
            self.sandbox_id = None
        return w["version"]

    def _remote(self):
        result = self.run(["/usr/bin/python3", "-I", "-S", "-c", _TREE, json.dumps(sorted(_UNSAFE))], save=False)
        tree = json.loads(result.stdout)
        return {n: digest for n, digest in tree.items() if source_path(n)}

    def _baseline(self):
        from ._protocol import ApiError
        try:
            manifest = json.loads(self.client.read_file(self._active(), ".dev-cache/source.json"))
        except ApiError as error:
            if error.status != 404:
                raise
            return {}
        if not isinstance(manifest, dict) or any(not source_path(n) for n in manifest):
            raise ProtocolError("Unsafe remote manifest")
        return manifest

    def push(self, directory, *, approved, allow_removals=False):
        """Send changes from a previously reviewed manifest. Stop before writing on conflicts."""
        root = Path(directory).resolve(strict=True)
        local = source_manifest(root)
        if local != approved:
            raise ValueError("Checkout changed since the transfer was reviewed")
        remote = self._remote()
        plan = changes(self._baseline(), local, remote)
        if plan["conflicts"] or (plan["remove"] and not allow_removals):
            raise ValueError("Source conflict or deletion needs review", plan)
        sid = self._active()
        for name in plan["upload"]:
            value = _read(root, name)
            if _hash(value) != local[name]:
                raise ValueError("File changed during upload", name)
            self.client.write_file(sid, "project/" + name, value)
        for name in plan["remove"]:
            self.client.remove_file(sid, "project/" + name)
        actual = self._remote()
        if (any(actual.get(n) != local[n] for n in plan["upload"])
                or any(n in actual for n in plan["remove"])):
            raise ProtocolError("Remote source verification failed")
        self.client.write_file(sid, ".dev-cache/source.json", json.dumps(local, sort_keys=True).encode())
        return {**plan, "version": self.save()}

    def export_changes(self, destination):
        """Export verified new and modified files into a new directory for review. Never overwrite a checkout."""
        target = Path(destination)
        before = self._baseline()
        current = self._remote()
        added = [n for n, v in current.items() if before.get(n) != v]
        if len(added) > 12000 or len(set(n.casefold() for n in added)) != len(added):
            raise ProtocolError("Remote source manifest is too large or ambiguous")
        target.mkdir(mode=0o700, exist_ok=False)
        total = 0
        for name in added:
            data = self.client.read_file(self._active(), "project/" + name)
            total += len(data)
            if _hash(data) != current[name] or total > _TOTAL:
                raise ProtocolError("Remote export exceeded budget or changed before verification")
            path = target / PurePosixPath(name)
            path.parent.mkdir(parents=True, exist_ok=True)
            with path.open("xb") as f:
                f.write(data)
        return {"files": sorted(added), "removed": sorted(before.keys() - current.keys())}

    def cargo_locked(self, *args):
        """Fetch only hashed crates.io packages remotely, then build without a Git index."""
        helper = Path(__file__).with_name("_dev_cargo.py").read_text(encoding="utf-8")
        self.run(["/usr/bin/python3", "-I", "-S", "-c", helper], save=False)
        return self.run(["cargo", "--config", 'source.crates-io.replace-with="workspace"',
                         "--config", 'source.workspace.directory="/workspace/.dev-cache/vendor"',
                         *args, "--locked", "--offline"])

    def change_domains(self, *, add=(), remove=()):
        """Apply an approved change using the current network revision."""
        url = self.path + "/allowlist"
        state = self.client._request("GET", url)
        return self.client._request("PUT", url, {"expected_revision": state["revision"],
                                           "add": list(add), "remove": list(remove)})

    def capacity(self, workspace_mib=None):
        """Observe a live directory or submit an absolute size in MiB. Requests never replace the sandbox."""
        sid = self._active()
        if workspace_mib is not None and (type(workspace_mib) is not int or not 1 <= workspace_mib <= 262144):
            raise ValueError("Use a positive whole number of MiB within the sandbox memory limit (at most 262144)")
        state = self.client._request("POST", self.path + "/resize",
                                     {"sandbox_id": sid, "workspace_mib": workspace_mib})
        if (state.get("sandbox_id") != sid
                or not 0 < state["workspace_mib"] <= state["requested_mib"] <= state["maximum_mib"] <= 262144
                or (workspace_mib is not None and state["requested_mib"] != workspace_mib)):
            raise ProtocolError("Invalid live workspace measurement")
        return state

    def resize(self, workspace_mib, *, timeout=50):
        """Increase tmpfs in place. A timeout leaves the original sandbox running."""
        if workspace_mib is None:
            raise ValueError("Supply the requested workspace size in MiB")
        deadline = time.monotonic() + timeout
        state = self.capacity(workspace_mib)
        while state["workspace_mib"] != workspace_mib:
            if state["requested_mib"] != workspace_mib or time.monotonic() >= deadline:
                raise ProtocolError("Live capacity not confirmed. Check capacity() again.")
            time.sleep(0.75)
            state = self.capacity()
        return state

    def expand(self, memory_mib):
        """Verify a larger session before closing this one. Processes must have finished."""
        sid = self._active()
        state = self.client._request("POST", self.path + "/expand",
                                     {"sandbox_id": sid, "memory_mib": memory_mib,
                                      "confirm_restart": True}, timeout=320)
        replacement = identity(state["sandbox"])
        if (state["id"] != self.id or not state["ready"] or sid == replacement
                or state["workspace_mib"] < memory_mib // 2
                or self.client.sandbox(sid)["cleanup"] != "complete"):
            raise ProtocolError("Workspace expansion not confirmed")
        self.sandbox_id = replacement
        return state
