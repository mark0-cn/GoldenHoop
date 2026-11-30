import copy
import unittest

import httpx

from goldenhoop import AsyncClient, Client, ProtocolError
from goldenhoop import _pools

POOL = "00000000-0000-4000-8000-000000000011"
SANDBOX = "00000000-0000-4000-8000-000000000021"
OPERATION = "00000000-0000-4000-8000-000000000031"
TOKEN = "fixture-pool-transport-0123456789abcdef"
CLAIM = {
    "pool_id": POOL,
    "claimed_at": "2026-12-01T00:01:30Z",
    "allocation": {
        "sandbox": {
            "id": SANDBOX,
            "created_at": "2026-12-01T00:01:15Z",
            "expires_at": "2026-12-01T00:05:15Z",
        },
        "operation": {"resource_id": SANDBOX, "id": OPERATION, "state": "succeeded"},
    },
}


class PoolTransportTests(unittest.TestCase):
    def test_uncertain_claim_reuses_original_key(self):
        attempts = []

        def respond(req):
            attempts.append(req.headers["Idempotency-Key"])
            self.assertEqual(req.method, "POST")
            self.assertEqual(req.url.path, f"/v1/sandbox-pools/{POOL}/claims")
            self.assertEqual(req.content, b"")
            if len(attempts) == 1:
                raise httpx.ReadTimeout("lost reply", request=req)
            return httpx.Response(200, json=CLAIM)

        client = Client("http://127.0.0.1:8080", TOKEN)
        client._http.close()
        client._http = httpx.Client(base_url="http://127.0.0.1:8080",
                                    transport=httpx.MockTransport(respond))
        with client._http:
            self.assertEqual(client.claim_pool(POOL, "owned-claim"), CLAIM)
        self.assertEqual(attempts, ["owned-claim", "owned-claim"])

    def test_claim_with_failed_or_foreign_operation_is_rejected(self):
        for changes in ({"resource_id": POOL}, {"state": "running"}):
            foreign = copy.deepcopy(CLAIM)
            foreign["allocation"]["operation"].update(changes)
            with self.assertRaises(ProtocolError):
                _pools.claim(foreign, POOL)


class AsyncPoolTransportTests(unittest.IsolatedAsyncioTestCase):
    async def test_claim_uses_pool_identity_and_idempotency_key(self):
        async def respond(req):
            self.assertEqual(req.url.path, f"/v1/sandbox-pools/{POOL}/claims")
            self.assertEqual(req.headers["Idempotency-Key"], "async-claim")
            return httpx.Response(200, json=CLAIM)

        client = AsyncClient("http://127.0.0.1:8080", TOKEN)
        await client._http.aclose()
        client._http = httpx.AsyncClient(base_url="http://127.0.0.1:8080",
                                         transport=httpx.MockTransport(respond))
        async with client._http:
            self.assertEqual(await client.claim_pool(POOL, "async-claim"), CLAIM)
