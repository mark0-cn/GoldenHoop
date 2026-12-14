"""Metadata for one generation of a workspace desktop."""
from dataclasses import dataclass, field
from datetime import datetime
from typing import Literal, TypedDict

import httpx

from ._protocol import CreateSandbox, Json, ProtocolError, identity
from . import protocol as wire


def sandbox_request(defaults: object, size: str = "1024x768", idle_seconds: int | None = None,
                    retention_seconds: int | None = None) -> CreateSandbox:
    image = defaults.get("image") if isinstance(defaults, dict) else None
    if (not isinstance(image, str) or not image.startswith("sha256:")
            or len(image) != 71 or any(c not in "0123456789abcdef" for c in image[7:])):
        raise ProtocolError("installation has no verified desktop image")
    metadata = {} if size == "1024x768" else {"desktop.size": size}
    if idle_seconds is not None:
        if type(idle_seconds) is not int or not wire.DESKTOP_MIN_IDLE_SECONDS <= idle_seconds <= wire.DESKTOP_MAX_IDLE_SECONDS:
            raise ProtocolError(f"idle interval must be between {wire.DESKTOP_MIN_IDLE_SECONDS} and {wire.DESKTOP_MAX_IDLE_SECONDS} seconds")
        metadata["desktop.idle_seconds"] = str(idle_seconds)
    if retention_seconds is not None:
        if type(retention_seconds) is not int or not wire.DESKTOP_MIN_RETENTION_SECONDS <= retention_seconds < 2**32:
            raise ProtocolError("retention interval must be at least one hour")
        metadata["desktop.retention_seconds"] = str(retention_seconds)
    if idle_seconds is not None or retention_seconds is not None:
        metadata["desktop.policy"] = "v1"
    return CreateSandbox("local-firecracker", image, ttl_seconds=wire.DESKTOP_TTL_SECONDS, metadata=metadata,
                         resources={"cpu_millis": 1000, "memory_bytes": 536870912, "pids": 256},
                         required_capabilities=["commands", "files", "memory_snapshot", "network_isolation"])


def check_standby(pool: Json, request: CreateSandbox) -> None:
    """Reject an incompatible pool before transferring a private sandbox."""
    template = pool["spec"]["template"]
    if (request.metadata or template.get("profile") != request.profile or template.get("image") != request.image
            or template.get("resources") != request.resources
            or "memory_snapshot" not in template.get("required_capabilities", [])):
        raise ProtocolError("expected a default desktop pool for the installed image")


def standby_seconds(claim: Json, request: CreateSandbox) -> int:
    """Derive a replay-stable timeout from the original claim, never the local clock."""
    sandbox = claim["allocation"]["sandbox"]
    expiry = datetime.fromisoformat(sandbox["expires_at"])
    taken = datetime.fromisoformat(claim["claimed_at"])
    remaining = int(expiry.timestamp()) - int(taken.timestamp())
    if (sandbox.get("profile") != request.profile or sandbox.get("image") != request.image
            or sandbox.get("resources") != request.resources
            or remaining < 2 * wire.DESKTOP_SNAPSHOT_RESERVE_SECONDS):
        raise ProtocolError("desktop standby claim differs from the expected template")
    return min(wire.DESKTOP_SERVICE_SECONDS, remaining - wire.DESKTOP_SNAPSHOT_RESERVE_SECONDS)


class WorkspaceDesktop(TypedDict):
    """A workspace keeps its ID across restores; its sandbox and generation change."""
    workspace_id: str
    sandbox_id: str
    generation: int
    transport: Literal["novnc"]


def resource_id(value: object) -> str:
    if not isinstance(value, str):
        raise ProtocolError("desktop resource ID must be a UUID string")
    uid = identity(value)
    if uid == "00000000-0000-0000-0000-000000000000":
        raise ProtocolError("desktop resource ID is nil")
    return uid


def _generation(value: object) -> int:
    if type(value) is not int or not 1 <= value < 2**64:
        raise ProtocolError("invalid desktop generation")
    return value


def record(value: object, expected: str) -> WorkspaceDesktop:
    if not isinstance(value, dict) or resource_id(value.get("workspace_id")) != expected:
        raise ProtocolError("workspace desktop identity mismatch")
    if value.get("transport") != "novnc":
        raise ProtocolError("unsupported desktop transport")
    return WorkspaceDesktop(workspace_id=expected, sandbox_id=resource_id(value.get("sandbox_id")),
                            generation=_generation(value.get("generation")), transport="novnc")


def desktop_socket_path(desktop: WorkspaceDesktop) -> str:
    """Append this path to the installation base URL, keeping any deployment prefix.

    The path carries no credential and does not grant a connection.
    """
    wid, generation = resource_id(desktop["workspace_id"]), _generation(desktop["generation"])
    return f"/v1/workspaces/{wid}/desktop/{generation}/socket"


@dataclass(frozen=True, slots=True)
class DesktopViewerLink:
    """Pass .url directly to a browser. It contains a short-lived, one-time ticket."""
    url: str = field(repr=False)


def expected_binding(desktop: WorkspaceDesktop) -> WorkspaceDesktop:
    if not isinstance(desktop, dict):
        raise ProtocolError("invalid desktop binding")
    return record(desktop, resource_id(desktop.get("workspace_id")))


def ticket_path(expected: WorkspaceDesktop, current: WorkspaceDesktop) -> str:
    if expected != current:
        raise ProtocolError("desktop binding is no longer current")
    return f"v1/workspaces/{expected['workspace_id']}/desktop/{expected['generation']}"


def viewer_link(base: httpx.URL, path: str, value: object, authorization: str) -> DesktopViewerLink:
    if not isinstance(value, dict) or set(value) != {"ticket"}:
        raise ProtocolError("invalid desktop ticket response")
    ticket = value["ticket"]
    if (not isinstance(ticket, str) or len(ticket) != 64
            or any(c not in "0123456789abcdef" for c in ticket)
            or authorization.removeprefix("Bearer ") == ticket):
        raise ProtocolError("invalid desktop ticket")
    return DesktopViewerLink(str(base.join(path + "/viewer").copy_with(fragment="ticket=" + ticket)))

class DesktopLifecycleState(TypedDict):
    """The last bound sandbox ID remains visible while the VM is hibernated."""
    workspace_id: str
    sandbox_id: str
    generation: int
    phase: Literal["active", "hibernating", "hibernated", "resuming", "discarding", "discarded", "failed", "unavailable"]


def lifecycle_path(workspace: str, generation: int, action: str) -> str:
    return f"v1/workspaces/{resource_id(workspace)}/desktop/{_generation(generation)}/{action}"


def lifecycle(value: object, wid: str, generation: int | None = None,
              *, resume: bool = False) -> DesktopLifecycleState:
    if not isinstance(value, dict) or resource_id(value.get("workspace_id")) != wid:
        raise ProtocolError("workspace lifecycle identity mismatch")
    sandbox, current = resource_id(value.get("sandbox_id")), _generation(value.get("generation"))
    if (current == 1) != (sandbox == wid) or (generation is not None and current != generation
                                               and not (resume and current == generation + 1)):
        raise ProtocolError("desktop lifecycle binding or generation mismatch")
    phase = value.get("phase")
    if phase not in ("active", "hibernating", "hibernated", "resuming", "discarding", "discarded", "failed", "unavailable"):
        raise ProtocolError("invalid desktop lifecycle phase")
    return DesktopLifecycleState(workspace_id=wid, sandbox_id=sandbox, generation=current, phase=phase)


def discard_result(value: object, wid: str, generation: int) -> DesktopLifecycleState:
    state = lifecycle(value, wid, generation)
    if state["phase"] not in ("discarding", "discarded"):
        raise ProtocolError("invalid discard acknowledgement")
    return state
