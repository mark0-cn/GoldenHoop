import asyncio
import copy
import json
import unittest
from uuid import uuid4

import httpx
from goldenhoop import AllocateTemplateVersion, AsyncClient, Client, ProtocolError
from goldenhoop import _templates as t

BASE = 'http://127.0.0.1:8080/'
TOKEN = 'template-allocation-sdk-fixture-token-0123456789'
STAMP = '2026-01-01T00:00:00Z'


def fixture(startup=False):
    template, version, target, operation = (str(uuid4()) for _ in range(4))
    value = dict(template_id=template, version_id=version, version_sha256='a'*64,
        sandbox=dict(id=target, profile='fixture', image='fixture-image', state='pending', desired_state='running',
            cleanup='pending', created_at=STAMP, expires_at='2026-01-01T00:05:00Z', observed_at=None,
            resources=dict(cpu_millis=500, memory_bytes=256*1024**2, pids=64), metadata={}, reason=None),
        operation=dict(id=operation, resource_id=target, state='pending', created_at=STAMP, finished_at=None, error=None))
    if startup:
        value['startup'] = dict(id=str(uuid4()), sandbox_id=target, state='running', exit_code=None,
            created_at=STAMP, started_at=STAMP, finished_at=None, output_truncated=False, cleanup='pending', reason=None)
    return template, AllocateTemplateVersion(version), value


class AllocationTests(unittest.TestCase):
    def test_explicit_version_and_original_target_operation_are_required(self):
        template, request, value = fixture()
        self.assertEqual(t.allocation(value), value)  # Older content-only encoding.
        self.assertEqual(t.allocation_request(request), {'version_id': request.version_id})
        for invalid in ({}, {'version_id': request.version_id, 'target': {}}, {'version_id': '0'*32}):
            with self.assertRaises(ProtocolError):
                t.allocation_request(invalid)
        for field in ('template_id', 'version_id', 'version_sha256', 'target', 'operation'):
            changed = copy.deepcopy(value)
            if field in ('template_id', 'version_id'):
                changed[field] = str(uuid4())
            elif field == 'version_sha256':
                changed[field] = 'A'*64
            elif field == 'target':
                changed['sandbox']['id'] = str(uuid4())
            else:
                changed['operation']['resource_id'] = str(uuid4())
            with self.subTest(field=field), self.assertRaises(ProtocolError):
                t.allocation(changed, template, request.version_id, value['sandbox']['id'])
        template, request, value = fixture(True)
        for changes in ({'sandbox_id': str(uuid4())}, {'id': '0'*32}, {'started_at': None},
                        {'state': 'succeeded', 'exit_code': 0}, {'state': 'invalid'}):
            changed = copy.deepcopy(value)
            changed['startup'].update(changes)
            with self.subTest(startup=changes), self.assertRaises(ProtocolError):
                t.allocation(changed, template, request.version_id, value['sandbox']['id'])

    def test_sync_lost_reply_reuses_version_key_and_target_without_other_authority(self):
        template, request, value = fixture(True)
        seen = []

        def handler(wire):
            seen.append((wire.method, wire.url.path, wire.headers.get('idempotency-key'), wire.content))
            if len(seen) == 1:
                raise httpx.ReadError('synthetic lost admission reply', request=wire)
            if wire.method == 'POST':
                self.assertEqual(json.loads(wire.content), {'version_id': request.version_id})
                self.assertEqual(wire.url.path, f'/v1/templates/{template}/allocations')
            else:
                self.assertEqual((wire.method, wire.url.path), ('GET', f'/v1/sandboxes/{value["sandbox"]["id"]}/template-allocation'))
            return httpx.Response(202 if wire.method == 'POST' else 200, json=value)

        with Client(BASE, TOKEN) as client:
            client._http.close()
            client._http = httpx.Client(base_url=BASE, transport=httpx.MockTransport(handler))
            self.assertEqual(client.allocate_template_version(template, request, 'original-key'), value)
            self.assertEqual(client.template_allocation(value['sandbox']['id']), value)
        self.assertEqual(seen[0], seen[1])
        self.assertEqual([entry[0] for entry in seen], ['POST', 'POST', 'GET'])


class AsyncAllocationTests(unittest.IsolatedAsyncioTestCase):
    async def test_cancelled_acceptance_preserves_original_version_key_and_target(self):
        template, request, value = fixture(True)
        accepted = asyncio.Event()
        seen = []

        async def handler(wire):
            seen.append((wire.method, wire.url.path, wire.headers.get('idempotency-key'), wire.content))
            if len(seen) == 1:
                accepted.set()
                await asyncio.Future()
            return httpx.Response(202 if wire.method == 'POST' else 200, json=value)

        async with AsyncClient(BASE, TOKEN) as client:
            await client._http.aclose()
            client._http = httpx.AsyncClient(base_url=BASE, transport=httpx.MockTransport(handler))
            task = asyncio.create_task(client.allocate_template_version(template, request, 'original-key'))
            await asyncio.wait_for(accepted.wait(), 5)
            task.cancel()
            with self.assertRaises(asyncio.CancelledError):
                await task
            self.assertEqual(await client.allocate_template_version(template, request, 'original-key'), value)
            self.assertEqual(await client.template_allocation(value['sandbox']['id']), value)
        self.assertEqual(seen[0], seen[1])
        self.assertEqual([entry[0] for entry in seen], ['POST', 'POST', 'GET'])
