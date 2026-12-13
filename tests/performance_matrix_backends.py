"""Optional hardware cases for performance_matrix. Only touch resources created by the case."""

import base64
import json
import subprocess
import time
from uuid import UUID, uuid4

from performance_matrix import command, distribution, milliseconds, require, skipped


def capture(client, template):
    marker = uuid4().bytes
    with client.sandbox(template) as (source, _):
        with client.open("PUT", source + "/files", 204, json.dumps({
                "path": "marker", "data_base64": base64.b64encode(marker).decode(),
        }).encode(), {"Content-Type": "application/json"}) as response:
            response.read()
        start = time.perf_counter()
        result = client.write("POST", source + "/snapshots", {"kind": "rootfs"}, allocation=True)
        path = "/v1/snapshots/" + str(UUID(result["snapshot"]["id"]))
        client.pending[path] = "rootfs"
        try:
            client.operation(result["operation"])
            require(client.get(path)["state"] == "ready", "snapshot not ready")
            capture_ms = milliseconds(start)
            with client.sandbox(template, snapshot=path) as (target, restored_ms):
                require(source != target, "restore reused source")
                data = client.get(target + "/files?path=marker")["data_base64"]
                require(base64.b64decode(data, validate=True) == marker, "restored marker differs")
        finally:
            client.collect(path, "collected")
    return dict(status="measured", samples=1, capture_ms=distribution([capture_ms]),
                restore_ms=distribution([restored_ms]))


def placement(client, allocations, context, namespace):
    def observed(*argv):
        return json.loads(subprocess.check_output(
            ["kubectl", "--context", context, "get", *argv, "-o", "json"], timeout=30))["items"]

    def ready_nodes():
        return {row["metadata"]["name"]: str(UUID(row["metadata"]["uid"]))
                for row in observed("nodes") if not row["metadata"].get("deletionTimestamp")
                and any(c["type"] == "Ready" and c["status"] == "True" for c in row["status"]["conditions"])}

    def assignment(path):
        sid = str(UUID(path.rsplit("/", 1)[-1]))
        pods = observed("pods", "--namespace", namespace, "-l", f"goldenhoop.io/sandbox={sid}")
        active = [pod for pod in pods if pod["status"]["phase"] == "Running"
                  and not pod["metadata"].get("deletionTimestamp")]
        require(len(active) == 1 and active[0]["spec"]["nodeName"] in ready, "unverified sandbox placement")
        return active[0]["spec"]["nodeName"], str(UUID(active[0]["metadata"]["uid"]))

    ready = ready_nodes()
    if len(ready) < 2:
        return skipped("fewer than two ready nodes")
    owners = {path: assignment(path) for path in allocations}
    if len({ready[node] for node, _ in owners.values()}) < 2:
        return skipped("this batch occupied only one node")
    durations = {}
    for path, (node, pod) in owners.items():
        result = command(client, path)
        require(assignment(path) == (node, pod), "workload pod changed during the measurement")
        durations.setdefault(node, []).append(dict(result, ready_ms=allocations[path]))
    after = ready_nodes()
    require(all(after.get(node) == ready[node] for node in durations), "node identity changed during measurement")
    return dict(status="measured", ready_nodes=len(ready), used_nodes=len(durations),
                per_node=[dict(samples=len(rows), **{key: distribution([row[key] for row in rows])
                                                    for key in rows[0]}) for rows in durations.values()])


def workspace(client):
    from goldenhoop import Client, Desktop
    from goldenhoop import _desktop, _protocol

    # Pre-admit via the identical key so a helper timeout still leaves an ID
    # the benchmark can collect. Never adopt an operator's original workspace.
    key = str(uuid4())
    with Client(client.url, client.token) as sdk:
        request = _desktop.sandbox_request(client.get("/desktop/defaults.json"))
        start = time.perf_counter()
        created = client.write("POST", "/v1/sandboxes", _protocol.body(request), key=key, allocation=True)
        source = str(UUID(created["sandbox"]["id"]))
        original = "/v1/sandboxes/" + source
        client.pending[original] = "desktop"
        try:
            with Desktop.create(key=key, client=sdk) as handle:
                require(handle.workspace_id == source, "desktop key mismatch")
                require(handle.screenshot().startswith(b"\x89PNG"), "missing initial desktop")
                first = milliseconds(start)
                start = time.perf_counter()
                handle.hibernate()
                sleep = milliseconds(start)
                start = time.perf_counter()
                active = handle.resume()
                require(active["generation"] == 2 and active["sandbox_id"] != source, "desktop generation mismatch")
                require(handle.screenshot().startswith(b"\x89PNG"), "missing resumed desktop")
                resume = milliseconds(start)
        finally:
            cleanup_workspace(client, source)
    return dict(status="measured", samples=1, first_frame_ms=distribution([first]),
                hibernate_ms=distribution([sleep]), resume_frame_ms=distribution([resume]))


def cleanup_workspace(client, source):
    from goldenhoop import Client, Desktop

    original = "/v1/sandboxes/" + source
    state_path = f"/v1/workspaces/{source}/desktop-state"
    try:
        state = client.wait(state_path, lambda value: value["phase"] not in ("hibernating", "resuming"))
    except RuntimeError as error:
        if getattr(error, "status", None) != 404:
            raise
        client.collect(original)
        return
    require(state["workspace_id"] == source and state["generation"] in (1, 2),
            "unexpected workspace generation")
    if state["phase"] == "hibernated":
        with Client(client.url, client.token) as sdk, Desktop.connect(source, client=sdk) as handle:
            handle.discard()
    elif state["sandbox_id"] != source:
        target = "/v1/sandboxes/" + str(UUID(state["sandbox_id"]))
        client.pending[target] = "replacement desktop"
        client.collect(target)
    for item in client.get("/v1/snapshots?sandbox_id=" + source)["items"]:
        require(item["source_sandbox_id"] == source, "unrelated desktop capture")
        if (item["state"], item["cleanup"]) != ("collected", "complete"):
            path = "/v1/snapshots/" + str(UUID(item["id"]))
            client.pending[path] = "desktop snapshot"
            client.collect(path, "collected")
    if client.get(original)["cleanup"] == "complete":
        client.pending.pop(original)
        client.collected += 1
    else:
        client.collect(original)
