"""High-level named sandboxes. Existing client methods remain available."""
from __future__ import annotations

import shlex
from uuid import uuid4

from .client import Client
from ._protocol import CleanupError, Command, ProtocolError, identity


class Sandbox:
    """A borrowed connection detaches on close. An owned sandbox confirms cleanup."""

    def __init__(self, client: Client, sid: str, *, owned: bool):
        self.client, self.id, self.owned = client, identity(sid), owned
        self._closed = False
        self._delete_key = str(uuid4())

    @classmethod
    def create(cls, environment: str, *, client: Client | None = None, key: str | None = None, **options):
        """Create a managed sandbox. Its stable ID survives save, stop and resume.
        Closing this client handle detaches it. Explicitly stop or delete the run.
        """
        from .managed import ManagedSandbox
        return ManagedSandbox.create(environment, client=client, key=key, **options)

    @classmethod
    def connect(cls, logical_id: str, *, client: Client | None = None):
        """Read a saved or live sandbox without implicitly starting it."""
        from .managed import ManagedSandbox
        return ManagedSandbox.connect(logical_id, client=client)

    def _open(self):
        if self._closed:
            raise ProtocolError("sandbox handle closed")

    def run(self, argv, *, key: str | None = None, **options):
        """A command string is split into literal arguments, without a shell."""
        self._open()
        if isinstance(argv, str):
            argv = shlex.split(argv)
        return self.client.run(self.id, Command(list(argv), **options), key)

    def upload(self, path: str, data: bytes):
        self._open()
        return self.client.upload_file(self.id, path, data)

    def download(self, path: str) -> bytes:
        self._open()
        return b"".join(self.client.download_file(self.id, path))

    def close(self):
        if self._closed:
            return
        if self.owned:
            op = self.client.terminate(self.id, self._delete_key)
            self.client.wait_operation(op["id"])
            state = self.client.sandbox(self.id)
            if state.get("cleanup") != "complete" or state.get("state") not in ("terminated", "failed"):
                raise ProtocolError("sandbox cleanup is not confirmed")
        self._closed = True

    def __enter__(self):
        self._open()
        return self

    def __exit__(self, exc_type, exc, traceback):
        try:
            self.close()
        except BaseException as error:
            raise CleanupError(self.id, exc, error) from error


class Sandboxes:
    def __init__(self, client: Client):
        self.client = client

    def create(self, environment: str, *, key: str | None = None, timeout: float = 180, **options: int) -> Sandbox:
        """Only a fresh receipt owns cleanup. Replays detach on close."""
        request_key = str(uuid4()) if key is None else key
        result = self.client.create_environment(environment, request_key, **options)
        # An internally generated key is unique even across transparent transport retries.
        owned = key is None or result.get("admission") == "new"
        sandbox = Sandbox(self.client, result["sandbox"]["id"], owned=owned)
        try:
            op = self.client.wait_operation(result["operation"]["id"], timeout=timeout)
            state = self.client.sandbox(sandbox.id)
            if (op["resource_id"] != sandbox.id or state["state"] != "running"
                    or state["image"] != result["sandbox"]["image"] or state["profile"] != result["sandbox"]["profile"]):
                raise ProtocolError("unexpected environment identity or state")
            return sandbox
        except BaseException as error:
            error.sandbox_id = sandbox.id
            error.operation_id = result["operation"]["id"]
            error.idempotency_key = request_key
            if hasattr(error, "add_note"):
                error.add_note(f"Sandbox {sandbox.id}, operation {error.operation_id}")
            sandbox.__exit__(type(error), error, error.__traceback__)
            raise

    def launch(self, environment: str, *, key: str | None = None, **options):
        """Launch with display, persistence, variables and other workbench options."""
        return Sandbox.create(environment, client=self.client, key=key, **options)

    def connect(self, sandbox_id: str) -> Sandbox:
        if self.client.sandbox(sandbox_id)["state"] != "running":
            raise ProtocolError("sandbox is not running")
        return Sandbox(self.client, sandbox_id, owned=False)


class GoldenHoop(Client):
    @property
    def sandboxes(self) -> Sandboxes:
        return Sandboxes(self)
