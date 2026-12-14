import json
import unittest
from uuid import uuid4

import httpx

from goldenhoop import ApiError, AsyncClient, GoldenHoop, ProtocolError
from goldenhoop._protocol import decode_json

TOKEN = "test-credential-0000000000000000000000000"
ROOT = "https://example.invalid/team/"


class DiscoveryTests(unittest.TestCase):
    def test_permissions_and_empty_gateway_errors(self):
        for status, code in ((401, "unauthorized"), (403, "forbidden"), (404, "not_found")):
            with self.assertRaises(ApiError) as e:
                decode_json(status, b"")
            self.assertEqual(e.exception.code, code)
        with GoldenHoop(ROOT, TOKEN) as c:
            c._request = lambda *_: {"schema_version": 2}
            with self.assertRaises(ProtocolError):
                c.capabilities()
            with self.assertRaises(ValueError):
                c.create_environment("../python", "one")
            with self.assertRaises(ValueError):
                c.create_environment("python", "one", image="user-image")

    def test_named_environment_ownership_and_idempotency(self):
        sid, op = str(uuid4()), str(uuid4())
        box = dict(id=sid, profile="kubernetes-gvisor", image="example@sha256:"+"a"*64, state="running", cleanup="pending")
        operation = dict(id=op, resource_id=sid, state="succeeded")
        deletes = []
        def dispatch(request):
            self.assertTrue(str(request.url).startswith(ROOT))
            if request.url.path.endswith("/environments/python/sandboxes"):
                self.assertEqual(request.headers["idempotency-key"], "one")
                self.assertEqual(json.loads(request.content), {"ttl_seconds": 300})
                return httpx.Response(202, json={"sandbox":box,"operation":operation})
            if request.method=="DELETE":
                deletes.append(str(request.url))
                box.update(state="terminated",cleanup="complete")
                return httpx.Response(202,json=operation)
            return httpx.Response(200,json=operation if "/operations/" in request.url.path else box)
        with GoldenHoop(ROOT,TOKEN) as c:
            c._http.close()
            c._http=httpx.Client(base_url=ROOT,transport=httpx.MockTransport(dispatch))
            with c.sandboxes.connect(sid) as borrowed:
                self.assertEqual(borrowed.id,sid)
            self.assertEqual(deletes,[])
            with c.sandboxes.create("python",key="one",ttl_seconds=300) as owned:
                self.assertEqual(owned.id,sid)
            owned.close()
        self.assertEqual(deletes,[ROOT+"v1/sandboxes/"+sid])


class AsyncDiscoveryTests(unittest.IsolatedAsyncioTestCase):
    async def test_missing_or_mismatched_receipt(self):
        async with AsyncClient(ROOT,TOKEN) as c:
            async def bad(*args, **kwargs):
                return {"sandbox":{"id":str(uuid4()),"profile":"local-gvisor","image":"pinned"},
                        "operation":{"id":str(uuid4()),"resource_id":str(uuid4())}}
            c._request = bad
            with self.assertRaises(ProtocolError):
                await c.create_environment("rust","stable")
