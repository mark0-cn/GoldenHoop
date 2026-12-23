import hashlib
import json
import unittest
from uuid import uuid4

import httpx

from goldenhoop import Client, AsyncClient, ProtocolError
from goldenhoop._workflow import CHUNK


class Service:
    def __init__(self):
        self.space, self.upload, self.run = (str(uuid4()) for _ in range(3))
        self.parts = []
        self.data = b"x" * CHUNK + b"second"
        self.item = dict(id=self.upload, space=self.space, path="test.txt", size=len(self.data),
                         sha256=hashlib.sha256(self.data).hexdigest())

    def __call__(self, req):
        route = f"/team/v1/workflow/{self.space}"
        assert req.url.host == "example.invalid"
        if req.url.path == "/team/v1/sandboxes/catalog":
            assert req.url.params["space"] == self.space
            return httpx.Response(200, json=dict(space=self.space, environments=[]))
        if req.url.path == route+"/team":
            if req.method == "GET":
                return httpx.Response(200, json=dict(id=self.space, revision=7))
            assert req.headers["idempotency-key"] == "v7"
            assert json.loads(req.content) == dict(revision=7, change=dict(action="rename", name="Validation"))
            return httpx.Response(200, json=dict(space=self.space, revision=8))
        if req.method == "PUT":
            assert req.url.path == f"{route}/uploads/{self.upload}/1"
            self.parts.append(req.content)
            return httpx.Response(204)
        if req.method == "GET":
            assert req.url.path == f"{route}/files/{self.upload}"
            return httpx.Response(200, content=self.data)
        assert req.url.path == route
        body = json.loads(req.content)
        if body["action"] == "test_submit":
            assert body["plan_id"] == self.upload
            return httpx.Response(200, json=dict(assignee=body["assignee"], awaiting=True, run=self.run))
        if body["action"] == "upload_start":
            assert len(body["spec"]["chunks"]) == 2
            assert req.headers["idempotency-key"] == "stable"
            return httpx.Response(200, json={"upload": self.upload, "missing": [1]})
        if body["action"] == "upload_finish":
            assert req.headers["idempotency-key"] == "stable-commit"
            return httpx.Response(200, json=self.item)
        assert body["action"] == "test_results"
        return httpx.Response(200, json={"run": self.run, "terminal": True, "steps": []})


class WorkflowTests(unittest.TestCase):
    def test_team_scope(self):
        s = Service()
        with Client("https://example.invalid/team/", "test-" + str(uuid4())) as c:
            c._http._transport = httpx.MockTransport(s)
            self.assertEqual(c.project_team(s.space)["revision"], 7)
            self.assertEqual(c.project_catalog(s.space)["space"], s.space)
            self.assertEqual(c.team_change(s.space, 7, dict(action="rename", name="Validation"), key="v7")["revision"],8)
            self.assertTrue(c.test_submit(s.space, s.upload, str(uuid4()), key="submit")["awaiting"])
            with self.assertRaises(ValueError):
                c.team_change(s.space, 7, dict(action="rename"), key="")
            c._http._transport = httpx.MockTransport(lambda _:httpx.Response(200,json=dict(id=str(uuid4()), revision=1)))
            with self.assertRaises(ProtocolError):
                c.project_team(s.space)

    def test_delta_and_receipt(self):
        s = Service()
        with Client("https://example.invalid/team/", "test-" + str(uuid4())) as c:
            c._http._transport = httpx.MockTransport(s)
            f = c.storage_upload(s.space, "test.txt", s.data, key="stable")
            self.assertEqual([b"second"], s.parts)
            self.assertEqual(c.storage_download(f), s.data)
            self.assertTrue(c.test_results(s.space, s.run)["terminal"])
            with self.assertRaises(ProtocolError):
                c.test_results(s.space, str(uuid4()))
            with self.assertRaises(ProtocolError):
                c.storage_download(dict(f, sha256="0" * 64))
            with self.assertRaises(ValueError):
                c.workflow(s.space, "file_delete", file=s.upload)


class AsyncWorkflowTests(unittest.IsolatedAsyncioTestCase):
    async def test_async_delta_and_receipt(self):
        s = Service()
        async with AsyncClient("https://example.invalid/team/", "test-" + str(uuid4())) as c:
            c._http._transport = httpx.MockTransport(s)
            f = await c.storage_upload(s.space, "test.txt", s.data, key="stable")
            self.assertEqual([b"second"], s.parts)
            self.assertEqual(await c.storage_download(f), s.data)
            with self.assertRaises(ProtocolError):
                await c.test_results(s.space, str(uuid4()))
