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
        if req.method == "PUT":
            assert req.url.path == f"{route}/uploads/{self.upload}/1"
            self.parts.append(req.content)
            return httpx.Response(204)
        if req.method == "GET":
            assert req.url.path == f"{route}/files/{self.upload}"
            return httpx.Response(200, content=self.data)
        assert req.url.path == route
        body = json.loads(req.content)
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
