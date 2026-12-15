"""Shared sandbox requests. Require the observed incarnation for every write."""
from __future__ import annotations
from typing import Any, Literal, TypedDict
from uuid import UUID
from ._protocol import ProtocolError, identity

class SandboxBinding(TypedDict):
    id: str
    sandbox_id: str | None
    desktop_workspace_id: str | None
    generation: int
    name: str
    environment: str
    desktop: bool
    persistence: Literal["files", "temporary", "memory"]
    state: str
    startup_execution: str | None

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
            or value.get("persistence") not in ("temporary", "files", "memory")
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
