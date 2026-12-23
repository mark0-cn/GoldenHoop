"""Shared protocol validation; no network or resource management here."""
from __future__ import annotations

import base64
import binascii
import ipaddress
import json
import hashlib
from dataclasses import asdict, dataclass, field
from typing import Any
from urllib.parse import urlsplit
from uuid import UUID

Json = dict[str, Any]
TERMINAL = frozenset(("succeeded", "failed", "cancelled", "timed_out"))
MAX_BODY = 24 * 1024 * 1024
MAX_FILE = 16 * 1024 * 1024
MAX_FRAME = 2 * 1024 * 1024


class Error(Exception):
    """Base error; neither waiting nor observation failures cancel work."""


class ProtocolError(Error):
    pass


class TransportError(Error):
    def __init__(self):
        super().__init__("API transport is unavailable")


class ApiError(Error):
    def __init__(self, status: int, payload: Json):
        self.status, self.code, self.retryable = status, payload["code"], payload.get("retryable", False)
        self.payload = payload
        super().__init__(f"HTTP {status}: {self.code}: {payload['message']}")


class WaitTimeout(Error):
    def __init__(self, identity: str):
        self.identity = identity
        super().__init__(f"wait deadline exceeded for {identity}; operation was not cancelled")


class UncertainRequest(Error):
    def __init__(self, key: str):
        self.idempotency_key = key
        super().__init__(f"request outcome is unknown; retry the same request with idempotency key {key}")


class ObservationError(Error):
    def __init__(self, execution_id: str, error: Error):
        self.execution_id, self.error = execution_id, error
        super().__init__(f"execution {execution_id} observation failed: {error}")


class CodeObservationError(Error):
    def __init__(self, run_id: str, error: Error):
        self.run_id, self.error = run_id, error
        super().__init__(f"code run {run_id} observation failed: {error}")


class ArtifactError(Error):
    def __init__(self, artifact_id: str, error: Error):
        self.artifact_id, self.error = artifact_id, error
        super().__init__(f"artifact {artifact_id} operation failed: {error}")


@dataclass(frozen=True)
class CreateSnapshot:
    kind: str


@dataclass(frozen=True)
class CreateTemplate:
    name: str


@dataclass(frozen=True)
class TemplateSpec:
    defaults: CreateSandbox | Json
    startup: Command | Json | None = None


@dataclass(frozen=True)
class PublishTemplateVersion:
    snapshot_id: str
    definition: TemplateSpec | Json
    expected_current: str | None = None


@dataclass(frozen=True)
class AllocateTemplateVersion:
    version_id: str


@dataclass(frozen=True)
class RestoreSnapshot:
    target: CreateSandbox


class SessionControlError(Error):
    def __init__(self, execution_id: str, sequence: int, error: Error):
        self.execution_id, self.sequence, self.error = execution_id, sequence, error
        super().__init__(f"session {execution_id} control {sequence} could not be confirmed: {error}; replay only the same sequence and content")


class CleanupError(Error):
    def __init__(self, sandbox_id: str, original: BaseException | None, error: BaseException):
        self.sandbox_id, self.original, self.error = sandbox_id, original, error
        super().__init__(f"sandbox {sandbox_id} cleanup is unconfirmed: {error}")


@dataclass(frozen=True)
class CreateSandbox:
    @classmethod
    def from_template(cls, name: str, **options) -> "CreateSandbox":
        """Use a version-one catalog image prepared on the execution host."""
        if name not in {"python", "nodejs", "rust", "browser", "office", "ai-coding", "data-analysis", "vscode"}:
            raise ProtocolError("unknown Docker catalog template")
        return cls("local-gvisor", f"goldenhoop-env/{name}:1", **options)

    profile: str
    image: str
    ttl_seconds: int = 1800
    resources: Json = field(default_factory=lambda: {"cpu_millis": 1000, "memory_bytes": 1073741824, "pids": 256})
    required_capabilities: list[str] = field(default_factory=list)
    network: Json = field(default_factory=lambda: {"default_action": "deny", "rules": []})
    metadata: dict[str, str] = field(default_factory=dict)
    child_budget: Json | None = None
    feature_limit: list[str] | None = None
    gpu_count: int | None = None


@dataclass(frozen=True)
class CreateIsolatedSession:
    image: str | None = None
    resources: Json = field(default_factory=lambda: {"cpu_millis": 1000, "memory_bytes": 1073741824, "pids": 256})
    ttl_seconds: int | None = None
    required_capabilities: list[str] = field(default_factory=list)
    child_budget: Json | None = None
    feature_limit: list[str] | None = None
    network: Json | None = None
    metadata: dict[str, str] = field(default_factory=dict)


@dataclass(frozen=True)
class Command:
    argv: list[str]
    cwd: str = "/workspace"
    env: dict[str, str] = field(default_factory=dict)
    timeout_seconds: int = 300
    max_output_bytes: int = 4 * 1024 * 1024


@dataclass(frozen=True)
class CreateArtifact:
    path: str
    name: str = "artifact.bin"


@dataclass(frozen=True)
class SessionSpec:
    command: Command | Json = field(default_factory=lambda: Command(["/bin/sh"]))
    terminal: dict[str, int] | None = None


@dataclass(frozen=True)
class SessionControl:
    sequence: int
    action: Json

    @classmethod
    def write(cls, sequence: int, data: bytes) -> SessionControl:
        return cls(sequence, {"kind": "write", "data_base64": base64.b64encode(data).decode("ascii")})

    @classmethod
    def close_input(cls, sequence: int) -> SessionControl:
        return cls(sequence, {"kind": "close_input"})

    @classmethod
    def resize(cls, sequence: int, rows: int, columns: int) -> SessionControl:
        return cls(sequence, {"kind": "resize", "size": {"rows": rows, "columns": columns}})


@dataclass(frozen=True)
class RunOutput:
    execution: Json
    stdout: bytes
    stderr: bytes


@dataclass(frozen=True)
class CodeContextSpec:
    language: str = "python"
    cwd: str = "/workspace"


@dataclass(frozen=True)
class CodeRunSpec:
    code: str
    timeout_seconds: int = 60
    max_output_bytes: int = 1024 * 1024


@dataclass(frozen=True)
class CodeRunOutput:
    run: Json
    stdout: str
    stderr: str
    results: list[Json]
    displays: list[Json]
    errors: list[Json]


def body(value: CreateSandbox | CreateIsolatedSession | Command | CreateArtifact | CreateSnapshot | RestoreSnapshot | CreateTemplate | TemplateSpec | PublishTemplateVersion | AllocateTemplateVersion | SessionSpec | SessionControl | CodeContextSpec | CodeRunSpec | Json) -> Json:
    if isinstance(value, PublishTemplateVersion):
        return {"snapshot_id": value.snapshot_id, "definition": body(value.definition), "expected_current": value.expected_current}
    if isinstance(value, TemplateSpec):
        return {"defaults": body(value.defaults), **({"startup": body(value.startup)} if value.startup is not None else {})}
    if isinstance(value, RestoreSnapshot):
        return {"target": body(value.target)}
    result = asdict(value) if isinstance(value, (CreateSandbox, CreateIsolatedSession, Command, CreateArtifact, CreateSnapshot, CreateTemplate, AllocateTemplateVersion, SessionSpec, SessionControl, CodeContextSpec, CodeRunSpec)) else dict(value)
    if isinstance(value, (CreateSandbox, CreateIsolatedSession)):
        for name in ("child_budget", "feature_limit", "ttl_seconds", "image", "network", "gpu_count"):
            if result.get(name) is None:
                result.pop(name, None)
    return result


def preview_ports(value: Json) -> list[int]:
    ports = value.get("ports") if isinstance(value, dict) else None
    if (not isinstance(ports, list) or value.get("kind") != "ports"
            or any(type(p) is not int or not 1024 <= p <= 65535 for p in ports)):
        raise ProtocolError("invalid port inventory")
    return ports


def check_session(value: Any, execution_id: str | None = None, sandbox_id: str | None = None, request: Json | None = None) -> Json:
    try:
        execution = value["execution"]
        identity(execution["id"])
        identity(execution["sandbox_id"])
        if execution_id is not None:
            check_record(execution, execution_id)
        if sandbox_id is not None:
            check_record(execution, sandbox_id, "sandbox_id")
        if not isinstance(value["spec"], dict):
            raise ProtocolError("invalid session specification")
        if request is not None:
            for field, expected in request.get("command", {}).items():
                if value["spec"]["command"].get(field) != expected:
                    raise ProtocolError("session command response mismatch")
            if value["spec"].get("terminal") != request.get("terminal"):
                raise ProtocolError("session terminal response mismatch")
    except (KeyError, TypeError, AttributeError):
        raise ProtocolError("invalid session response") from None
    return value


def check_session_receipt(value: Any, execution_id: str, sequence: int) -> Json:
    if type(sequence) is not int or not 1 <= sequence <= 2**32 - 1:
        raise ProtocolError("invalid session control sequence")
    check_record(value, execution_id, "execution_id")
    if (type(value.get("sequence")) is not int or value.get("sequence") != sequence or value.get("state") not in {"pending", "applied", "rejected", "unknown"}
            or ((value["state"] in {"pending", "applied"}) != (value.get("error") is None))):
        raise ProtocolError("invalid session control receipt")
    return value


def check_artifact_created(value: Any, request: Json, sid: str) -> Json:
    try:
        artifact = value["artifact"]
        identity(artifact["id"])
        if (artifact["sandbox_id"] != sid or artifact["name"] != request.get("name", "artifact.bin")
                or artifact["source_path"] != request["path"] or value["operation"]["resource_id"] != artifact["id"]):
            raise ProtocolError("artifact create response identity mismatch")
    except (KeyError, TypeError):
        raise ProtocolError("invalid artifact create response") from None
    return value


def check_artifact_bytes(metadata: Json, raw: bytes) -> bytes:
    if len(raw) > MAX_FILE or metadata.get("size_bytes") != len(raw) or metadata.get("sha256") != hashlib.sha256(raw).hexdigest():
        raise ProtocolError("artifact content integrity check failed")
    return raw


def identity(value: str) -> str:
    try:
        return str(UUID(str(value)))
    except (ValueError, AttributeError, TypeError):
        raise ProtocolError("invalid resource UUID") from None


def endpoint(base: str, token: str) -> str:
    try:
        parsed = urlsplit(base)
        parsed.port
    except ValueError:
        raise ProtocolError("invalid endpoint") from None
    host = parsed.hostname or ""
    try:
        loopback = host == "localhost" or ipaddress.ip_address(host).is_loopback
    except ValueError:
        loopback = False
    if (parsed.scheme not in ("http", "https") or not parsed.hostname
            or parsed.scheme == "http" and not loopback
            or parsed.username is not None or parsed.password is not None
            or parsed.query or parsed.fragment):
        raise ProtocolError("endpoint requires HTTPS, or HTTP on loopback, without embedded credentials/query")
    if not 32 <= len(token) <= 512 or any(not 33 <= ord(c) <= 126 for c in token):
        raise ProtocolError("invalid API token format")
    return base.rstrip("/") + "/"


def key_headers(key: str | None) -> dict[str, str]:
    if key is None:
        return {}
    if not 1 <= len(key) <= 128 or any(not 33 <= ord(c) <= 126 for c in key):
        raise ProtocolError("invalid idempotency key")
    return {"idempotency-key": key}


def decode_json(status: int, raw: bytes) -> Any:
    if not raw and status in (401, 403, 404, 503):
        code = {401: "unauthorized", 403: "forbidden", 404: "not_found", 503: "backend_unavailable"}[status]
        raise ApiError(status, {"code": code, "message": code.replace("_", " "), "retryable": status == 503})
    try:
        value = json.loads(raw) if raw else None
    except (ValueError, UnicodeDecodeError):
        raise ProtocolError("invalid JSON response") from None
    if not 200 <= status < 300:
        if not isinstance(value, dict) or not isinstance(value.get("code"), str) or not isinstance(value.get("message"), str):
            raise ProtocolError("invalid API error envelope")
        raise ApiError(status, value)
    return value


def check_record(record: Any, expected: str, field: str = "id") -> Json:
    if not isinstance(record, dict) or record.get(field) != expected:
        raise ProtocolError("response identity mismatch")
    return record


def check_created(value: Any, request: Json) -> Json:
    try:
        sandbox = value["sandbox"]
        if (identity(sandbox["id"]) != value["operation"]["resource_id"]
                or sandbox["profile"] != request["profile"] or sandbox["image"] != request["image"]):
            raise ProtocolError("create response identity mismatch")
        count = sandbox.get("gpu_count")
        if (count is not None and type(count) is not int) or count != request.get("gpu_count"):
            raise ProtocolError("create response GPU count mismatch")
    except (KeyError, TypeError):
        raise ProtocolError("invalid create response") from None
    return value


def binary(data: str, maximum: int) -> bytes:
    try:
        value = base64.b64decode(data, validate=True)
    except (ValueError, binascii.Error, TypeError):
        raise ProtocolError("invalid binary encoding") from None
    if len(value) > maximum:
        raise ProtocolError("binary payload exceeds requested limit")
    return value


class SseDecoder:
    """Bounded incremental decoder. Commit a cursor only after a whole frame."""
    def __init__(self, execution_id: str, after: int = 0, *, event_type: str = "execution", identity_field: str = "execution_id", maximum: int = MAX_FRAME):
        self.execution_id, self.cursor = execution_id, after
        self.event_type, self.identity_field, self.maximum = event_type, identity_field, maximum
        self.pending = bytearray()
        self.data: list[str] = []
        self.data_size = 0
        self.kind = self.event_id = ""

    def feed(self, chunk: bytes):
        for start in range(0, len(chunk), 65536):
            yield from self._feed_chunk(chunk[start:start+65536])

    def _feed_chunk(self, chunk: bytes):
        self.pending.extend(chunk)
        while True:
            end = self.pending.find(b"\n")
            if end < 0:
                break
            if end > self.maximum:
                raise ProtocolError("SSE line exceeds limit")
            raw = self.pending[:end]
            del self.pending[:end + 1]
            try:
                line = raw.decode("utf-8").removesuffix("\r")
            except UnicodeDecodeError:
                raise ProtocolError("invalid UTF-8 SSE frame") from None
            if not line:
                if self.data:
                    if self.kind == "error":
                        decode_json(503, "\n".join(self.data).encode())
                    if self.kind != self.event_type:
                        raise ProtocolError("unexpected SSE event type")
                    value = decode_json(200, "\n".join(self.data).encode())
                    if (not isinstance(value, dict) or value.get(self.identity_field) != self.execution_id
                            or type(value.get("sequence")) is not int or value.get("sequence") != self.cursor + 1
                            or self.event_id != f"{self.execution_id}:{self.cursor + 1}"):
                        raise ProtocolError("event identity or sequence mismatch")
                    self.cursor += 1
                    yield value
                self.data.clear()
                self.data_size = 0
                self.kind = self.event_id = ""
            elif line.startswith("data:"):
                value = line[5:].removeprefix(" ")
                self.data.append(value)
                self.data_size += len(raw) + 1
            elif line.startswith("id:"):
                self.event_id = line[3:].lstrip(" ")
            elif line.startswith("event:"):
                self.kind = line[6:].lstrip(" ")
            if self.data_size > self.maximum:
                raise ProtocolError("SSE frame exceeds limit")
        if len(self.pending) + self.data_size > self.maximum:
            raise ProtocolError("SSE frame exceeds limit")

    def finish(self):
        if self.pending or self.data:
            raise TransportError()


class Collector:
    def __init__(self, sandbox_id: str, execution_id: str, limit: int):
        if type(limit) is not int or not 1 <= limit <= 64 * 1024 * 1024:
            raise ProtocolError("invalid execution output limit")
        self.sandbox_id, self.execution_id, self.limit = sandbox_id, execution_id, limit
        self.cursor = 0
        self.stdout, self.stderr = bytearray(), bytearray()

    def accept(self, event: Json) -> RunOutput | None:
        self.cursor = event["sequence"]
        kind, data = event.get("kind"), event.get("data")
        if not isinstance(data, dict):
            raise ProtocolError("invalid event payload")
        if kind in ("stdout", "stderr"):
            if data.get("encoding") != "base64":
                raise ProtocolError("unsupported output encoding")
            decoded = binary(data.get("data"), self.limit - len(self.stdout) - len(self.stderr))
            (self.stdout if kind == "stdout" else self.stderr).extend(decoded)
        elif kind == "completed":
            check_record(data, self.execution_id)
            if (data.get("sandbox_id") != self.sandbox_id or data.get("state") not in TERMINAL
                    or data.get("cleanup") != "complete"
                    or data.get("state") == "succeeded" and data.get("exit_code") != 0):
                raise ProtocolError("completion lacks a matching terminal result and cleanup")
            return RunOutput(data, bytes(self.stdout), bytes(self.stderr))
        return None
