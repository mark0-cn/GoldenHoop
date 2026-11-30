import copy
import json
import unittest
from uuid import uuid4

import httpx
from goldenhoop import AsyncClient, Client, CreateSandbox, CreateSandboxBatch, ProtocolError
from goldenhoop import _batches

BASE = "http://127.0.0.1:8080/"
TOKEN = "batch-sdk-fixture-token-000000000000000000"


def sample():
    created, expires = "2026-01-01T00:00:00Z", "2026-01-01T00:30:00Z"
    template = CreateSandbox("kubernetes-gvisor", "fixture@sha256:" + "12" * 32)
    members = []
    for _ in range(2):
        sid = str(uuid4())
        members.append({
            "sandbox": {"id": sid, "profile": template.profile, "image": template.image,
                        "resources": template.resources, "created_at": created, "expires_at": expires,
                        "desired_state": "running", "cleanup": "pending"},
            "create_operation": {"id": str(uuid4()), "resource_id": sid, "state": "pending"},
            "termination_operation": None,
        })
    batch = {"id": str(uuid4()), "created_at": created, "expires_at": expires,
             "termination_requested_at": None, "members": members}
    return CreateSandboxBatch(template, 2), batch


class BatchProtocolTests(unittest.TestCase):
    def test_duplicate_sandbox_and_false_cleanup_are_rejected(self):
        request, result = sample()
        duplicate = copy.deepcopy(result)
        duplicate["members"][1] = duplicate["members"][0]
        with self.assertRaises(ProtocolError):
            _batches.record(duplicate, submitted=_batches.request(request))
        false_stop = copy.deepcopy(result)
        false_stop["termination_requested_at"] = false_stop["created_at"]
        for member in false_stop["members"]:
            member["sandbox"]["desired_state"] = "terminated"
            member["termination_operation"] = {
                "id": str(uuid4()), "resource_id": member["sandbox"]["id"], "state": "succeeded",
            }
        with self.assertRaises(ProtocolError):
            _batches.record(false_stop, result["id"], stopping=True)

    def test_transport_replays_with_the_same_key_and_entire_template(self):
        request, result = sample()
        posts = []

        def handle(call):
            self.assertEqual(call.url.path, "/v1/sandbox-batches")
            posts.append((call.headers["idempotency-key"], json.loads(call.content)))
            if len(posts) == 1:
                raise httpx.ReadError("synthetic lost response", request=call)
            return httpx.Response(202, json=result)

        client = Client(BASE, TOKEN)
        client._http.close()
        client._http = httpx.Client(base_url=BASE, transport=httpx.MockTransport(handle))
        with client:
            self.assertEqual(client.create_batch(request, "original-intent"), result)
        self.assertEqual(posts, [("original-intent", _batches.request(request))] * 2)


class BatchAsyncTests(unittest.IsolatedAsyncioTestCase):
    async def test_batch_listing_and_termination_retain_original_members(self):
        _, result = sample()
        stopped = copy.deepcopy(result)
        stopped["termination_requested_at"] = stopped["created_at"]
        for member in stopped["members"]:
            member["sandbox"]["desired_state"] = "terminated"
            member["termination_operation"] = {
                "id": str(uuid4()), "resource_id": member["sandbox"]["id"], "state": "pending",
            }

        def handle(call):
            if call.method == "GET" and call.url.path == "/v1/sandbox-batches":
                self.assertEqual(call.url.params["limit"], "1")
                return httpx.Response(200, json={"items": [result], "next_cursor": None})
            self.assertEqual(call.url.path, "/v1/sandbox-batches/" + result["id"])
            if call.method == "GET":
                return httpx.Response(200, json=result)
            self.assertEqual(call.method, "DELETE")
            self.assertEqual(call.headers["idempotency-key"], "one-stop")
            return httpx.Response(202, json=stopped)

        client = AsyncClient(BASE, TOKEN)
        await client._http.aclose()
        client._http = httpx.AsyncClient(base_url=BASE, transport=httpx.MockTransport(handle))
        async with client:
            self.assertEqual((await client.batches(limit=1))["items"], [result])
            self.assertEqual(await client.batch(result["id"]), result)
            self.assertEqual(await client.terminate_batch(result["id"], "one-stop"), stopped)
