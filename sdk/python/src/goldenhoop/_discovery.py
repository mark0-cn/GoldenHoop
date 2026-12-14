"""Shared checks for discovery and server-selected environments."""
from __future__ import annotations

import re
import ssl

from ._protocol import Json, ProtocolError, check_created, identity


def trust(ca_file: str | None):
    return ssl.create_default_context(cafile=ca_file) if ca_file else True


def capabilities(value: Json) -> Json:
    if not isinstance(value, dict) or value.get("schema_version") != 1:
        raise ProtocolError("unsupported capability schema")
    identity(value["installation_id"])
    for field in ("permissions", "actions", "runtimes", "environments"):
        if not isinstance(value.get(field), list):
            raise ProtocolError("invalid discovery field " + field)
    return value


def environment(name: str, options: Json) -> str:
    if not isinstance(name, str) or not re.fullmatch("[a-z0-9-]{1,64}", name):
        raise ValueError("invalid environment name")
    if options.keys() - {"cpu_millis", "memory_bytes", "ttl_seconds"} or any(
        type(n) is not int or n <= 0 for n in options.values()
    ):
        raise ValueError("only positive CPU, memory and TTL overrides are accepted")
    return f"v1/environments/{name}/sandboxes"


def created(result: Json, options: Json) -> Json:
    try:
        box = result["sandbox"]
        identity(result["operation"]["id"])
        if box["profile"] not in ("local-gvisor", "kubernetes-gvisor") or not box["image"]:
            raise ProtocolError("unexpected environment placement")
        for field in ("cpu_millis", "memory_bytes"):
            if field in options and options[field] != box["resources"][field]:
                raise ProtocolError("environment resource mismatch")
        return check_created(result, {"profile": box["profile"], "image": box["image"]})
    except (KeyError, TypeError) as error:
        raise ProtocolError("invalid creation receipt") from error
