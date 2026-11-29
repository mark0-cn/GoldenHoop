import asyncio
import copy
import json
import unittest
from uuid import uuid4

import httpx
from goldenhoop import AsyncClient, Client, CreateTemplate, CreateSandbox, TemplateSpec, PublishTemplateVersion, ProtocolError
from goldenhoop import _templates as t

BASE = "http://127.0.0.1:8080/"
TOKEN = "template-sdk-fixture-token-0123456789abcdef"
STAMP = "2026-01-01T00:00:00Z"


def fixture():
    tid, vid, sid, op = (str(uuid4()) for _ in range(4))
    request = PublishTemplateVersion(sid, TemplateSpec(CreateSandbox("fixture", "fixture-image")))
    catalog = {"id": tid, "name": "catalog", "created_at": STAMP, "state": "active", "current_version": None,
               "create_operation": str(uuid4()), "retire_operation": None}
    version = {"id": vid, "template_id": tid, "snapshot_id": sid, "definition": t.publish_request(request)["definition"],
               "version_sha256": "a" * 64, "expected_current": None, "state": "pending", "created_at": STAMP,
               "publication_operation": op, "retire_operation": None, "error": None}
    operation = {"id": op, "resource_id": vid, "state": "pending", "created_at": STAMP, "finished_at": None, "error": None}
    return request, catalog, {"version": version, "operation": operation}


class TemplateProtocolTests(unittest.TestCase):
    def test_crossed_source_parent_defaults_operation_and_false_closure_are_rejected(self):
        request, catalog, created = fixture()
        tid = catalog["id"]
        frozen = t.publish_request(request)
        t.published(created, tid, frozen)
        for variant in range(9):
            value = copy.deepcopy(created)
            if variant == 0:
                value["version"]["template_id"] = str(uuid4())
            elif variant == 1:
                value["version"]["snapshot_id"] = str(uuid4())
            elif variant == 2:
                value["version"]["expected_current"] = str(uuid4())
            elif variant == 3:
                value["version"]["definition"]["defaults"]["resources"]["pids"] += 1
            elif variant == 4:
                value["operation"]["id"] = str(uuid4())
            elif variant == 5:
                value["version"]["state"] = "closed"
            elif variant == 6:
                value["version"]["version_sha256"] = "A" * 64
            elif variant == 7:
                value["operation"]["state"] = "succeeded"
            else:
                value["version"]["definition"]["startup"] = {"argv": ["unexpected"]}
            with self.subTest(variant=variant), self.assertRaises(ProtocolError):
                t.published(value, tid, frozen)

    def test_unknown_authority_and_nonadvancing_pages_are_rejected(self):
        request, catalog, created = fixture()
        for edit in (lambda r: r.update(source_reference={}), lambda r: r["definition"].update(profile_ceiling={}),
                     lambda r: r["definition"]["defaults"].update(host_path="/private")):
            value = copy.deepcopy(t.publish_request(request))
            edit(value)
            with self.assertRaises(ProtocolError):
                t.publish_request(value)
        for value in ({"items": [catalog, catalog], "next_cursor": None},
                      {"items": [catalog], "next_cursor": str(uuid4())}):
            with self.assertRaises(ProtocolError):
                t.page(value, None, 1)
        with self.assertRaises(ProtocolError):
            t.parameters(None, True)
        legacy = dict(created["version"], state="legacy_unverified")
        self.assertEqual(t.version(legacy, catalog["id"])["state"], "legacy_unverified")

    def test_sync_transport_replays_exact_request_and_management_uses_only_catalog_routes(self):
        request, catalog, created = fixture()
        tid, vid = catalog["id"], created["version"]["id"]
        seen, publishes = [], []

        def handler(wire):
            seen.append((wire.method, wire.url.path, wire.headers.get("idempotency-key")))
            if wire.method == "POST" and wire.url.path.endswith("/versions"):
                publishes.append((wire.headers["idempotency-key"], wire.content))
                if len(publishes) == 1:
                    raise httpx.ReadError("synthetic lost admission reply", request=wire)
                return httpx.Response(202, json=created)
            if wire.method == "POST":
                operation = dict(created["operation"], id=catalog["create_operation"], resource_id=tid, state="succeeded", finished_at=STAMP)
                return httpx.Response(201, json={"template": catalog, "operation": operation})
            if wire.method == "DELETE":
                return httpx.Response(202, json=dict(created["operation"], resource_id=vid if wire.url.path.endswith(vid) else tid, state="running"))
            if wire.url.path.endswith("/versions"):
                return httpx.Response(200, json={"items": [created["version"]], "next_cursor": None})
            if wire.url.path == "/v1/templates":
                return httpx.Response(200, json={"items": [catalog], "next_cursor": None})
            return httpx.Response(200, json=created["version"] if wire.url.path.endswith(vid) else catalog)

        with Client(BASE, TOKEN) as client:
            client._http.close()
            client._http = httpx.Client(base_url=BASE, transport=httpx.MockTransport(handler))
            self.assertEqual(client.create_template(CreateTemplate("catalog"), "create")["template"], catalog)
            self.assertEqual(client.template(tid), catalog)
            self.assertEqual(len(client.list_templates()["items"]), 1)
            self.assertEqual(client.publish_template_version(tid, request, "original-key"), created)
            self.assertEqual(client.template_version(tid, vid), created["version"])
            self.assertEqual(len(client.list_template_versions(tid)["items"]), 1)
            self.assertEqual(client.retire_template_version(tid, vid, "close")["state"], "running")
            self.assertEqual(client.retire_template(tid, "retire")["resource_id"], tid)
        self.assertEqual(publishes[0], publishes[1])
        self.assertTrue(all(path.startswith("/v1/templates") for _, path, _ in seen))


class AsyncTemplateTests(unittest.IsolatedAsyncioTestCase):
    async def test_cancelled_acceptance_keeps_original_key_and_never_deletes_source(self):
        request, catalog, created = fixture()
        tid, vid = catalog["id"], created["version"]["id"]
        accepted = asyncio.Event()
        seen = []

        async def handler(wire):
            seen.append((wire.method, wire.url.path, wire.headers.get("idempotency-key"), wire.content))
            if len(seen) == 1:
                accepted.set()
                await asyncio.Future()
            if wire.method == "POST":
                return httpx.Response(202, json=created)
            if wire.method == "DELETE":
                return httpx.Response(202, json=dict(created["operation"], state="running"))
            return httpx.Response(200, json=created["version"])

        async with AsyncClient(BASE, TOKEN) as client:
            await client._http.aclose()
            client._http = httpx.AsyncClient(base_url=BASE, transport=httpx.MockTransport(handler))
            task = asyncio.create_task(client.publish_template_version(tid, request, "original-key"))
            await asyncio.wait_for(accepted.wait(), 5)
            task.cancel()
            with self.assertRaises(asyncio.CancelledError):
                await task
            self.assertFalse(any(method == "DELETE" for method, _, _, _ in seen))
            self.assertEqual(await client.publish_template_version(tid, request, "original-key"), created)
            self.assertEqual(await client.template_version(tid, vid), created["version"])
            self.assertEqual((await client.retire_template_version(tid, vid, "close"))["state"], "running")
        self.assertEqual(seen[0], seen[1])
