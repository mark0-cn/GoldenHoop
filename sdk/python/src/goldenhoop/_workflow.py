"""Immutable project files and multi-environment test runs shared by both SDK clients."""
from __future__ import annotations

from hashlib import sha256
from typing import Any

import httpx

from ._protocol import ProtocolError, TransportError, decode_json
from ._workbench import checked_id

CHUNK = 4 * 1024 * 1024
_READ_ONLY = {"storage_list", "test_results", "history"}


def _action(space: str, action: str, key: str | None, options: dict[str, Any]):
    if not action or "action" in options or (action not in _READ_ONLY and not key):
        raise ValueError("workflow writes require an idempotency key")
    return f"v1/workflow/{checked_id(space)}", dict(options, action=action)


def _receipt(space, action, value, body):
    if not isinstance(value, dict):
        raise ProtocolError("missing workflow response")
    if action == "storage_list" and (value.get("space") != space or not isinstance(value.get("items"), list)):
        raise ProtocolError("project listing does not match request")
    if action == "test_results" and (value.get("run") != body.get("run")
            or type(value.get("terminal")) is not bool or not isinstance(value.get("steps"), list)):
        raise ProtocolError("test receipt does not match run")
    return value


def _start(path: str, data: bytes, key: str, version: str, commit: str):
    if not isinstance(data, bytes) or len(key) > 118 or not key:
        raise ValueError("pass bytes and a stable upload key of 1-118 characters")
    return {"path": path, "size": len(data), "sha256": sha256(data).hexdigest(), "commit": commit,
            "version": version, "chunks": [sha256(data[i:i+CHUNK]).hexdigest() for i in range(0,len(data),CHUNK)]}


def _parts(start, spec):
    upload = checked_id(start.get("upload"))
    missing = start.get("missing")
    if (not isinstance(missing, list) or any(type(i) is not int or i < 0 or i >= len(spec["chunks"]) for i in missing)
            or missing != sorted(set(missing))):
        raise ProtocolError("invalid upload manifest")
    return upload, missing


def _verified(value, space, upload, spec):
    if (value.get("id") != upload or value.get("space") != space
            or value.get("size") != spec["size"] or value.get("sha256") != spec["sha256"]):
        raise ProtocolError("project upload integrity check failed")
    return value


def _download(file, maximum):
    if type(file.get("size")) is not int or not 0 <= file["size"] <= maximum:
        raise ValueError("project download exceeds byte limit")
    return "v1/workflow/{}/files/{}".format(checked_id(file.get("space")), checked_id(file.get("id")))


def _data(reply, data, file):
    if reply.status_code != 200:
        decode_json(reply.status_code, data)
        raise ProtocolError("unexpected download status")
    if len(data) != file["size"] or sha256(data).hexdigest() != file["sha256"]:
        raise ProtocolError("project download checksum mismatch")
    return data


def _scope(space: str, value: Any, kind: str, revision: int | None = None) -> dict:
    if not isinstance(value, dict) or value.get("id" if kind == "team" else "space") != space:
        raise ProtocolError("team project identity mismatch")
    if kind == "catalog":
        if not isinstance(value.get("environments"), list):
            raise ProtocolError("invalid project catalog")
    elif (type(value.get("revision")) is not int or value["revision"] < 0
          or revision is not None and value["revision"] != revision + 1):
        raise ProtocolError("project revision mismatch")
    return value


def _team_edit(revision: int, change: dict, key: str) -> dict:
    if type(revision) is not int or revision < 0 or not key or not isinstance(change, dict) or not change.get("action"):
        raise ValueError("specify the team revision, action and a stable request key")
    return {"revision": revision, "change": change}


class WorkflowMixin:
    def project_spaces(self) -> dict:
        """Read registered projects and limits. No new sandbox is created."""
        home = self._request("GET", "v1/workflow")
        if not isinstance(home, dict) or not isinstance(home.get("spaces"), list) or home.get("chunk_bytes") != CHUNK:
            raise ProtocolError("unsupported workflow service")
        return home

    def project_team(self, space: str) -> dict:
        """Read team policy and version grants in one explicit project."""
        value = self._request("GET", f"v1/workflow/{checked_id(space)}/team")
        return _scope(space, value, "team")

    def project_catalog(self, space: str) -> dict:
        """Resolve usable environments under this project and account."""
        value = self._request("GET", f"v1/sandboxes/catalog?space={checked_id(space)}")
        return _scope(space, value, "catalog")

    def team_change(self, space: str, revision: int, change: dict, *, key: str) -> dict:
        """Apply one reviewed change. Refresh on conflict before deciding again."""
        body = _team_edit(revision, change, key)
        value = self._request("POST", f"v1/workflow/{checked_id(space)}/team", body, key=key)
        return _scope(space, value, "change", revision)

    def test_submit(self, space: str, plan_id: str, assignee: str, *, key: str, inputs: list[str] | None = None) -> dict:
        """Offer a manual or verification run. Pickup is still required."""
        reply = self.workflow(space, "test_submit", key=key, plan_id=checked_id(plan_id),
                                    assignee=checked_id(assignee), inputs=inputs)
        if reply.get("assignee") != assignee or reply.get("awaiting") is not True:
            raise ProtocolError("test assignment mismatch")
        checked_id(reply.get("run"))
        return reply

    def workflow(self, space: str, action: str, *, key: str | None = None, **options) -> dict:
        """Send a project action with an explicit stable key for every mutation."""
        url, payload = _action(space, action, key, options)
        value = self._request("POST", url, payload, key=key, timeout=480)
        return _receipt(space, action, value, payload)

    def storage_list(self, space: str, after: str | None = None) -> dict:
        return self.workflow(space, "storage_list", after=after)

    def storage_upload(self, space: str, path: str, data: bytes, *, key: str,
                            version: str = "", commit: str = "") -> dict:
        """Resubmit with the same key and bytes after a disconnect. Only missing chunks are sent."""
        spec = _start(path, data, key, version, commit)
        start = self.workflow(space, "upload_start", spec=spec, key=key)
        upload, missing = _parts(start, spec)
        try:
            for i in missing:
                route = f"v1/workflow/{space}/uploads/{upload}/{i}"
                with self._http.stream("PUT", route, headers={"content-type": "application/octet-stream"},
                                        content=data[i*CHUNK:(i+1)*CHUNK], timeout=240) as reply:
                    if reply.status_code != 204:
                        decode_json(reply.status_code, self._read(reply))
                        raise ProtocolError("unconfirmed project chunk")
        except httpx.RequestError:
            raise TransportError() from None
        end = self.workflow(space, "upload_finish", upload=upload, key=key+"-commit")
        return _verified(end, space, upload, spec)

    def storage_download(self, file: dict, *, max_bytes: int = 256 * 1024 * 1024) -> bytes:
        """Download one catalog entry and check the saved size and digest."""
        try:
            with self._http.stream("GET", _download(file, max_bytes), timeout=480) as reply:
                body = self._read(reply, timeout=480, maximum=file["size"])
                return _data(reply, body, file)
        except httpx.RequestError:
            raise TransportError() from None

    def storage_import(self, space: str, sandbox_id: str, path: str, save_as: str, *, key: str,
                            version: str = "", commit: str = "") -> dict:
        return self.workflow(space, "storage_import", key=key, sandbox_id=checked_id(sandbox_id),
                              path=path, save_as=save_as, version=version, commit=commit)

    def storage_distribute(self, space: str, plan: dict, *, key: str) -> dict:
        return self.workflow(space, "storage_distribute", key=key, plan=plan)

    def artifact_publish(self, space: str, file: str, path: str, version: str,
                             *, key: str, commit: str = "") -> dict:
        return self.workflow(space, "artifact_publish", key=key, file=checked_id(file),
                              path=path, version=version, commit=commit)

    def test_plan_create(self, space: str, plan: dict, *, key: str) -> dict:
        return self.workflow(space, "test_plan_create", key=key, plan=plan)

    def test_run(self, space: str, plan_id: str, *, key: str, inputs: list[str] | None = None) -> dict:
        """Submission returns a run ID. Inspect terminal and individual results before accepting."""
        return self.workflow(space, "test_run", key=key, plan_id=checked_id(plan_id), inputs=inputs)

    def test_retry_failed(self, space: str, run: str, *, key: str) -> dict:
        return self.workflow(space, "test_retry_failed", key=key, run=checked_id(run))

    def test_results(self, space: str, run: str, compare: str | None = None) -> dict:
        return self.workflow(space, "test_results", run=checked_id(run), compare=compare)


class AsyncWorkflowMixin:
    async def project_spaces(self) -> dict:
        """Read registered projects and limits. No new sandbox is created."""
        home = await self._request("GET", "v1/workflow")
        if not isinstance(home, dict) or not isinstance(home.get("spaces"), list) or home.get("chunk_bytes") != CHUNK:
            raise ProtocolError("unsupported workflow service")
        return home

    async def project_team(self, space: str) -> dict:
        """Read team policy and version grants in one explicit project."""
        value = await self._request("GET", f"v1/workflow/{checked_id(space)}/team")
        return _scope(space, value, "team")

    async def project_catalog(self, space: str) -> dict:
        """Resolve usable environments under this project and account."""
        value = await self._request("GET", f"v1/sandboxes/catalog?space={checked_id(space)}")
        return _scope(space, value, "catalog")

    async def team_change(self, space: str, revision: int, change: dict, *, key: str) -> dict:
        """Apply one reviewed change. Refresh on conflict before deciding again."""
        body = _team_edit(revision, change, key)
        value = await self._request("POST", f"v1/workflow/{checked_id(space)}/team", body, key=key)
        return _scope(space, value, "change", revision)

    async def test_submit(self, space: str, plan_id: str, assignee: str, *, key: str, inputs: list[str] | None = None) -> dict:
        """Offer a manual or verification run. Pickup is still required."""
        reply = await self.workflow(space, "test_submit", key=key, plan_id=checked_id(plan_id),
                                    assignee=checked_id(assignee), inputs=inputs)
        if reply.get("assignee") != assignee or reply.get("awaiting") is not True:
            raise ProtocolError("test assignment mismatch")
        checked_id(reply.get("run"))
        return reply

    async def workflow(self, space: str, action: str, *, key: str | None = None, **options) -> dict:
        """Send a project action with an explicit stable key for every mutation."""
        url, payload = _action(space, action, key, options)
        value = await self._request("POST", url, payload, key=key, timeout=480)
        return _receipt(space, action, value, payload)

    async def storage_list(self, space: str, after: str | None = None) -> dict:
        return await self.workflow(space, "storage_list", after=after)

    async def storage_upload(self, space: str, path: str, data: bytes, *, key: str,
                            version: str = "", commit: str = "") -> dict:
        """Resubmit with the same key and bytes after a disconnect. Only missing chunks are sent."""
        spec = _start(path, data, key, version, commit)
        start = await self.workflow(space, "upload_start", spec=spec, key=key)
        upload, missing = _parts(start, spec)
        try:
            for i in missing:
                route = f"v1/workflow/{space}/uploads/{upload}/{i}"
                async with self._http.stream("PUT", route, headers={"content-type": "application/octet-stream"},
                                        content=data[i*CHUNK:(i+1)*CHUNK], timeout=240) as reply:
                    if reply.status_code != 204:
                        decode_json(reply.status_code, await self._read(reply))
                        raise ProtocolError("unconfirmed project chunk")
        except httpx.RequestError:
            raise TransportError() from None
        end = await self.workflow(space, "upload_finish", upload=upload, key=key+"-commit")
        return _verified(end, space, upload, spec)

    async def storage_download(self, file: dict, *, max_bytes: int = 256 * 1024 * 1024) -> bytes:
        """Download one catalog entry and check the saved size and digest."""
        try:
            async with self._http.stream("GET", _download(file, max_bytes), timeout=480) as reply:
                body = await self._read(reply, maximum=file["size"])
                return _data(reply, body, file)
        except httpx.RequestError:
            raise TransportError() from None

    async def storage_import(self, space: str, sandbox_id: str, path: str, save_as: str, *, key: str,
                            version: str = "", commit: str = "") -> dict:
        return await self.workflow(space, "storage_import", key=key, sandbox_id=checked_id(sandbox_id),
                              path=path, save_as=save_as, version=version, commit=commit)

    async def storage_distribute(self, space: str, plan: dict, *, key: str) -> dict:
        return await self.workflow(space, "storage_distribute", key=key, plan=plan)

    async def artifact_publish(self, space: str, file: str, path: str, version: str,
                             *, key: str, commit: str = "") -> dict:
        return await self.workflow(space, "artifact_publish", key=key, file=checked_id(file),
                              path=path, version=version, commit=commit)

    async def test_plan_create(self, space: str, plan: dict, *, key: str) -> dict:
        return await self.workflow(space, "test_plan_create", key=key, plan=plan)

    async def test_run(self, space: str, plan_id: str, *, key: str, inputs: list[str] | None = None) -> dict:
        """Submission returns a run ID. Inspect terminal and individual results before accepting."""
        return await self.workflow(space, "test_run", key=key, plan_id=checked_id(plan_id), inputs=inputs)

    async def test_retry_failed(self, space: str, run: str, *, key: str) -> dict:
        return await self.workflow(space, "test_retry_failed", key=key, run=checked_id(run))

    async def test_results(self, space: str, run: str, compare: str | None = None) -> dict:
        return await self.workflow(space, "test_results", run=checked_id(run), compare=compare)
