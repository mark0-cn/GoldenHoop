"""Requests and response checks for one-time standby claims."""
from __future__ import annotations

from dataclasses import dataclass
from datetime import datetime
from typing import Any

from ._protocol import CreateSandbox, Json, ProtocolError, body, identity


@dataclass(frozen=True)
class CreateSandboxPool:
    template: CreateSandbox | Json
    idle_replicas: int
    min_remaining_seconds: int


def request(value: CreateSandboxPool | Json) -> Json:
    if isinstance(value, CreateSandboxPool):
        value = {
            "template": value.template,
            "idle_replicas": value.idle_replicas,
            "min_remaining_seconds": value.min_remaining_seconds,
        }
    try:
        template = body(value["template"])
        count, minimum = value["idle_replicas"], value["min_remaining_seconds"]
        ttl = template.get("ttl_seconds", 1800)
    except (KeyError, TypeError, ValueError):
        raise ProtocolError("invalid pool request") from None
    if (type(count) is not int or not 1 <= count <= 128
            or type(minimum) is not int or minimum < 15
            or type(ttl) is not int or not minimum + 15 <= ttl <= 86400):
        raise ProtocolError("invalid idle target or pool lifetime")
    return {**value, "template": template}


def _uid(value: str) -> str:
    result = identity(value)
    if result != value or result == "00000000-0000-0000-0000-000000000000":
        raise ProtocolError("invalid pool identity")
    return result


def _time(value: str) -> datetime:
    time = datetime.fromisoformat(value)
    if time.tzinfo is None:
        raise ProtocolError("invalid pool timestamp")
    return time


def record(value: Any, pool_id: str | None = None, *, submitted: Json | None = None,
           retiring: bool = False) -> Json:
    try:
        current = _uid(value["id"])
        spec = request(value["spec"])
        ready, starting, collecting, claimed = (value[field] for field in (
            "ready", "starting", "collecting", "claimed",
        ))
        created = _time(value["created_at"])
        retired = value["retired_at"]
        if ((pool_id is not None and current != pool_id)
                or any(type(n) is not int or n < 0 for n in (ready, starting, collecting, claimed))
                or ready + starting + collecting > spec["idle_replicas"]
                or (retiring and retired is None)
                or (retired is not None and (_time(retired) < created or ready))):
            raise ProtocolError("invalid pool identity, lifecycle or counts")
        if submitted is not None:
            template = spec["template"]
            sent = submitted["template"]
            if (spec["idle_replicas"] != submitted["idle_replicas"]
                    or spec["min_remaining_seconds"] != submitted["min_remaining_seconds"]
                    or template["profile"] != sent["profile"] or template["image"] != sent["image"]
                    or template.get("ttl_seconds", 1800) != sent.get("ttl_seconds", 1800)
                    or ("resources" in sent and template["resources"] != sent["resources"])):
                raise ProtocolError("pool response differs from submitted template")
    except (KeyError, TypeError, ValueError, OverflowError):
        raise ProtocolError("invalid pool response") from None
    return value


def claim(value: Any, pool_id: str) -> Json:
    try:
        if _uid(value["pool_id"]) != pool_id:
            raise ProtocolError("claim refers to a different pool")
        taken = _time(value["claimed_at"])
        sandbox, operation = (value["allocation"][name] for name in ("sandbox", "operation"))
        _uid(operation["id"])
        if (_uid(sandbox["id"]) != operation["resource_id"] or operation["state"] != "succeeded"
                or not _time(sandbox["created_at"]) <= taken < _time(sandbox["expires_at"])):
            raise ProtocolError("invalid original pool claim")
    except (KeyError, TypeError, ValueError, OverflowError):
        raise ProtocolError("invalid claim response") from None
    return value


def page(value: Any, after: str | None, limit: int) -> Json:
    try:
        items, cursor = value["items"], value["next_cursor"]
        if not isinstance(items, list) or len(items) > limit:
            raise ProtocolError("invalid pool page size")
        latest = after
        for item in items:
            current = record(item)["id"]
            if latest is not None and current <= latest:
                raise ProtocolError("invalid pool page order")
            latest = current
        if cursor is not None and (not items or _uid(cursor) != latest):
            raise ProtocolError("invalid pool page cursor")
    except (KeyError, TypeError):
        raise ProtocolError("invalid pool page") from None
    return value
