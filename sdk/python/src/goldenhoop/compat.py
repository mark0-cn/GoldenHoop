"""Opt-in helpers for common E2B and Daytona call shapes on a GoldenHoop service.

This is a source adapter, not a replacement distribution. Absolute paths must stay
under /workspace. Shell strings are sent only to the caller's sandbox.
"""
from __future__ import annotations

from dataclasses import dataclass
from pathlib import PurePosixPath

from .agent import GoldenHoop
from ._protocol import ProtocolError


def _path(path: str) -> str:
    target = PurePosixPath(path)
    if target.is_absolute():
        target = target.relative_to("/workspace")
    if not target.parts or ".." in target.parts or "\\" in path:
        raise ValueError("expected a workspace-relative file path")
    return str(target)


@dataclass(frozen=True)
class CommandResult:
    stdout: str
    stderr: str
    exit_code: int

    @property
    def result(self) -> str:
        return self.stdout + self.stderr


class _Commands:
    def __init__(self, handle):
        self.handle = handle

    def run(self, cmd: str, *, cwd: str = "/workspace", timeout: int = 300) -> CommandResult:
        if not isinstance(cmd, str) or not cmd:
            raise ValueError("provide a shell command")
        if cwd != "/workspace":
            cwd = "/workspace/" + _path(cwd)
        output = self.handle.run(["/bin/sh", "-c", cmd], cwd=cwd, timeout_seconds=timeout)
        execution = output.execution
        if (execution.get("state") not in ("succeeded", "failed") or
                type(execution.get("exit_code")) is not int or execution.get("output_truncated") or
                execution.get("cleanup") != "complete"):
            raise ProtocolError("incomplete command result")
        return CommandResult(output.stdout.decode(errors="replace"),
                             output.stderr.decode(errors="replace"), execution["exit_code"])

    def exec(self, command: str, *, cwd: str = "/workspace", timeout: int = 300) -> CommandResult:
        return self.run(command, cwd=cwd, timeout=timeout)


class _Files:
    def __init__(self, handle):
        self.handle = handle

    def write(self, path: str, data: str | bytes):
        if not isinstance(data, (str, bytes)):
            raise TypeError("expected text or bytes")
        return self.handle.upload(_path(path), data.encode() if isinstance(data, str) else data)

    def read(self, path: str, *, format: str = "text"):
        if format not in ("bytes", "text"):
            raise ValueError("supported formats are text and bytes")
        raw = self.handle.download(_path(path))
        return raw if format == "bytes" else raw.decode()

    def upload_file(self, source: bytes, destination: str):
        if not isinstance(source, bytes):
            raise TypeError("upload_file requires bytes, local paths are not read")
        return self.write(destination, source)

    def download_file(self, path: str) -> bytes:
        return self.read(path, format="bytes")


class Sandbox:
    """Use as a context manager for verified cleanup of a new sandbox."""
    def __init__(self, handle, close_client=False):
        self._handle = handle
        self._close_client = close_client
        self.sandbox_id = self.id = handle.id
        self.commands = self.process = _Commands(handle)
        self.files = self.fs = _Files(handle)

    @classmethod
    def create(cls, template: str = "python", *, timeout: int = 300, client=None):
        service = GoldenHoop.from_env() if client is None else client
        try:
            return cls(service.sandboxes.create(template, ttl_seconds=timeout), client is None)
        except BaseException:
            if client is None:
                service.close()
            raise

    def kill(self):
        self._handle.close()
        if self._close_client:
            self._handle.client.close()

    def __enter__(self):
        return self

    def __exit__(self, *args):
        self.kill()


class Daytona:
    """Common create, process.exec, fs and delete operations."""
    def __init__(self, *, client=None, template: str = "python"):
        self._client = client
        self._template = template

    def create(self, *, timeout: int = 300) -> Sandbox:
        return Sandbox.create(self._template, timeout=timeout, client=self._client)

    @staticmethod
    def delete(sandbox: Sandbox):
        sandbox.kill()
