"""Catalog identities and completion checks shared by synchronous/async clients."""
from ._protocol import ProtocolError, body, identity
from . import _snapshots

STATES = frozenset(("pending", "verifying", "ready", "unknown", "retiring", "closed", "legacy_unverified"))


def uid(value):
    result = identity(value)
    if result == "00000000-0000-0000-0000-000000000000":
        raise ProtocolError("template identity is nil")
    return result


def allocation_request(value):
    try:
        result = body(value)
        if set(result) != {"version_id"}:
            raise ProtocolError("allocation requires one explicit immutable version")
        result["version_id"] = uid(result["version_id"])
        return result
    except (TypeError, ValueError, KeyError, AttributeError):
        raise ProtocolError("invalid template allocation request") from None


def allocation(value, template_id=None, version_id=None, target_id=None):
    try:
        template, version, target = uid(value["template_id"]), uid(value["version_id"]), uid(value["sandbox"]["id"])
        digest = value["version_sha256"]
        operation(value["operation"], target)
        if (template_id is not None and template != template_id or version_id is not None and version != version_id
                or target_id is not None and target != target_id or not isinstance(digest, str) or len(digest) != 64
                or any(c not in "0123456789abcdef" for c in digest)
                or any(not isinstance(value["sandbox"].get(k), str) or not value["sandbox"][k] for k in ("profile", "image"))):
            raise ProtocolError("template allocation differs from original version or target")
        if value.get("startup") is not None:
            startup(value["startup"], target)
    except (KeyError, TypeError, AttributeError):
        raise ProtocolError("invalid template allocation response") from None
    return value


def startup(value, target):
    try:
        execution = uid(value["id"])
        state = value["state"]
        terminal = state in ("succeeded", "failed", "cancelled", "timed_out")
        if (execution == target or uid(value["sandbox_id"]) != target
                or state not in ("pending", "running", "succeeded", "failed", "cancelled", "timed_out", "unknown")
                or terminal != (value.get("finished_at") is not None)
                or terminal and value.get("cleanup") != "complete"
                or state == "succeeded" and (type(value.get("exit_code")) is not int
                    or value["exit_code"] != 0 or value.get("started_at") is None)
                or state == "running" and (value.get("started_at") is None
                    or value.get("exit_code") is not None or value.get("cleanup") != "pending")):
            raise ProtocolError("template startup identity or execution evidence differs")
    except (KeyError, TypeError, AttributeError):
        raise ProtocolError("invalid template startup execution") from None
    return value


def create_request(value):
    try:
        result = body(value)
        if (set(result) != {"name"} or not isinstance(result["name"], str)
                or not result["name"].strip() or len(result["name"].strip().encode()) > 256
                or any(ord(c) < 32 or 127 <= ord(c) < 160 for c in result["name"].strip())):
            raise ProtocolError("invalid template name")
        return result
    except (TypeError, ValueError, KeyError):
        raise ProtocolError("invalid template request") from None


def spec(value):
    result = body(value)
    if not {"defaults"} <= set(result) <= {"defaults", "startup"}:
        raise ProtocolError("template definition requires explicit defaults")
    result["defaults"] = _snapshots.restore_request({"target": result["defaults"]})["target"]
    if result.get("startup") is None:
        result.pop("startup", None)
    return result


def publish_request(value):
    try:
        result = body(value)
        if set(result) != {"snapshot_id", "definition", "expected_current"}:
            raise ProtocolError("publication requires source, definition and expected current")
        result["snapshot_id"] = uid(result["snapshot_id"])
        if result["expected_current"] is not None:
            result["expected_current"] = uid(result["expected_current"])
        result["definition"] = spec(result["definition"])
        return result
    except (TypeError, ValueError, KeyError, AttributeError):
        raise ProtocolError("invalid template publication request") from None


def operation(value, resource, expected=None):
    value = _snapshots.operation(value, resource)
    if (expected is not None and uid(value["id"]) != expected
            or (value["state"] in ("succeeded", "failed", "cancelled")) != (value.get("finished_at") is not None)):
        raise ProtocolError("template operation differs from original identity or completion")
    return value


def catalog(value, expected=None):
    try:
        tid = uid(value["id"])
        uid(value["create_operation"])
        if (expected is not None and tid != expected or value["state"] not in ("active", "retiring", "retired")
                or not isinstance(value["name"], str) or value["name"] != value["name"].strip() or not value["name"]
                or (value["state"] == "active") != (value["retire_operation"] is None)
                or value["state"] != "active" and value["current_version"] is not None):
            raise ProtocolError("template identity or retirement differs")
        for name in ("current_version", "retire_operation"):
            if value[name] is not None:
                uid(value[name])
    except (KeyError, TypeError, AttributeError):
        raise ProtocolError("invalid template resource") from None
    return value


def version(value, template, expected=None):
    try:
        vid = uid(value["id"])
        uid(value["snapshot_id"])
        uid(value["publication_operation"])
        digest = value["version_sha256"]
        if (uid(value["template_id"]) != template or expected is not None and vid != expected
                or value["state"] not in STATES or not isinstance(digest, str) or len(digest) != 64
                or any(c not in "0123456789abcdef" for c in digest)
                or (value["state"] in ("retiring", "closed")) != (value["retire_operation"] is not None)
                or value["state"] == "ready" and value["error"] is not None):
            raise ProtocolError("template version identity or closure differs")
        for name in ("expected_current", "retire_operation"):
            if value[name] is not None:
                uid(value[name])
        if value["expected_current"] == vid:
            raise ProtocolError("template version cannot be its own parent")
        spec(value["definition"])
    except (KeyError, TypeError, AttributeError):
        raise ProtocolError("invalid template version") from None
    return value


def created(value, request):
    try:
        item = catalog(value["template"])
        operation(value["operation"], item["id"], item["create_operation"])
        if item["name"] != request["name"].strip():
            raise ProtocolError("template name differs from request")
    except (KeyError, TypeError):
        raise ProtocolError("invalid template create response") from None
    return value


def published(value, template, request):
    try:
        item = version(value["version"], template)
        operation(value["operation"], item["id"], item["publication_operation"])
        if item["snapshot_id"] != request["snapshot_id"] or item["expected_current"] != request["expected_current"]:
            raise ProtocolError("template publication differs from original source or parent")
        if (item["definition"].get("startup") is None) != (request["definition"].get("startup") is None):
            raise ProtocolError("template startup differs from original publication")
        for name, expected in request["definition"]["defaults"].items():
            actual = item["definition"]["defaults"].get(name)
            if name in ("required_capabilities", "feature_limit") and expected is not None:
                actual, expected = sorted(actual), sorted(expected)
            if actual != expected:
                raise ProtocolError("template defaults differ from original publication")
        for name, expected in request["definition"].get("startup", {}).items():
            if item["definition"].get("startup", {}).get(name) != expected:
                raise ProtocolError("template startup differs from original publication")
    except (KeyError, TypeError, AttributeError):
        raise ProtocolError("invalid template publication response") from None
    return value


def parameters(after, limit):
    if type(limit) is not int or not 1 <= limit <= 1000:
        raise ProtocolError("template page limit must be 1..1000")
    after = uid(after) if after is not None else None
    return after, {"limit": limit, **({"after": after} if after is not None else {})}


def page(value, after, limit, template=None):
    try:
        items = value["items"]
        if not isinstance(items, list) or len(items) > limit:
            raise ProtocolError("template page exceeds requested limit")
        cursor = after
        for item in items:
            catalog(item) if template is None else version(item, template)
            item_id = uid(item["id"])
            if cursor is not None and item_id <= cursor:
                raise ProtocolError("template page did not advance")
            cursor = item_id
        if value["next_cursor"] is not None and (uid(value["next_cursor"]) != cursor or len(items) != limit):
            raise ProtocolError("template continuation differs from page")
    except (KeyError, TypeError):
        raise ProtocolError("invalid template page") from None
    return value
