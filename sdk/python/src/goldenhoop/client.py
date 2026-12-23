"""Synchronous API. JSON responses preserve all server fields as dictionaries."""
from __future__ import annotations

import base64
import time
from collections.abc import Iterable, Iterator
from contextlib import closing
from uuid import uuid4

import httpx

from ._protocol import (
    ApiError, CleanupError, Collector, Command, CreateSandbox, Error, Json,
    MAX_BODY, MAX_FILE, ObservationError, ProtocolError, RunOutput, SseDecoder,
    TransportError, UncertainRequest, WaitTimeout, binary, body,
    check_created, check_record, decode_json, endpoint, identity, key_headers,
)
from ._protocol import ArtifactError, CreateArtifact, check_artifact_bytes, check_artifact_created
from ._protocol import SessionSpec, SessionControl, SessionControlError, check_session, check_session_receipt
from ._code_sync import CodeClientMixin
from ._files import FileDigest, ResumableUpload
from ._protocol import CreateIsolatedSession
from ._isolated import check_scope, check_isolated_created
from ._network import policy_state, policy_request, policy_change
from . import protocol as wire
from . import _discovery, _workbench
from ._workbench import SandboxBinding
from . import _credentials, _desktop, _snapshots
from . import _desktop_actions as _actions
from ._protocol import CreateSnapshot, RestoreSnapshot
from ._protocol import preview_ports as _protocol_ports
from ._template_clients import TemplateClientMixin
from . import _batches, _pools
from ._batches import CreateSandboxBatch
from ._pools import CreateSandboxPool
from ._workflow import WorkflowMixin


class Client(CodeClientMixin, TemplateClientMixin, WorkflowMixin):
    def __init__(self, base_url: str, token: str, *, ca_file: str | None = None):
        self._http = httpx.Client(base_url=endpoint(base_url, token),
                                  headers={"authorization": "Bearer " + token},
                                  trust_env=False, follow_redirects=False, verify=_discovery.trust(ca_file),
                                  timeout=httpx.Timeout(30, connect=5, pool=5))

    def close(self):
        self._http.close()

    def __enter__(self):
        return self

    def __exit__(self, *args):
        self.close()

    def _read(self, response: httpx.Response, timeout: float = 30, maximum: int = MAX_BODY) -> bytes:
        maximum = maximum if 200 <= response.status_code < 300 else 64 * 1024
        deadline = time.monotonic() + timeout
        data = bytearray()
        for chunk in response.iter_bytes():
            data.extend(chunk)
            if len(data) > maximum:
                raise ProtocolError("response exceeds size limit")
            if time.monotonic() > deadline:
                raise TransportError()
        return bytes(data)

    def _request(self, method: str, path: str, value=None, *, key=None, params=None, timeout=30):
        headers = key_headers(key)
        for attempt in range(3 if key else 1):
            try:
                request = self._http.build_request(method, path, json=value, params=params,
                                                   headers=headers, timeout=max(0.001, timeout))
                with closing(self._http.send(request, stream=True)) as response:
                    result = decode_json(response.status_code, self._read(response, timeout))
                    if method == "POST" and path.startswith("v1/environments/") and path.endswith("/sandboxes") and isinstance(result, dict):
                        result["admission"] = response.headers.get("x-goldenhoop-admission")
                    return result
            except httpx.RequestError:
                if key and attempt < 2:
                    time.sleep(0.1 * 2 ** attempt)
                else:
                    raise TransportError() from None

    def issue_api_key(self, request: Json) -> Json:
        return self._request("POST", "v1/api-keys", request)

    def api_key(self, key_id: str) -> Json:
        return self._request("GET", f"v1/api-keys/{identity(key_id)}")

    def revoke_api_key(self, key_id: str) -> Json:
        return self._request("DELETE", f"v1/api-keys/{identity(key_id)}")

    def audit(self, after: int = 0, limit: int = 100, through: int | None = None) -> Json:
        return self._request("GET", "v1/audit", params={"after": after, "limit": limit, **({"through": through} if through is not None else {})})

    @classmethod
    def from_env(cls):
        """Use private client configuration. Never pass the token into a guest."""
        import os
        return cls(os.environ["GOLDENHOOP_ENDPOINT"], os.environ["GOLDENHOOP_API_TOKEN"],
                   ca_file=os.environ.get("GOLDENHOOP_CA_FILE"))

    def resource_policy(self) -> dict:
        """Read administrator policy and measured capacity. Members use sandbox_catalog()."""
        value = self._request("GET", "v1/resource-policy")
        identity(value["installation_id"])
        if type(value.get("revision")) is not int or not isinstance(value.get("policy"), dict):
            raise ProtocolError("Invalid resource policy receipt")
        return value

    def update_resource_policy(self, installation_id: str, expected_revision: int, policy: dict) -> dict:
        """Replace global, users and templates atomically. Read again on conflict."""
        target = identity(installation_id)
        if type(expected_revision) is not int or expected_revision < 0 or set(policy) != {"global", "users", "templates"}:
            raise ValueError("Supply the current revision and complete policy")
        value = self._request("PUT", "v1/resource-policy", {
            "installation_id": target, "expected_revision": expected_revision, "policy": policy})
        if (value.get("installation_id") != target or value.get("revision") != expected_revision + 1
                or value.get("policy") != policy):
            raise ProtocolError("Unconfirmed resource policy")
        return value

    def sandbox_catalog(self) -> dict:
        """Read the installation's actual environment, network and display choices."""
        return self._request("GET", "v1/sandboxes/catalog")

    def sandbox_inventory(self) -> dict:
        """Return durable sandboxes and saved projects for this caller."""
        result = self._request("GET", "v1/sandbox-inventory")
        return _workbench.inventory(result)

    def launch_sandbox(self, environment: str, *, key: str, **options) -> SandboxBinding:
        """Launch one sandbox. Reuse the same key and options after a transport failure."""
        if not key:
            raise ValueError("a stable launch key is required")
        spec = dict(environment=environment, **options)
        result = self._request("POST", "v1/sandboxes/launch", spec, key=key, timeout=430)
        return _workbench.launched(result, spec)

    def launch_qemu(self, version_id: str, *, key: str, **options) -> SandboxBinding:
        """Launch an exact published disk version, with explicit display and retention."""
        if options.get("persistence") == "memory" and options.get("desktop") is not True:
            raise ValueError("Hibernation requires a graphical desktop")
        return self.launch_sandbox(_workbench.qemu_environment(version_id), key=key, **options)

    def agent_connect(self, logical_id: str, *, wake: bool = False, expected: SandboxBinding | None = None) -> dict:
        """Resolve a paired project. A pinned run cannot implicitly follow a replacement."""
        spec = dict(logical_id=_workbench.checked_id(logical_id), wake=wake, client="python")
        if expected is not None:
            if wake:
                raise ValueError("do not combine a pinned run and a wake request")
            _workbench.binding(expected, logical_id)
            spec.update(generation=expected["generation"], sandbox_id=expected["sandbox_id"])
        data = self._request("POST", "v1/agent/connect", spec, timeout=430)
        return _workbench.agent_connection(data, logical_id, expected)

    def agent_save(self, current: dict, *, key: str) -> dict:
        """Save the exact observed generation. Keep the key and receipt if the reply is lost."""
        spec = _workbench.save_request(current, key)
        result = self._request("POST", "v1/agent/save", spec, key=key, timeout=430)
        return _workbench.saved_agent(result, current)

    def sandbox_binding(self, logical_id: str) -> SandboxBinding:
        """Resolve the current run. A stopped logical sandbox has no sandbox_id."""
        result = self._request("GET", "v1/sandboxes/" + _workbench.checked_id(logical_id) + "/binding")
        return _workbench.binding(result, logical_id)

    def sandbox_action(self, current: SandboxBinding, action: str, *, discard_unsaved=False) -> SandboxBinding | None:
        """Act on a specific observed run. Poll sandbox_binding after asynchronous transitions."""
        spec = _workbench.change(current, action, discard_unsaved)
        result = self._request("POST", f"v1/sandboxes/{current['id']}/lifecycle", spec, timeout=430)
        return _workbench.after(current, action, result)

    def set_sandbox_variables(self, current: SandboxBinding, variables: dict[str, str], *,
                              expected_revision: int, connections: dict[str, str] | None = None) -> dict:
        """Replace non-secret variables for future processes, retaining bindings unless supplied."""
        _workbench.binding(current)
        body = dict(generation=current["generation"], sandbox_id=current["sandbox_id"],
                    variables=variables, expected_revision=expected_revision)
        if connections is not None:
            body["connections"] = connections
        result = self._request("PUT", f"v1/sandboxes/{current['id']}/variables", body)
        return _workbench.saved(current, expected_revision, variables, result)

    def sandbox_versions(self, logical_id: str) -> dict:
        """List retained file archives and the revision used on the next open."""
        data = self._request("GET", "v1/sandboxes/" + _workbench.checked_id(logical_id) + "/versions")
        if not isinstance(data, dict) or data.get("id") != logical_id or not isinstance(data.get("items"), list):
            raise ProtocolError("sandbox version response mismatch")
        return data

    def clone_sandbox(self, logical_id: str, name: str, revision: dict, *, key: str) -> SandboxBinding:
        """Copy one reviewed version to a separate offline sandbox without starting compute."""
        if not key or type(revision.get("version")) is not int or revision["version"] <= 0:
            raise ValueError("a positive version and stable request key are required")
        body = dict(name=name, version=revision["version"], sha256=revision["sha256"])
        path = "v1/sandboxes/" + _workbench.checked_id(logical_id) + "/clone"
        reply = self._request("POST", path, body, key=key, timeout=120)
        target = _workbench.binding(reply)
        if target["name"] != name or target["id"] == logical_id or target["persistence"] != "files":
            raise ProtocolError("unexpected sandbox clone")
        return target

    def sandbox_presets(self, preset_id: str | None = None) -> dict:
        """List accessible presets or one preset's retained versions."""
        suffix = "" if preset_id is None else "/" + _workbench.checked_id(preset_id)
        return self._request("GET", "v1/sandbox-presets" + suffix)

    def publish_sandbox_preset(self, preset_id: str, name: str, definition: dict, *,
                               expected_version: int, team: bool = False) -> dict:
        """Save a reviewed configuration only. Team publication requires separate authority."""
        spec = dict(name=name, team=team, expected_version=expected_version, definition=definition)
        record = self._request("PUT", "v1/sandbox-presets/" + _workbench.checked_id(preset_id), spec)
        if (not isinstance(record, dict) or record.get("id") != preset_id or record.get("team") != team
                or record.get("name") != name or record.get("version") != expected_version + 1):
            raise ProtocolError("unexpected sandbox preset")
        return record

    def remove_sandbox_preset(self, preset_id: str, *, version: int):
        """Delete all retained versions only when the latest version matches."""
        if type(version) is not int or version <= 0:
            raise ValueError("a positive version is required")
        return self._request("DELETE", f"v1/sandbox-presets/{_workbench.checked_id(preset_id)}/{version}")

    def sandbox_connections(self) -> dict:
        """List service references without returning the private credentials."""
        return self._request("GET", "v1/sandbox-connections")

    def jobs(self, sandbox_id: str | None = None, *, after: str | None = None) -> wire.JobPage:
        """Read a page of persistent jobs and execution receipts."""
        path = f"v1/sandboxes/{identity(sandbox_id)}/jobs" if sandbox_id is not None else "v1/jobs"
        return self._request("GET", path, params={"limit": 50, **({"after": identity(after)} if after else {})})

    def submit_job(self, sandbox_id: str, spec: wire.JobSpec, key: str) -> wire.Job:
        """Submit a server-side job. Reuse the same key after an ambiguous result."""
        value = self._request("POST", f"v1/sandboxes/{identity(sandbox_id)}/jobs", spec, key=key)
        if value["sandbox_id"] != sandbox_id:
            raise ProtocolError("job sandbox mismatch")
        identity(value["id"])
        return value

    def job_command(self, sandbox_id: str, job_id: str) -> wire.CommandSpec:
        return self._request("GET", f"v1/sandboxes/{identity(sandbox_id)}/jobs/{identity(job_id)}")

    def control_job(self, sandbox_id: str, job_id: str, change: wire.JobControl, key: str) -> wire.Job:
        value = self._request("POST", f"v1/sandboxes/{identity(sandbox_id)}/jobs/{identity(job_id)}", change, key=key)
        if value["sandbox_id"] != sandbox_id or value["id"] != job_id:
            raise ProtocolError("job control receipt mismatch")
        return value

    def open_interactive_preview(self, sandbox_id: str, port: int, ttl_seconds: int = 600) -> wire.InteractivePreview:
        """Return a single-use browser URL. Do not persist or log it."""
        return self._request("POST", f"v1/sandboxes/{identity(sandbox_id)}/interactive-previews", {"port": port, "ttl_seconds": ttl_seconds})

    def interactive_previews(self, sandbox_id: str) -> list[wire.PreviewAccess]:
        return self._request("GET", f"v1/sandboxes/{identity(sandbox_id)}/interactive-previews")

    def close_interactive_preview(self, sandbox_id: str, link_id: str) -> None:
        self._request("DELETE", f"v1/sandboxes/{identity(sandbox_id)}/interactive-previews/{identity(link_id)}")

    def fork_memory(self, snapshot_id: str, key: str, *, acknowledge_private_state: bool, ttl_seconds: int = 600) -> Json:
        """Submit one independent copy. Wait for the returned operation before use."""
        if acknowledge_private_state is not True:
            raise ValueError("memory copies inherit private application state")
        sid = identity(snapshot_id)
        value = self._request("POST", f"v1/snapshots/{sid}/fork", {"acknowledge_private_state": True, "ttl_seconds": ttl_seconds}, key=key)
        return _snapshots.restored(value, snapshot_id=sid)

    def preview_link(self, sandbox_id: str, port: int, ttl_seconds: int = 600) -> wire.PreviewLink:
        """Return a short-lived secret URL relative to the service root."""
        return self._request("POST", f"v1/sandboxes/{identity(sandbox_id)}/preview-links", {"port":port, "ttl_seconds":ttl_seconds})

    def revoke_preview(self, sandbox_id: str, link_id: str) -> None:
        self._request("DELETE", f"v1/sandboxes/{identity(sandbox_id)}/preview-links/{identity(link_id)}")

    def projects(self, *, after: str | None = None) -> wire.ProjectPage:
        return self._request("GET", "v1/projects", params={"limit":50, **({"after":identity(after)} if after else {})})

    def register_project(self, volume_id: str, spec: wire.ProjectSpec) -> wire.Project:
        record = self._request("POST", f"v1/volumes/{identity(volume_id)}/project", spec)
        if record["id"] != volume_id:
            raise ProtocolError("project volume mismatch")
        return record

    def open_project(self, volume_id: str, key: str) -> wire.SandboxCreated:
        result = self._request("POST", f"v1/volumes/{identity(volume_id)}/open", key=key)
        if (result["sandbox"]["metadata"].get("goldenhoop.project") != volume_id or
                result["operation"]["resource_id"] != result["sandbox"]["id"]):
            raise ProtocolError("project receipt mismatch")
        return result

    def capabilities(self) -> wire.AgentCapabilities:
        return _discovery.capabilities(self._request("GET", "v1/capabilities"))

    def create_environment(self, name: str, key: str, **options: int) -> wire.SandboxCreated:
        """Submit one named environment. Reuse key and options after an uncertain response."""
        path = _discovery.environment(name, options)
        try:
            result = self._request("POST", path, options, key=key)
        except TransportError:
            raise UncertainRequest(key) from None
        return _discovery.created(result, options)

    def environment_batch(self, name: str, replicas: int, key: str) -> wire.SandboxBatch:
        path = _discovery.environment(name, {}).rsplit("/", 1)[0] + "/sandbox-batches"
        if type(replicas) is not int or not 1 <= replicas <= 256:
            raise ValueError("batch size must be in [1, 256]")
        batch = _batches.record(self._request("POST", path, {"replicas": replicas}, key=key))
        if len(batch["members"]) != replicas:
            raise ProtocolError("batch size mismatch")
        return batch

    def environment_pool(self, name: str, replicas: int, key: str) -> wire.SandboxPool:
        path = _discovery.environment(name, {}).rsplit("/", 1)[0] + "/sandbox-pools"
        if type(replicas) is not int or not 1 <= replicas <= 128:
            raise ValueError("pool size must be in [1, 128]")
        pool = _pools.record(self._request("POST", path, {"replicas": replicas}, key=key))
        if pool["spec"]["idle_replicas"] != replicas:
            raise ProtocolError("pool size mismatch")
        return pool

    def create_volume(self, profile: str, capacity_bytes: int, key: str) -> wire.Volume:
        volume = self._request("POST", "v1/volumes", {"profile": profile, "capacity_bytes": capacity_bytes}, key=key)
        if volume["profile"] != profile or volume["capacity_bytes"] != capacity_bytes:
            raise ProtocolError("volume receipt mismatch")
        identity(volume["id"])
        return volume

    def volumes(self, after: str | None = None, limit: int = 50) -> wire.VolumePage:
        return self._request("GET", "v1/volumes", params={"limit": limit, **({"after": identity(after)} if after else {})})

    def volume(self, volume_id: str) -> wire.Volume:
        vid = identity(volume_id)
        return check_record(self._request("GET", "v1/volumes/" + vid), vid)

    def delete_volume(self, volume_id: str) -> wire.Volume:
        vid = identity(volume_id)
        return check_record(self._request("DELETE", "v1/volumes/" + vid), vid)

    def nodes(self) -> wire.NodeList:
        return self._request("GET", "v1/nodes")

    def overview(self) -> Json:
        return self._request("GET", "v1/overview")

    def activity(self, before: str | None = None) -> Json:
        return self._request("GET", "v1/activity", params={"before": before} if before else None)

    def profiles(self) -> list[wire.RuntimeProfile]:
        return self._request("GET", "v1/profiles")

    def desktops(self, after: str | None = None) -> Json:
        """List workspace states for an installation-wide reader."""
        return self._request("GET", "v1/workspaces", params={"after": identity(after)} if after else None)

    def create_workspace_desktop(self, key: str, *, size: str = "1024x768", pool_id: str | None = None,
                                 idle_seconds: int | None = None, retention_seconds: int | None = None) -> _desktop.DesktopLifecycleState:
        """Create and enroll the installed desktop image. Retain key across retries.

        A timeout leaves the sandbox and any running helper intact. Retrying the
        same key returns the existing workspace, including after hibernation.
        """
        _actions.display_args(size)
        request = _desktop.sandbox_request(self._request("GET", "desktop/defaults.json"), size,
                                           idle_seconds, retention_seconds)
        service_seconds = wire.DESKTOP_SERVICE_SECONDS
        if pool_id is None:
            created = self.create(request, key)
        else:
            _desktop.check_standby(self.pool(pool_id), request)
            claim = self.claim_pool(pool_id, key)
            created = claim["allocation"]
            service_seconds = _desktop.standby_seconds(claim, request)
        sid = _desktop.resource_id(created["sandbox"]["id"])
        op = self.wait_operation(created["operation"]["id"], timeout=90)
        if op.get("resource_id") != sid:
            raise ProtocolError("desktop create operation identity mismatch")
        try:
            return self.workspace_desktop_state(sid)
        except ApiError as exc:
            if exc.status != 404 or exc.code != "not_found":
                raise
        service = self.start_desktop_service(sid, service_seconds, "desktop-start-" + sid, size=size)
        deadline = time.monotonic() + 90
        while time.monotonic() < deadline:
            proc = self.execution(service["id"])
            if proc.get("sandbox_id") != sid or proc.get("state") not in ("pending", "running"):
                raise ProtocolError(f"desktop helper is not live for sandbox {sid}")
            if proc["state"] == "running":
                try:
                    self.enroll_workspace_desktop(sid)
                except ApiError as exc:
                    if not (exc.status == 503 and exc.code == "backend_unavailable" and exc.retryable):
                        raise
                else:
                    return self.workspace_desktop_state(sid)
            time.sleep(0.5)
        raise WaitTimeout(sid)

    def workspace_desktop(self, workspace_id: str) -> _desktop.WorkspaceDesktop:
        """Look up the current desktop binding after a restore, without opening a connection."""
        wid = _desktop.resource_id(workspace_id)
        return _desktop.record(self._request("GET", f"v1/workspaces/{wid}/desktop"), wid)

    def workspace_desktop_state(self, workspace_id: str) -> _desktop.DesktopLifecycleState:
        """Inspect a workspace while it is active, hibernating, hibernated or restoring."""
        wid = _desktop.resource_id(workspace_id)
        return _desktop.lifecycle(self._request("GET", f"v1/workspaces/{wid}/desktop-state"), wid)

    def hibernate_workspace(self, workspace_id: str, generation: int) -> _desktop.DesktopLifecycleState:
        """Capture this generation. Poll workspace_desktop_state until hibernated."""
        wid = _desktop.resource_id(workspace_id)
        path = _desktop.lifecycle_path(wid, generation, "hibernate")
        return _desktop.lifecycle(self._request("POST", path), wid, generation)

    def resume_workspace(self, workspace_id: str, generation: int) -> _desktop.DesktopLifecycleState:
        """Resume the same target across retries; requires an installation-wide Write grant."""
        wid = _desktop.resource_id(workspace_id)
        path = _desktop.lifecycle_path(wid, generation, "resume")
        return _desktop.lifecycle(self._request("POST", path), wid, generation, resume=True)

    def discard_workspace(self, workspace_id: str, generation: int) -> _desktop.DesktopLifecycleState:
        """Permanently discard a hibernated generation. Poll until discarded to confirm cleanup."""
        wid = _desktop.resource_id(workspace_id)
        path = _desktop.lifecycle_path(wid, generation, "discard")
        return _desktop.discard_result(self._request("POST", path), wid, generation)

    def start_desktop_service(self, sandbox_id: str, timeout_seconds: int, key: str, *, size: str = "1024x768") -> Json:
        """Start the guest desktop helper. Keep the key; admission alone does not mean ready."""
        sid = _desktop.resource_id(sandbox_id)
        sandbox = self.sandbox(sid)
        return self.start(sid, _actions.service(sandbox, timeout_seconds, size), key)

    def enroll_workspace_desktop(self, sandbox_id: str) -> _desktop.WorkspaceDesktop:
        """Register the original workspace after the worker verifies its image and live display."""
        sid = _desktop.resource_id(sandbox_id)
        result = _desktop.record(self._request("POST", f"v1/sandboxes/{sid}/desktop"), sid)
        if result["sandbox_id"] != sid or result["generation"] != 1:
            raise ProtocolError("desktop enrollment identity mismatch")
        return result

    def _desktop_action(self, desktop: _desktop.WorkspaceDesktop, args: list[str], key: str, limit: int = 4096) -> bytes:
        expected = _desktop.expected_binding(desktop)
        if expected != self.workspace_desktop(expected["workspace_id"]):
            raise ProtocolError("desktop binding is no longer current")
        result = self.run(expected["sandbox_id"], _actions.command(args, limit=limit), key)
        return _actions.output(result)

    def desktop_screenshot(self, desktop: _desktop.WorkspaceDesktop, key: str, *,
                                 region: tuple[int, int, int, int] | None = None) -> bytes:
        """Return a PNG of this desktop; the bytes are retained as command stdout."""
        frame = self._desktop_action(desktop, _actions.frame_args(region), key, _actions.FRAME_LIMIT)
        return _actions.png(frame, region)

    def desktop_key(self, desktop: _desktop.WorkspaceDesktop, chord: str, key: str) -> None:
        """Press a key or chord, for example ctrl+End. Reuse key on retry."""
        self._desktop_action(desktop, _actions.key_args(chord), key)

    def desktop_type(self, desktop: _desktop.WorkspaceDesktop, text: str, key: str) -> None:
        """Type a single line in the focused guest window without interpreting it as a command."""
        self._desktop_action(desktop, _actions.type_args(text), key)

    def desktop_click(self, desktop: _desktop.WorkspaceDesktop, x: int, y: int, button: int, key: str) -> None:
        """Click a pixel of the 1024×768 guest display with button 1, 2 or 3."""
        self._desktop_action(desktop, _actions.click_args(x, y, button), key)

    def desktop_write(self, desktop: _desktop.WorkspaceDesktop, text: str, key: str) -> None:
        """Type literal text including newlines and tabs into the focused window."""
        self._desktop_action(desktop, _actions.type_args(text, multiline=True), key)

    def desktop_scroll(self, desktop: _desktop.WorkspaceDesktop, steps: int, key: str) -> None:
        """Scroll at the pointer. Positive steps scroll up."""
        self._desktop_action(desktop, _actions.scroll_args(steps), key)

    def desktop_pointer(self, desktop: _desktop.WorkspaceDesktop, action: str, x: int, y: int,
                              *extra: int, key: str) -> None:
        """Move, click or drag within the active guest display. Reuse key on retry."""
        self._desktop_action(desktop, _actions.pointer_args(action, x, y, *extra), key)

    def desktop_launch(self, desktop: _desktop.WorkspaceDesktop, app: str, key: str) -> None:
        """Launch a bundled editor, terminal, Chromium or Firefox."""
        self._desktop_action(desktop, _actions.app_args(app), key)

    def desktop_viewer_link(self, desktop: _desktop.WorkspaceDesktop) -> _desktop.DesktopViewerLink:
        """Request a one-time browser link after verifying the sandbox and generation.

        Requires Read and Execute on both IDs. Pass the result's .url to the browser.
        """
        expected = _desktop.expected_binding(desktop)
        path = _desktop.ticket_path(expected, self.workspace_desktop(expected["workspace_id"]))
        value = self._request("POST", path + "/tickets")
        return _desktop.viewer_link(self._http.base_url, path, value, self._http.headers["authorization"])

    def create_snapshot(self, sandbox_id: str, request: CreateSnapshot | Json, key: str) -> Json:
        sid, request = identity(sandbox_id), _snapshots.request(request)
        return _snapshots.created(self._request("POST", f"v1/sandboxes/{sid}/snapshots", request, key=key), sid, request["kind"])

    def fork(self, snapshot_id: str, target: CreateSandbox, key: str, *, timeout: float = 180) -> Json:
        """Boot an independent branch. Reuse its key to recover an interrupted wait."""
        source = self.snapshot(snapshot_id)
        if (source["kind"], source["state"]) != ("rootfs", "ready"):
            raise ProtocolError("fork requires a ready rootfs snapshot")
        result = self.restore_snapshot(snapshot_id, RestoreSnapshot(target), key)
        operation = self.wait_operation(result["operation"]["id"], timeout)
        branch = self.sandbox(result["sandbox"]["id"])
        if (operation["resource_id"] != branch["id"] or branch["id"] == source["source_sandbox_id"]
                or (branch["state"], branch["desired_state"]) != ("running", "running")):
            raise ProtocolError("fork did not produce an independent running sandbox")
        return branch

    def restore_snapshot(self, snapshot_id: str, request: RestoreSnapshot | Json, key: str) -> Json:
        sid, request = identity(snapshot_id), _snapshots.restore_request(request)
        return _snapshots.restored(self._request("POST", f"v1/snapshots/{sid}/restore", request, key=key), snapshot_id=sid, request=request)

    def snapshot_restoration(self, sandbox_id: str) -> Json:
        sid = identity(sandbox_id)
        return _snapshots.restored(self._request("GET", f"v1/sandboxes/{sid}/restoration"), target_id=sid)

    def snapshot(self, snapshot_id: str) -> Json:
        sid = identity(snapshot_id)
        return _snapshots.record(self._request("GET", f"v1/snapshots/{sid}"), snapshot_id=sid)

    def list_snapshots(self, sandbox_id: str | None = None, after: str | None = None, limit: int = 100) -> Json:
        sandbox_id, after, params = _snapshots.parameters(sandbox_id, after, limit)
        return _snapshots.page(self._request("GET", "v1/snapshots", params=params), sandbox_id, after, limit)

    def delete_snapshot(self, snapshot_id: str, key: str) -> Json:
        sid = identity(snapshot_id)
        return _snapshots.operation(self._request("DELETE", f"v1/snapshots/{sid}", key=key), sid)

    def credentials(self, sandbox_id: str) -> list[Json]:
        sid = identity(sandbox_id)
        return _credentials.records(self._request("GET", f"v1/sandboxes/{sid}/credentials"), sid)

    def credential(self, sandbox_id: str, binding_id: str) -> Json:
        sid, bid = identity(sandbox_id), identity(binding_id)
        return _credentials.record(self._request("GET", f"v1/sandboxes/{sid}/credentials/{bid}"), sid, bid)

    def put_credential(self, sandbox_id: str, binding_id: str, request: Json) -> Json:
        sid, bid = identity(sandbox_id), identity(binding_id)
        return _credentials.record(self._request("PUT", f"v1/sandboxes/{sid}/credentials/{bid}", request), sid, bid)

    def revoke_credential(self, sandbox_id: str, binding_id: str) -> Json:
        sid, bid = identity(sandbox_id), identity(binding_id)
        return _credentials.record(self._request("DELETE", f"v1/sandboxes/{sid}/credentials/{bid}"), sid, bid)

    def credential_ca(self, sandbox_id: str) -> Json:
        sid = identity(sandbox_id)
        return _credentials.ca(self._request("GET", f"v1/sandboxes/{sid}/credential-ca"), sid)

    def create(self, request: CreateSandbox | Json, key: str) -> wire.SandboxCreated:
        request = body(request)
        return check_created(self._request("POST", "v1/sandboxes", request, key=key), request)

    def sandbox(self, sandbox_id: str) -> wire.Sandbox:
        sid = identity(sandbox_id)
        return check_record(self._request("GET", f"v1/sandboxes/{sid}"), sid)

    def create_batch(self, request: CreateSandboxBatch | Json, key: str) -> Json:
        submitted = _batches.request(request)
        return _batches.record(self._request("POST", "v1/workbench/sandbox-batches" if submitted["replicas"] > 16 else "v1/sandbox-batches", submitted, key=key), submitted=submitted)

    def batch(self, batch_id: str) -> Json:
        bid = identity(batch_id)
        return _batches.record(self._request("GET", f"v1/sandbox-batches/{bid}"), bid)

    def batches(self, after: str | None = None, limit: int = 20) -> Json:
        after = identity(after) if after is not None else None
        params = {"limit": limit, **({"after": after} if after is not None else {})}
        return _batches.page(self._request("GET", "v1/sandbox-batches", params=params), after, limit)

    def terminate_batch(self, batch_id: str, key: str) -> Json:
        bid = identity(batch_id)
        return _batches.record(self._request("DELETE", f"v1/sandbox-batches/{bid}", key=key), bid, stopping=True)

    def create_pool(self, request: CreateSandboxPool | Json, key: str) -> Json:
        submitted = _pools.request(request)
        return _pools.record(self._request("POST", "v1/workbench/sandbox-pools" if submitted["idle_replicas"] > 8 else "v1/sandbox-pools", submitted, key=key), submitted=submitted)

    def pool(self, pool_id: str) -> Json:
        pid = identity(pool_id)
        return _pools.record(self._request("GET", f"v1/sandbox-pools/{pid}"), pid)

    def pools(self, after: str | None = None, limit: int = 20) -> Json:
        after = identity(after) if after is not None else None
        params = {"limit": limit, **({"after": after} if after is not None else {})}
        return _pools.page(self._request("GET", "v1/sandbox-pools", params=params), after, limit)

    def claim_pool(self, pool_id: str, key: str) -> Json:
        pid = identity(pool_id)
        return _pools.claim(self._request("POST", f"v1/sandbox-pools/{pid}/claims", key=key), pid)

    def retire_pool(self, pool_id: str, key: str) -> Json:
        pid = identity(pool_id)
        return _pools.record(self._request("DELETE", f"v1/sandbox-pools/{pid}", key=key), pid, retiring=True)

    def create_isolated_session(self, parent_id: str, request: CreateIsolatedSession | Json, key: str) -> Json:
        parent_id, request = identity(parent_id), body(request)
        parent, scope = self.sandbox(parent_id), self.sandbox_scope(parent_id)
        return check_isolated_created(self._request("POST", f"v1/sandboxes/{parent_id}/isolated-sessions", request, key=key), request, parent, scope)

    def sandbox_scope(self, sandbox_id: str) -> Json:
        sid = identity(sandbox_id)
        return check_scope(self._request("GET", f"v1/sandboxes/{sid}/scope"), sid)

    def isolated_sessions(self, parent_id: str, after: str | None = None, limit: int = 100) -> Json:
        params = {"limit": limit}
        if after is not None:
            params["after"] = identity(after)
        return self._request("GET", f"v1/sandboxes/{identity(parent_id)}/isolated-sessions", params=params)

    def isolated_lease(self, parent_id: str, request: CreateIsolatedSession | Json) -> SandboxLease:
        return SandboxLease(self, request, parent_id=identity(parent_id))

    def diagnostics(self, sandbox_id: str) -> Json:
        sid = identity(sandbox_id)
        value = self._request("GET", f"v1/sandboxes/{sid}/diagnostics")
        check_record(value.get("sandbox"), sid)
        if value.get("runtime") is not None:
            check_record(value["runtime"], sid, "sandbox_id")
        return value

    def network_policy(self, sandbox_id: str) -> Json:
        sid = identity(sandbox_id)
        return policy_state(self._request("GET", f"v1/sandboxes/{sid}/network-policy"), sid)

    def set_network_policy(self, sandbox_id: str, policy: Json, expected_revision: int, key: str) -> Json:
        sid = identity(sandbox_id)
        request = policy_request(expected_revision, policy)
        value = self._request("PUT", f"v1/sandboxes/{sid}/network-policy", request, key=key)
        return policy_change(value, sid, request)

    def list(self, after: str | None = None, limit: int = 100) -> Json:
        params = {"limit": limit}
        if after is not None:
            params["after"] = identity(after)
        return self._request("GET", "v1/sandboxes", params=params)

    def operation(self, operation_id: str) -> wire.Operation:
        oid = identity(operation_id)
        return check_record(self._request("GET", f"v1/operations/{oid}"), oid)

    def _change(self, sandbox_id: str, action: str, key: str) -> Json:
        sid = identity(sandbox_id)
        method, path = ("DELETE", f"v1/sandboxes/{sid}") if action == "terminate" else ("POST", f"v1/sandboxes/{sid}/{action}")
        return check_record(self._request(method, path, key=key), sid, "resource_id")

    def terminate(self, sandbox_id: str, key: str) -> Json:
        return self._change(sandbox_id, "terminate", key)

    def pause(self, sandbox_id: str, key: str) -> Json:
        return self._change(sandbox_id, "pause", key)

    def resume(self, sandbox_id: str, key: str) -> Json:
        return self._change(sandbox_id, "resume", key)

    def _wait(self, rid: str, kind: str, timeout: float) -> Json:
        rid = identity(rid)
        deadline = time.monotonic() + timeout
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise WaitTimeout(rid)
            try:
                value = check_record(self._request("GET", f"v1/{kind}/{rid}", timeout=min(30, remaining)), rid)
            except TransportError:
                if time.monotonic() >= deadline:
                    raise WaitTimeout(rid) from None
                raise
            if value.get("state") in ("succeeded", "failed", "cancelled", "timed_out"):
                if kind == "operations" and value["state"] != "succeeded":
                    raise ApiError(409, value.get("error") or {"code": "invalid_state", "message": "operation did not succeed"})
                if kind == "executions" and value.get("cleanup") != "complete":
                    raise ProtocolError("terminal result has unconfirmed cleanup")
                return value
            time.sleep(min(0.1, max(0, deadline - time.monotonic())))

    def wait_operation(self, operation_id: str, timeout: float = 60) -> Json:
        return self._wait(operation_id, "operations", timeout)

    def start(self, sandbox_id: str, command: Command | Json, key: str) -> wire.Execution:
        sid = identity(sandbox_id)
        try:
            response = self._request("POST", f"v1/sandboxes/{sid}/commands", body(command), key=key)
        except TransportError:
            raise UncertainRequest(key) from None
        except ApiError as error:
            if error.code == "backend_unavailable":
                raise UncertainRequest(key) from error
            raise
        value = check_record(response, sid, "sandbox_id")
        identity(value.get("id"))
        return value

    def execution(self, execution_id: str) -> wire.Execution:
        eid = identity(execution_id)
        return check_record(self._request("GET", f"v1/executions/{eid}"), eid)

    def cancel(self, execution_id: str) -> wire.Execution:
        eid = identity(execution_id)
        return check_record(self._request("POST", f"v1/executions/{eid}/cancel"), eid)

    def wait_execution(self, execution_id: str, timeout: float = 60) -> Json:
        return self._wait(execution_id, "executions", timeout)

    def events(self, execution_id: str, after: int = 0, *, _deadline: float | None = None) -> Iterator[Json]:
        eid = identity(execution_id)
        if not isinstance(after, int) or not 0 <= after <= 2 ** 64 - 1:
            raise ProtocolError("invalid event cursor")
        headers = {"accept": "text/event-stream", "last-event-id": f"{eid}:{after}"}
        try:
            remaining = max(0.001, min(30, _deadline - time.monotonic())) if _deadline is not None else 30
            request = self._http.build_request("GET", f"v1/executions/{eid}/events", headers=headers, timeout=remaining)
            with closing(self._http.send(request, stream=True)) as response:
                if response.status_code != 200:
                    decode_json(response.status_code, self._read(response))
                if not response.headers.get("content-type", "").startswith("text/event-stream"):
                    raise ProtocolError("expected an SSE response")
                decoder = SseDecoder(eid, after)
                for chunk in response.iter_bytes():
                    if _deadline is not None and time.monotonic() > _deadline:
                        raise WaitTimeout(eid)
                    yield from decoder.feed(chunk)
                decoder.finish()
        except httpx.RequestError:
            raise TransportError() from None

    def run(self, sandbox_id: str, command: Command | Json, key: str | None = None) -> RunOutput:
        sid, command, key = identity(sandbox_id), body(command), key if key is not None else str(uuid4())
        execution = self.start(sid, command, key)
        return self.observe(sid, execution["id"], timeout=command.get("timeout_seconds", 300) + 60,
                            max_output_bytes=command.get("max_output_bytes", 4 * 1024 * 1024))

    def observe(self, sandbox_id: str, execution_id: str, *, timeout: float = 60,
                max_output_bytes: int = 4 * 1024 * 1024) -> RunOutput:
        """Replay an accepted command by ID. Timeout only stops the local wait."""
        sid, eid = identity(sandbox_id), identity(execution_id)
        collector = Collector(sid, eid, max_output_bytes)
        deadline = time.monotonic() + timeout
        try:
            for _ in range(3):
                if time.monotonic() >= deadline:
                    raise WaitTimeout(eid)
                stream = self.events(eid, collector.cursor, _deadline=deadline)
                try:
                    for event in stream:
                        if time.monotonic() > deadline:
                            raise WaitTimeout(eid)
                        result = collector.accept(event)
                        if result is not None:
                            return result
                except TransportError:
                    time.sleep(max(0, min(0.1, deadline - time.monotonic())))
                    if time.monotonic() >= deadline:
                        raise WaitTimeout(eid) from None
                finally:
                    stream.close()
            raise ProtocolError("event stream ended before an explicit terminal result")
        except WaitTimeout:
            raise
        except Error as error:
            raise ObservationError(eid, error) from error

    def preview_ports(self, sandbox_id: str) -> list[int]:
        """Discover listening workload ports on a local container."""
        value = self._request("POST", f"v1/sandboxes/{identity(sandbox_id)}/preview", {"action":"ports"})
        return _protocol_ports(value)

    def upload_resumable(self, sandbox_id: str, path: str, data: bytes, upload_id: str) -> str:
        """Resume with the original UUID and bytes. Return the committed SHA-256."""
        upload = ResumableUpload(sandbox_id, path, data, upload_id)
        try:
            while True:
                with self._http.stream("PUT", upload.route, params=upload.params,
                                       headers={"content-type": "application/octet-stream"},
                                       content=upload.chunk) as reply:
                    progress = decode_json(reply.status_code, self._read(reply, maximum=4096))
                if upload.advance(progress):
                    return upload.sha256
        except httpx.RequestError:
            raise TransportError() from None

    def cancel_upload(self, sandbox_id: str, path: str, data: bytes, upload_id: str) -> None:
        """Discard the incomplete transfer bound to this path, UUID and digest."""
        upload = ResumableUpload(sandbox_id, path, data, upload_id)
        self._request("DELETE", upload.route, params=upload.params)

    def upload_file(self, sandbox_id: str, path: str, chunks: Iterable[bytes] | bytes) -> str:
        """Stream an atomic replacement once and verify the returned SHA-256."""
        digest = FileDigest()
        source = (chunks,) if isinstance(chunks, bytes) else chunks
        route = f"v1/sandboxes/{identity(sandbox_id)}/files/content"
        try:
            with self._http.stream("PUT", route, params={"path": path},
                                   headers={"content-type": "application/octet-stream"},
                                   content=(digest.consume(chunk) for chunk in source)) as reply:
                if not reply.is_success:
                    decode_json(reply.status_code, self._read(reply))
                return digest.verify(reply, upload=True)
        except httpx.RequestError:
            raise TransportError() from None

    def download_file(self, sandbox_id: str, path: str, max_bytes: int = MAX_FILE, *,
                      prefix: bytes = b"", sha256: str | None = None) -> Iterator[bytes]:
        """Yield the missing suffix. Supply saved bytes and original SHA-256 to resume.

        Consume the entire iterator to verify the combined file before using it.
        """
        digest = FileDigest(max_bytes)
        headers = digest.resume(prefix, sha256)
        route = f"v1/sandboxes/{identity(sandbox_id)}/files/content"
        try:
            with self._http.stream("GET", route, params={"path": path, "max_bytes": max_bytes}, headers=headers) as reply:
                if not reply.is_success:
                    decode_json(reply.status_code, self._read(reply))
                digest.download_headers(reply)
                for chunk in reply.iter_bytes():
                    yield digest.consume(chunk)
                digest.verify(reply)
        except httpx.RequestError:
            raise TransportError() from None

    def write_file(self, sandbox_id: str, path: str, data: bytes):
        if len(data) > MAX_FILE:
            raise ProtocolError("file exceeds 16 MiB transfer limit")
        self._request("PUT", f"v1/sandboxes/{identity(sandbox_id)}/files", {"path": path, "data_base64": base64.b64encode(data).decode("ascii")})

    def read_file(self, sandbox_id: str, path: str, max_bytes: int = MAX_FILE) -> bytes:
        if not 0 <= max_bytes <= MAX_FILE:
            raise ProtocolError("invalid file transfer limit")
        value = self._request("GET", f"v1/sandboxes/{identity(sandbox_id)}/files", params={"path": path, "max_bytes": max_bytes})
        return binary(value.get("data_base64"), max_bytes)

    def list_files(self, sandbox_id: str, path: str = ".") -> list[Json]:
        return self._request("GET", f"v1/sandboxes/{identity(sandbox_id)}/directories", params={"path": path})

    def remove_file(self, sandbox_id: str, path: str):
        self._request("DELETE", f"v1/sandboxes/{identity(sandbox_id)}/files", params={"path": path})

    def lease(self, request: CreateSandbox | Json) -> SandboxLease:
        return SandboxLease(self, request)

    def create_session(self, sandbox_id: str, request: SessionSpec | Json, key: str) -> Json:
        sid, request = identity(sandbox_id), body(request)
        return check_session(self._request("POST", f"v1/sandboxes/{sid}/sessions", request, key=key), sandbox_id=sid, request=request)

    def session(self, execution_id: str) -> Json:
        eid = identity(execution_id)
        return check_session(self._request("GET", f"v1/sessions/{eid}"), execution_id=eid)

    def list_sessions(self, sandbox_id: str | None = None, after: str | None = None, limit: int = 100) -> Json:
        params = {"limit": limit}
        if sandbox_id is not None:
            params["sandbox_id"] = identity(sandbox_id)
        if after is not None:
            params["after"] = identity(after)
        return self._request("GET", "v1/sessions", params=params)

    def session_control(self, execution_id: str, control: SessionControl | Json) -> Json:
        eid, request = identity(execution_id), body(control)
        sequence = request.get("sequence")
        try:
            return check_session_receipt(self._request("POST", f"v1/sessions/{eid}/controls", request), eid, sequence)
        except Error as error:
            raise SessionControlError(eid, sequence, error) from error

    def session_control_status(self, execution_id: str, sequence: int) -> Json:
        eid = identity(execution_id)
        return check_session_receipt(self._request("GET", f"v1/sessions/{eid}/controls/{sequence}"), eid, sequence)

    def wait_session_control(self, execution_id: str, sequence: int, timeout: float = 30) -> Json:
        eid, deadline = identity(execution_id), time.monotonic() + timeout
        try:
            while True:
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise WaitTimeout(eid)
                value = check_session_receipt(self._request("GET", f"v1/sessions/{eid}/controls/{sequence}", timeout=min(30, remaining)), eid, sequence)
                if value["state"] != "pending":
                    return value
                time.sleep(min(.1, max(0, deadline - time.monotonic())))
        except Error as error:
            raise SessionControlError(eid, sequence, error) from error

    def create_artifact(self, sandbox_id: str, request: CreateArtifact | Json, key: str) -> Json:
        sid, request = identity(sandbox_id), body(request)
        return check_artifact_created(self._request("POST", f"v1/sandboxes/{sid}/artifacts", request, key=key), request, sid)

    def artifact(self, artifact_id: str) -> Json:
        aid = identity(artifact_id)
        return check_record(self._request("GET", f"v1/artifacts/{aid}"), aid)

    def list_artifacts(self, sandbox_id: str | None = None, after: str | None = None, limit: int = 100) -> Json:
        params = {"limit": limit}
        if sandbox_id is not None:
            params["sandbox_id"] = identity(sandbox_id)
        if after is not None:
            params["after"] = identity(after)
        return self._request("GET", "v1/artifacts", params=params)

    def delete_artifact(self, artifact_id: str, key: str) -> Json:
        aid = identity(artifact_id)
        return check_record(self._request("DELETE", f"v1/artifacts/{aid}", key=key), aid, "resource_id")

    def artifact_bytes(self, artifact_id: str) -> bytes:
        aid = identity(artifact_id)
        metadata = self.artifact(aid)
        if metadata.get("state") != "available" or metadata.get("desired_state") != "available":
            raise ApiError(409, {"code": "invalid_state", "message": "artifact content is not available"})
        try:
            request = self._http.build_request("GET", f"v1/artifacts/{aid}/content")
            with closing(self._http.send(request, stream=True)) as response:
                raw = self._read(response, maximum=MAX_FILE)
                if response.status_code != 200:
                    decode_json(response.status_code, raw)
                if not response.headers.get("content-type", "").startswith("application/octet-stream"):
                    raise ProtocolError("expected binary artifact content")
        except httpx.RequestError:
            raise TransportError() from None
        return check_artifact_bytes(metadata, raw)

    def capture_artifact(self, sandbox_id: str, request: CreateArtifact | Json, key: str | None = None) -> Json:
        key = key if key is not None else str(uuid4())
        try:
            created = self.create_artifact(sandbox_id, request, key)
        except TransportError:
            raise UncertainRequest(key) from None
        except ApiError as error:
            if error.code == "backend_unavailable":
                raise UncertainRequest(key) from error
            raise
        aid = created["artifact"]["id"]
        try:
            self.wait_operation(created["operation"]["id"])
            artifact = self.artifact(aid)
            if artifact.get("state") != "available":
                raise ProtocolError("artifact is not available after capture")
            return artifact
        except Error as error:
            raise ArtifactError(aid, error) from error


class SandboxLease:
    def __init__(self, client: Client, request: CreateSandbox | CreateIsolatedSession | Json, *, parent_id: str | None = None):
        self.client, self.request = client, request
        self.parent_id = parent_id
        self._id: str | None = None
        self._delete_key = str(uuid4())
        self._closed = False

    @property
    def id(self) -> str:
        if self._id is None:
            raise ProtocolError("lease has not been entered")
        return self._id

    def __enter__(self):
        if self._id is not None:
            raise ProtocolError("lease cannot be entered twice")
        key = str(uuid4())
        try:
            created = self.client.create(self.request, key) if self.parent_id is None else self.client.create_isolated_session(self.parent_id, self.request, key)
        except TransportError:
            raise UncertainRequest(key) from None
        except ApiError as error:
            if error.code == "backend_unavailable":
                raise UncertainRequest(key) from error
            raise
        self._id = created["sandbox"]["id"]
        try:
            self.client.wait_operation(created["operation"]["id"])
            if self.client.sandbox(self.id).get("state") != "running":
                raise ProtocolError("sandbox is not running after create")
            return self
        except BaseException as error:
            self.__exit__(type(error), error, error.__traceback__)
            raise

    def close(self):
        if self._closed or self._id is None:
            return
        operation = self.client.terminate(self.id, self._delete_key)
        self.client.wait_operation(operation["id"])
        sandbox = self.client.sandbox(self.id)
        if sandbox.get("cleanup") != "complete" or sandbox.get("state") not in ("terminated", "failed"):
            raise ProtocolError("sandbox cleanup is not confirmed")
        self._closed = True

    def __exit__(self, exc_type, exc, traceback):
        try:
            self.close()
        except BaseException as error:
            raise CleanupError(self.id, exc, error) from error
