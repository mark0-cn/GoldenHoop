"""Shared sandbox requests. Require the observed incarnation for every write."""
from __future__ import annotations
from datetime import datetime, timezone
from typing import Any, Literal, NotRequired, TypedDict
from uuid import UUID
from ._protocol import ProtocolError, identity

class VmStatus(TypedDict):
    """Worker observations do not confirm an interactive login."""
    machine: Literal["starting", "running", "stopped", "unknown"]
    display: Literal["disabled", "waiting", "verified", "unknown"]
    guest: Literal["waiting", "agent_ready", "guest_agent_connected", "unverified"]
    observed_at: str | None

class SandboxBinding(TypedDict):
    id: str
    sandbox_id: str | None
    desktop_workspace_id: str | None
    generation: int
    name: str
    environment: str
    desktop: bool
    persistence: Literal["files", "temporary", "memory", "machine"]
    state: str
    startup_execution: str | None
    vm_status: NotRequired[VmStatus]

def checked_id(value: Any) -> str:
    if not isinstance(value, str) or identity(value) != value or not UUID(value).int:
        raise ProtocolError("invalid sandbox identity")
    return value

def binding(value: Any, expected: str | None = None) -> SandboxBinding:
    if not isinstance(value, dict):
        raise ProtocolError("missing sandbox binding")
    current = checked_id(value.get("id"))
    if expected is not None and current != checked_id(expected):
        raise ProtocolError("unexpected logical sandbox")
    if (type(value.get("generation")) is not int or value["generation"] < 0
            or not isinstance(value.get("environment"), str) or not value["environment"]
            or not isinstance(value.get("name"), str) or not isinstance(value.get("state"), str)
            or value.get("persistence") not in ("temporary", "files", "memory", "machine")
            or type(value.get("desktop")) is not bool
            or value["persistence"] == "memory" and not value["desktop"]
            or "sandbox_id" not in value):
        raise ProtocolError("malformed sandbox binding")
    for key in ("sandbox_id", "desktop_workspace_id", "startup_execution"):
        if value.get(key) is not None:
            checked_id(value[key])
    if ((value["state"] == "running" and not value["sandbox_id"])
            or (value["sandbox_id"] and not value["generation"])
            or (value.get("desktop_workspace_id") and not value["desktop"])):
        raise ProtocolError("inconsistent sandbox binding")
    return value

def inventory(data):
    if not isinstance(data, dict) or not isinstance(data.get("items"), list):
        raise ProtocolError("missing sandbox inventory")
    seen = set()
    for row in data["items"]:
        target = binding(row.get("binding") if isinstance(row, dict) else None)["id"]
        if target in seen:
            raise ProtocolError("duplicate sandbox binding")
        seen.add(target)
    return data

def qemu_environment(version_id: str) -> str:
    """A catalog entry is pinned to one immutable image UUID."""
    return "qemu-" + UUID(checked_id(version_id)).hex


def launched(result, spec):
    row = binding(result)
    if (row["environment"] != spec["environment"] or row["persistence"] != spec.get("persistence", "temporary")
            or (spec.get("name") and row["name"] != spec["name"]) or (spec.get("desktop") and not row["desktop"])):
        raise ProtocolError("sandbox launch response mismatch")
    return row

def change(current, action, discard_unsaved):
    binding(current)
    if type(discard_unsaved) is not bool:
        raise ValueError("explicit boolean confirmation required")
    if action in ("terminate", "delete", "discard", "abandon") and not discard_unsaved:
        raise ValueError("confirm discard_unsaved before removing data")
    return dict(action=action, generation=current["generation"], sandbox_id=current["sandbox_id"],
                discard_unsaved=discard_unsaved)

def after(current, action, result):
    if (result is None and action == "discard" and current.get("state") == "hibernated"
            and current["sandbox_id"] is None and current["environment"].startswith("qemu-")):
        return None
    if result is None and action in ("terminate", "delete", "abandon"):
        return None
    row = binding(result, current["id"])
    if (row["generation"] < current["generation"]
            or row["generation"] == current["generation"] and row["sandbox_id"] and current["sandbox_id"]
            and row["sandbox_id"] != current["sandbox_id"]):
        raise ProtocolError("unexpected sandbox generation")
    return row

def saved(current, revision, variables, result):
    if (not isinstance(result, dict) or result.get("id") != current["id"]
            or result.get("sandbox_id") != current["sandbox_id"] or result.get("generation") != current["generation"]
            or result.get("variables") != variables or result.get("settings_revision") not in (revision, revision + 1)):
        raise ProtocolError("sandbox variable response mismatch")
    return result

def agent_connection(value: Any, logical_id: str, expected: SandboxBinding | None = None) -> dict:
    """Validate an agent receipt without supplying defaults for missing identity fields."""
    if not isinstance(value, dict):
        raise ProtocolError("missing agent receipt")
    current = binding(value.get("binding"), logical_id)
    checked_id(value.get("agent_id"))
    checked_id(value.get("key_id"))
    try:
        timestamp = value.get("expires_at")
        if not isinstance(timestamp, str):
            raise ValueError()
        expires = datetime.fromisoformat(timestamp.removesuffix("Z") + ("+00:00" if timestamp.endswith("Z") else ""))
        if expires.tzinfo is None or expires <= datetime.now(timezone.utc):
            raise ValueError()
    except ValueError:
        raise ProtocolError("missing, invalid or expired project grant") from None
    policy = value.get("policy")
    if (not isinstance(policy, dict) or policy.get("role") not in ("developer", "viewer", "maintainer")
            or any(type(policy.get(k)) is not bool for k in ("save", "auto_save", "wake", "network", "delete"))
            or type(value.get("version")) is not int or value["version"] < 0
            or value.get("project_root") not in ("/workspace", "/workspace/project")):
        raise ProtocolError("missing project version or policy")
    if expected is not None:
        binding(expected, logical_id)
        if any(current[k] != expected[k] for k in ("sandbox_id", "generation")):
            raise ProtocolError("agent run changed")
    return value


def save_request(current: dict, key: str) -> dict:
    if not key:
        raise ValueError("provide a stable save key")
    target = binding(current.get("binding"))
    agent_connection(current, target["id"])
    if current["policy"]["save"] is not True or target["state"] != "running":
        raise ValueError("saving requires an authorized running file project")
    return dict(logical_id=target["id"], sandbox_id=target["sandbox_id"],
                generation=target["generation"], expected_version=current["version"])


def saved_agent(result: Any, current: dict) -> dict:
    target = current["binding"]
    result = agent_connection(result, target["id"], target)
    if (result["version"] != current["version"] + 1
            or any(result[k] != current[k] for k in ("agent_id", "key_id"))):
        raise ProtocolError("agent save receipt mismatch")
    return result
