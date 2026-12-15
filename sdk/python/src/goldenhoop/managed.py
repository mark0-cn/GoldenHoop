"""Managed sandbox handles. Keep explicit ownership of each transition."""
from __future__ import annotations

import re
import time
from uuid import uuid4

from .agent import Sandbox
from .client import Client
from .desktop import Desktop
from ._protocol import ProtocolError, WaitTimeout
from ._workbench import SandboxBinding, binding


def _mib(value):
    if type(value) is int and value > 0:
        return value
    match = re.fullmatch(r"([1-9][0-9]*)(MiB|GiB)", str(value))
    if not match:
        raise ValueError("use integer MiB or an explicit size such as 4GiB")
    return int(match[1]) * (1024 if match[2] == "GiB" else 1)


def _options(values):
    result = dict(values)
    for friendly, wire, parse in (
        ("memory", "memory_mib", _mib), ("disk", "workspace_mib", _mib),
        ("cpu", "cpu_millis", lambda v: int(v * 1000)),
        ("persistent", "persistence", lambda v: "files" if v else "temporary"),
    ):
        if friendly in result:
            if wire in result:
                raise ValueError(f"specify only one of {friendly} and {wire}")
            raw = result.pop(friendly)
            if friendly == "persistent" and type(raw) is not bool:
                raise ValueError("persistent must be a boolean")
            if friendly == "cpu" and (type(raw) not in (int, float) or not 0.25 <= raw <= 8 or raw * 1000 % 1):
                raise ValueError("invalid CPU request")
            result[wire] = parse(raw)
    return result


class ProjectFiles:
    """Use project-relative paths for development, workspace-relative paths on KVM."""
    def __init__(self, owner):
        self._owner = owner

    def _path(self, name):
        if (not isinstance(name, str) or not name or "\\" in name
                or any(p in ("", ".", "..") for p in name.split("/"))):
            raise ValueError("expected a relative file path")
        return name if self._owner.binding["persistence"] == "memory" else "project/" + name

    def upload(self, name: str, contents: bytes):
        """Send explicit bytes. There is no implicit scan of the host filesystem."""
        return self._owner.client.upload_file(self._owner._run_id(), self._path(name), contents)

    def download(self, name: str) -> bytes:
        return b"".join(self._owner.client.download_file(self._owner._run_id(), self._path(name)))

    def list(self, name: str | None = None):
        root = "." if self._owner.binding["persistence"] == "memory" else "project"
        return self._owner.client.list_files(self._owner._run_id(), self._path(name) if name else root)


class ManagedSandbox:
    """A durable handle with explicit lifecycle control and no automatic resource deletion."""

    def __init__(self, client: Client, current: SandboxBinding, *, owns_client=False):
        self.client = client
        self._current = dict(binding(current))
        self._owns_client = owns_client
        self._closed = self._deleted = False
        self.files = ProjectFiles(self)

    @classmethod
    def create(cls, environment: str, *, client: Client | None = None, key: str | None = None, **options):
        request_key = str(uuid4()) if key is None else key
        spec = _options(options)
        connection = client or Client.from_env()
        try:
            current = connection.launch_sandbox(environment, key=request_key, **spec)
            return cls(connection, current, owns_client=client is None)
        except Exception as exc:
            exc.idempotency_key = request_key
            if client is None:
                connection.close()
            raise

    @classmethod
    def connect(cls, logical_id: str, *, client: Client | None = None):
        connection = client or Client.from_env()
        try:
            return cls(connection, connection.sandbox_binding(logical_id), owns_client=client is None)
        except BaseException:
            if client is None:
                connection.close()
            raise

    @property
    def id(self):
        return self._current["id"]

    @property
    def sandbox_id(self):
        return self._current["sandbox_id"]

    @property
    def binding(self):
        return dict(self._current)

    def _check(self):
        if self._closed or self._deleted:
            raise ProtocolError("sandbox handle is closed")

    def _run_id(self):
        self._check()
        expected = self._current
        actual = self.client.sandbox_binding(self.id)
        if (not actual["sandbox_id"] or actual["state"] != "running" or expected["state"] != "running"
                or actual["generation"] != expected["generation"] or actual["sandbox_id"] != self.sandbox_id):
            raise ProtocolError("run changed or not running, inspect the sandbox before continuing")
        return actual["sandbox_id"]

    def refresh(self):
        """Explicitly accept a freshly read binding after checking a change."""
        self._check()
        self._current = self.client.sandbox_binding(self.id)
        return self.binding

    def exec(self, argv, **options):
        """Pass arguments directly. Use an explicit shell only for trusted shell scripts."""
        return Sandbox(self.client, self._run_id(), owned=False).run(argv, **options)

    run = exec

    def _apply(self, action, *, discard=False, goal=None, timeout=420):
        self._check()
        previous = self.binding
        current = self.client.sandbox_action(previous, action, discard_unsaved=discard)
        if current is None:
            self._deleted = True
            return None
        expected = previous["generation"] + (1 if action == "resume" else 0)
        deadline = time.monotonic() + timeout
        while goal and current["state"] != goal:
            if current["state"] not in ("hibernating", "resuming", "discarding"):
                raise ProtocolError("unexpected lifecycle response")
            if time.monotonic() >= deadline:
                raise WaitTimeout(self.id)
            time.sleep(1)
            current = self.client.sandbox_binding(self.id)
        if goal and (current["generation"] != expected or
                     current["desktop_workspace_id"] != previous["desktop_workspace_id"]):
            raise ProtocolError("desktop identity changed")
        self._current = current
        return self.binding

    def start(self):
        return self._apply("open")

    def enable_desktop(self):
        """Start an optional graphical session in this very run."""
        self._run_id()
        return self._apply("display")

    @property
    def desktop(self):
        current_run = self._run_id()
        uid = self._current.get("desktop_workspace_id")
        if not uid:
            raise ProtocolError("call enable_desktop on a compatible environment first")
        state = self.client.workspace_desktop_state(uid)
        if (state["sandbox_id"] != current_run or state["workspace_id"] != uid or state["phase"] != "active"):
            raise ProtocolError("desktop does not belong to this run")
        return Desktop(self.client, state)

    def preview(self, port, *, ttl_seconds=600):
        """A short-lived application link. Keep its URL private and revoke it when finished."""
        return self.client.open_interactive_preview(self._run_id(), port, ttl_seconds)

    def save(self):
        return self._apply("save")

    def stop(self, *, discard_unsaved=False):
        """Close a file project with a verified save or hibernate a memory desktop."""
        if self._current["persistence"] == "memory":
            return self.hibernate()
        if self._current["persistence"] == "temporary":
            return self.delete(discard_unsaved=discard_unsaved)
        return self._apply("close")

    def hibernate(self, *, timeout=420):
        return self._apply("hibernate", goal="hibernated", timeout=timeout)

    def resume(self, *, timeout=420):
        if self._current["persistence"] == "files":
            return self.start()
        return self._apply("resume", goal="running", timeout=timeout)

    def clone(self, name: str, *, version: int | None = None, key: str):
        """Return a stopped file copy. No outbound grants or automatic commands are copied."""
        self._check()
        history = self.client.sandbox_versions(self.id)
        number = history["version"] if version is None else version
        original = next((v for v in history["items"] if v["version"] == number), None)
        if not original:
            raise ValueError("save the project or select a retained version first")
        copy = self.client.clone_sandbox(self.id, name, original, key=key)
        return ManagedSandbox(self.client, copy)

    def delete(self, *, discard_unsaved=False):
        """Explicitly remove this run and all retained file versions. Requires confirmation."""
        self._check()
        if discard_unsaved is not True:
            raise ValueError("set discard_unsaved=True to remove all saved and unsaved content")
        if self._current["state"] == "hibernated":
            self._apply("discard", discard=True, goal="discarded")
        elif self.sandbox_id and self._current["state"] not in ("terminated", "discarded"):
            self._apply("terminate", discard=True)
        if not self._deleted:
            self._apply("delete", discard=True)

    def close(self):
        if self._owns_client and not self._closed:
            self.client.close()
        self._closed = True

    def __enter__(self):
        self._check()
        return self

    def __exit__(self, *args):
        self.close()
