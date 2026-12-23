"""Validation and request types for the public sandbox batch endpoints."""
from __future__ import annotations

from dataclasses import dataclass
from datetime import datetime, timedelta
from typing import Any

from ._protocol import CreateSandbox, Json, ProtocolError, body, identity

MAX_REPLICAS = 256


@dataclass(frozen=True)
class CreateSandboxBatch:
    template: CreateSandbox | Json
    replicas: int


def request(value: CreateSandboxBatch | Json) -> Json:
    if isinstance(value, CreateSandboxBatch):
        value = {"template": value.template, "replicas": value.replicas}
    try:
        replicas = value["replicas"]
        template = body(value["template"])
    except (KeyError, TypeError, ValueError):
        raise ProtocolError("invalid batch request") from None
    if type(replicas) is not int or not 1 <= replicas <= MAX_REPLICAS:
        raise ProtocolError(f"batch replicas must be 1..{MAX_REPLICAS}")
    return {**value, "template": template}


def _uuid(value: str) -> str:
    result = identity(value)
    if result != value or result == "00000000-0000-0000-0000-000000000000":
        raise ProtocolError("invalid batch binding")
    return result


def _timestamp(value: str) -> datetime:
    stamp = datetime.fromisoformat(value)
    if stamp.tzinfo is None:
        raise ProtocolError("invalid batch time")
    return stamp


def record(value: Any, batch_id: str | None = None, submitted: Json | None = None,
           stopping: bool = False) -> Json:
    try:
        if batch_id is not None and _uuid(value["id"]) != batch_id:
            raise ProtocolError("batch response identity mismatch")
        _uuid(value["id"])
        created, expires = _timestamp(value["created_at"]), _timestamp(value["expires_at"])
        members = value["members"]
        stop_time = value["termination_requested_at"]
        if stop_time is not None:
            _timestamp(stop_time)
        if (created >= expires or not isinstance(members, list)
                or not 1 <= len(members) <= MAX_REPLICAS
                or (stopping and stop_time is None)):
            raise ProtocolError("invalid batch lifetime or size")
        if submitted is not None:
            template = submitted["template"]
            if (len(members) != submitted["replicas"]
                    or expires - created != timedelta(seconds=template.get("ttl_seconds", 1800))):
                raise ProtocolError("batch create response differs from its request")
        sandboxes, operations = set(), set()
        for item in members:
            sandbox, create = item["sandbox"], item["create_operation"]
            sid, oid = _uuid(sandbox["id"]), _uuid(create["id"])
            stop = item["termination_operation"]
            if (sid in sandboxes or oid in operations or create["resource_id"] != sid
                    or sandbox["created_at"] != value["created_at"]
                    or sandbox["expires_at"] != value["expires_at"]
                    or (stop is None) != (stop_time is None)):
                raise ProtocolError("invalid batch member binding")
            if submitted is not None:
                template = submitted["template"]
                if (sandbox["profile"] != template["profile"] or sandbox["image"] != template["image"]
                        or ("resources" in template and sandbox["resources"] != template["resources"])):
                    raise ProtocolError("batch member differs from its template")
            sandboxes.add(sid)
            operations.add(oid)
            if stop is not None:
                op = _uuid(stop["id"])
                if (op in operations or stop["resource_id"] != sid
                        or sandbox["desired_state"] != "terminated"
                        or (stop["state"] == "succeeded" and sandbox["cleanup"] != "complete")):
                    raise ProtocolError("invalid batch termination observation")
                operations.add(op)
    except (KeyError, TypeError, ValueError, OverflowError):
        raise ProtocolError("invalid batch response") from None
    return value


def page(value: Any, after: str | None, limit: int) -> Json:
    try:
        items, cursor = value["items"], value["next_cursor"]
        if not isinstance(items, list) or len(items) > limit:
            raise ProtocolError("invalid batch page size")
        latest = after
        for item in items:
            current = record(item)["id"]
            if latest is not None and current <= latest:
                raise ProtocolError("invalid batch page order")
            latest = current
        if cursor is not None and (not items or _uuid(cursor) != latest):
            raise ProtocolError("invalid batch page cursor")
    except (KeyError, TypeError):
        raise ProtocolError("invalid batch page") from None
    return value
