"""Verify both clients use the current generation, not the last physical ID."""
import json
from unittest import TestCase, IsolatedAsyncioTestCase
from uuid import uuid4

import httpx

from goldenhoop import Client, AsyncClient, ProtocolError

URL = "https://test.invalid/tenant/"
TOKEN = "fake-workbench-test-token-00000000000000000"


def binding():
    return dict(id=str(uuid4()), sandbox_id=str(uuid4()), desktop_workspace_id=None, generation=3,
                name="project", environment="python", desktop=False, persistence="files", state="running",
                startup_execution=None)


def dispatch(row, req):
    assert str(req.url).startswith(URL + "v1/")
    path = req.url.path.split("/v1/")[1]
    payload = json.loads(req.content) if req.content else None
    if path == "sandboxes/launch":
        assert req.method == "POST" and req.headers["idempotency-key"] == "same"
        assert payload == dict(environment="python", persistence="files")
        return httpx.Response(201, json=row)
    if path == "sandbox-inventory":
        return httpx.Response(200, json={"items": [{"binding": row}]})
    prefix = "sandboxes/" + row["id"]
    if path == prefix + "/binding":
        return httpx.Response(200, json=row)
    assert payload["sandbox_id"] == row["sandbox_id"] and payload["generation"] == row["generation"]
    if path == prefix + "/variables":
        assert req.method == "PUT" and payload["expected_revision"] == 4
        return httpx.Response(200, json=dict(payload, id=row["id"], settings_revision=5))
    assert path == prefix + "/lifecycle" and req.method == "POST"
    if payload["action"] == "delete":
        assert payload["discard_unsaved"] is True
        return httpx.Response(204)
    return httpx.Response(200, json=dict(row, state="stopped", sandbox_id=None))


class Workbench(TestCase):
    def test_installation_revision_and_effective_limits(self):
        target = str(uuid4())
        policy = {"global": {"sandboxes": 5}, "users": {}, "templates": {"python": {"sandboxes": 0}}}
        with Client(URL, TOKEN) as c:
            c._request = lambda *args: dict(installation_id=target, revision=2, policy=policy)
            self.assertEqual(c.resource_policy()["revision"], 2)
            self.assertEqual(c.update_resource_policy(target, 1, policy)["policy"], policy)
            with self.assertRaises(ProtocolError):
                c.update_resource_policy(target, 2, policy)
            with self.assertRaises(ProtocolError):
                c.update_resource_policy(str(uuid4()), 1, policy)

    def test_generation_fenced_actions(self):
        row = binding()
        with Client(URL, TOKEN) as c:
            c._http.close()
            c._http = httpx.Client(base_url=URL, transport=httpx.MockTransport(lambda req: dispatch(row, req)))
            self.assertEqual(c.launch_sandbox("python", persistence="files", key="same"), row)
            self.assertEqual(c.sandbox_inventory()["items"][0]["binding"], row)
            self.assertEqual(c.sandbox_binding(row["id"]), row)
            self.assertEqual(c.set_sandbox_variables(row, {"A": "1"}, expected_revision=4)["settings_revision"], 5)
            self.assertIsNone(c.sandbox_action(row, "close")["sandbox_id"])
            with self.assertRaises(ValueError):
                c.sandbox_action(row, "delete")
            self.assertIsNone(c.sandbox_action(row, "delete", discard_unsaved=True))

    def test_do_not_follow_inconsistent_runs(self):
        row = binding()
        with Client(URL, TOKEN) as c:
            for changes in ({"id": str(uuid4())}, {"generation": True}, {"sandbox_id": None},
                            {"generation": -1}, {"desktop_workspace_id": str(uuid4())}):
                c._request = lambda *args, **kwargs: dict(row, **changes)
                with self.assertRaises(ProtocolError):
                    c.sandbox_binding(row["id"])
            c._request = lambda *args, **kwargs: dict(row, sandbox_id=str(uuid4()))
            with self.assertRaises(ProtocolError):
                c.sandbox_action(row, "save")


class AsyncWorkbench(IsolatedAsyncioTestCase):
    async def test_async_resource_policy(self):
        target = str(uuid4())
        policy = {"global": {}, "users": {}, "templates": {}}

        async def response(*args):
            return dict(installation_id=target, revision=3, policy=policy)

        async with AsyncClient(URL, TOKEN) as c:
            c._request = response
            self.assertEqual((await c.resource_policy())["revision"], 3)
            self.assertEqual((await c.update_resource_policy(target, 2, policy))["policy"], policy)
            with self.assertRaises(ProtocolError):
                await c.update_resource_policy(target, 42, policy)

    async def test_async_same_protocol(self):
        row = binding()
        async with AsyncClient(URL, TOKEN) as c:
            await c._http.aclose()
            c._http = httpx.AsyncClient(base_url=URL, transport=httpx.MockTransport(lambda req: dispatch(row, req)))
            self.assertEqual(await c.launch_sandbox("python", key="same", persistence="files"), row)
            self.assertEqual(await c.sandbox_binding(row["id"]), row)
            self.assertEqual((await c.set_sandbox_variables(row, {"B": "1"}, expected_revision=4))["settings_revision"], 5)
            self.assertEqual((await c.sandbox_action(row, "close"))["state"], "stopped")

class ManagedHandle(TestCase):
    def test_managed_options_and_generation_guard(self):
        from goldenhoop import Sandbox
        from unittest.mock import Mock
        c = Mock()
        row = binding()
        c.launch_sandbox.return_value = row
        s = Sandbox.create("python", client=c, key="stable", persistent=True, cpu=1.5, memory="2GiB", disk="1024MiB")
        c.launch_sandbox.assert_called_once_with("python", key="stable", persistence="files", cpu_millis=1500,
                                                memory_mib=2048, workspace_mib=1024)
        self.assertEqual(s.id, row["id"])
        c.sandbox_binding.return_value = row
        s.files.upload("pkg/index.py", b"pass")
        c.upload_file.assert_called_once_with(row["sandbox_id"], "project/pkg/index.py", b"pass")
        with self.assertRaises(ValueError):
            s.files.download("../outside")
        c.sandbox_binding.return_value = dict(row, generation=4, sandbox_id=str(uuid4()))
        with self.assertRaises(ProtocolError):
            s.exec(["python", "--version"])
        c.run.assert_not_called()
        with self.assertRaises(ValueError):
            s.delete()
        s.close()
        c.sandbox_action.assert_not_called()

    def test_clone_with_checked_revision(self):
        from goldenhoop import Sandbox
        from unittest.mock import Mock
        c = Mock()
        row = binding()
        c.sandbox_binding.return_value = row
        handle = Sandbox.connect(row["id"], client=c)
        saved = dict(version=7, sha256="3" * 64)
        c.sandbox_versions.return_value = {"version": 7, "items": [saved]}
        c.clone_sandbox.return_value = dict(row, id=str(uuid4()), name="new", sandbox_id=None, state="stopped")
        copy = handle.clone("new", key="stable")
        self.assertNotEqual(copy.id, row["id"])
        c.clone_sandbox.assert_called_once_with(row["id"], "new", saved, key="stable")

def paired_dispatch(row):
    session = dict(binding=row, agent_id=str(uuid4()), key_id=str(uuid4()), version=7,
                   policy=dict(role="developer", save=True, auto_save=False, wake=True, network=False, delete=False),
                   expires_at="2099-01-01T00:00:00Z", project_root="/workspace/project")
    def handler(req):
        value = json.loads(req.content)
        assert req.method == "POST" and value["logical_id"] == row["id"]
        if req.url.path == "/tenant/v1/agent/connect":
            assert value["client"] == "python" and not value["wake"]
            return httpx.Response(200, json=session)
        assert req.url.path == "/tenant/v1/agent/save"
        assert value["generation"] == row["generation"] and value["expected_version"] == 7
        assert value["sandbox_id"] == row["sandbox_id"]
        stale = dict(row, sandbox_id=str(uuid4()))
        return httpx.Response(200, json=dict(session, version=8,
                              binding=stale if req.headers["idempotency-key"]=="crossed" else row))
    return handler


class PairedAgent(IsolatedAsyncioTestCase):
    def test_connect_and_save(self):
        row = binding()
        with Client(URL, TOKEN) as c:
            c._http.close()
            c._http=httpx.Client(base_url=URL, transport=httpx.MockTransport(paired_dispatch(row)))
            agent=c.agent_connect(row["id"], expected=row)
            self.assertEqual(c.agent_save(agent, key="one")["version"], 8)
            with self.assertRaises(ProtocolError):
                c.agent_save(agent, key="crossed")
            with self.assertRaises(ProtocolError):
                c.agent_connect(row["id"], expected=dict(row, generation=4))
            with self.assertRaises(ValueError):
                c.agent_save(dict(agent, policy=dict(agent['policy'], save=False)), key="no")
            for expiry in [None, "2000-01-01T00:00:00Z", "2099-01-01"]:
                with self.assertRaises(ProtocolError):
                    c.agent_save(dict(agent, expires_at=expiry), key="expired")
            with self.assertRaises(ProtocolError):
                c.agent_save(dict(agent, key_id=None), key="missing")

    async def test_async_connect_and_save(self):
        row = binding()
        async with AsyncClient(URL, TOKEN) as c:
            await c._http.aclose()
            c._http=httpx.AsyncClient(base_url=URL, transport=httpx.MockTransport(paired_dispatch(row)))
            agent=await c.agent_connect(row["id"], expected=row)
            self.assertEqual((await c.agent_save(agent,key="one"))["version"],8)
            with self.assertRaises(ProtocolError):
                await c.agent_save(agent,key="crossed")

class QemuBindings(IsolatedAsyncioTestCase):
    async def test_disk_version_and_retained_guest(self):
        version = uuid4()
        row = dict(binding(), environment="qemu-" + version.hex, desktop=True, persistence="machine")
        def call(req):
            self.assertEqual(req.url.path, "/tenant/v1/sandboxes/launch")
            self.assertEqual(req.headers["idempotency-key"], "vm")
            payload = json.loads(req.content)
            self.assertIn(payload["persistence"], ("memory", "machine", "files"))
            self.assertEqual(payload,dict(environment=row["environment"],desktop=True,persistence=payload["persistence"]))
            return httpx.Response(201,json=dict(row,persistence=payload["persistence"]))
        with Client(URL,TOKEN) as client:
            client._http.close()
            client._http=httpx.Client(base_url=URL,transport=httpx.MockTransport(call))
            self.assertEqual(client.launch_qemu(str(version),key="vm",desktop=True,persistence="machine"),row)
            self.assertEqual(client.launch_qemu(str(version),key="vm",desktop=True,persistence="memory")["persistence"],"memory")
            with self.assertRaises(ValueError):
                client.launch_qemu(str(version),key="vm",persistence="memory")
        async with AsyncClient(URL,TOKEN) as client:
            await client._http.aclose()
            client._http=httpx.AsyncClient(base_url=URL,transport=httpx.MockTransport(call))
            result=await client.launch_qemu(str(version),key="vm",desktop=True,persistence="machine")
            self.assertEqual(result,row)
            for mode in ("memory", "files"):
                result=await client.launch_qemu(str(version),key="vm",desktop=True,persistence=mode)
                self.assertEqual(result["persistence"],mode)
