import unittest
from functools import partial
from unittest.mock import Mock, patch
from uuid import UUID, uuid4

import httpx
from goldenhoop import ApiError, AsyncClient, Client, Desktop, ProtocolError, desktop_socket_path


class WorkspaceDesktopTests(unittest.IsolatedAsyncioTestCase):
    async def test_warm_desktop_replays_one_claim_and_rejects_a_foreign_image_before_claim(self):
        from goldenhoop import _desktop
        pool, sid, operation = (str(uuid4()) for _ in range(3))
        image = "sha256:" + "b" * 64
        request = _desktop.sandbox_request({"image":image})
        template = {"profile":request.profile,"image":image,"resources":request.resources,
                    "required_capabilities":request.required_capabilities}
        allocation = {"sandbox":{**template, "id":sid, "expires_at":"2026-01-01T00:20:00Z"},
                      "operation":{"id":operation,"resource_id":sid,"state":"succeeded"}}
        claim = {"allocation":allocation,"claimed_at":"2026-01-01T00:05:00Z"}
        self.assertEqual(_desktop.standby_seconds(claim, request), 840)
        for kind in (Client, AsyncClient):
            client = Mock(spec=kind)
            client._request.return_value = {"image":image}
            client.pool.return_value = {"spec":{"template":template}}
            client.claim_pool.return_value = claim
            client.wait_operation.return_value = allocation["operation"]
            client.workspace_desktop_state.return_value = {"workspace_id":sid,"phase":"hibernated"}

            async def recover():
                result = kind.create_workspace_desktop(client, "one-claim", pool_id=pool)
                return await result if kind is AsyncClient else result

            self.assertEqual((await recover())["workspace_id"], sid)
            client.pool.return_value = {"spec":{"template":{**template,"image":"sha256:"+"c"*64}}}
            with self.assertRaises(ProtocolError):
                await recover()
            client.claim_pool.assert_called_once_with(pool,"one-claim")
            client.start_desktop_service.assert_not_called()
            client.create.assert_not_called()

    def test_handle_wakes_once_and_refuses_input_after_a_second_restore(self):
        client = Mock(spec=Client)
        wid = str(uuid4())
        asleep = dict(workspace_id=wid, sandbox_id=wid, generation=1, phase="hibernated")
        active = dict(workspace_id=wid, sandbox_id=str(uuid4()), generation=2, phase="active")
        client.workspace_desktop_state.side_effect = [asleep, asleep, active]
        client.resume_workspace.return_value = asleep | {"phase": "resuming"}
        client.workspace_desktop.return_value = active
        with patch("goldenhoop.desktop.time.sleep"), Desktop.connect(wid, client=client, auto_resume=True) as desktop:
            desktop.press("Enter", key="once")
            client.desktop_key.assert_called_once_with(active, "Return", "once")
            client.workspace_desktop.return_value = active | {"generation": 3, "sandbox_id": str(uuid4())}
            with self.assertRaises(ProtocolError):
                desktop.type("wrong target")
        client.desktop_write.assert_not_called()
        client.resume_workspace.assert_called_once_with(wid, 1)
        client.close.assert_not_called()

    def test_screen_and_auto_policy_are_part_of_creation_identity(self):
        from goldenhoop import _desktop, _desktop_actions
        defaults = {"image": "sha256:" + "a" * 64}
        self.assertEqual(_desktop.sandbox_request(defaults).metadata, {})
        for idle in (30, 1080):
            self.assertEqual(_desktop.sandbox_request(defaults, idle_seconds=idle).metadata["desktop.idle_seconds"], str(idle))
        for idle in (29, 1081, 1199):
            with self.assertRaises(ProtocolError):
                _desktop.sandbox_request(defaults, idle_seconds=idle)
        changed = _desktop.sandbox_request(defaults, "1280x720", 300, 86400)
        self.assertEqual(changed.metadata, {"desktop.size": "1280x720", "desktop.policy": "v1",
                                           "desktop.idle_seconds": "300", "desktop.retention_seconds": "86400"})
        self.assertEqual(_desktop_actions.frame_args((10, 20, 40, 50)),
                         ["screenshot", "--region", "10", "20", "40", "50"])
        with self.assertRaises(ProtocolError):
            _desktop.sandbox_request(defaults, retention_seconds=1)
        with self.assertRaises(ProtocolError):
            _desktop_actions.pointer_args("drag", 19, 500, 1600, 3)
        with self.assertRaises(ProtocolError):
            _desktop_actions.display_args("0x0")

    async def test_create_recovers_hibernated_workspace_without_another_service(self):
        sid, op = str(uuid4()), str(uuid4())
        image = "sha256:" + "d" * 64
        seen = []
        def handler(req):
            seen.append((req.method, req.url.path))
            if req.url.path == "/desktop/defaults.json":
                return httpx.Response(200, json={"image": image})
            if req.url.path == "/v1/sandboxes":
                self.assertEqual(req.headers["Idempotency-Key"], "recover-desktop-1")
                return httpx.Response(200, json={"sandbox":{"id":sid,"profile":"local-firecracker","image":image},
                                                "operation":{"id":op,"resource_id":sid}})
            if req.url.path == "/v1/operations/" + op:
                return httpx.Response(200, json={"id":op,"resource_id":sid,"state":"succeeded"})
            if req.url.path == f"/v1/workspaces/{sid}/desktop-state":
                return httpx.Response(200, json={"workspace_id":sid,"sandbox_id":sid,"generation":1,"phase":"hibernated"})
            self.fail(f"unexpected call: {req.method} {req.url.path}")
        for asynchronous in (False, True):
            kind = "AsyncClient" if asynchronous else "Client"
            with patch.object(httpx, kind, partial(getattr(httpx, kind), transport=httpx.MockTransport(handler))):
                client = (AsyncClient if asynchronous else Client)("http://127.0.0.1/", "a" * 32)
            try:
                result = client.create_workspace_desktop("recover-desktop-1")
                if asynchronous:
                    result = await result
                self.assertEqual(result["phase"], "hibernated")
                self.assertEqual(len(seen), 4)
                seen.clear()
            finally:
                if asynchronous:
                    await client.close()
                else:
                    client.close()
    async def test_sync_and_async_client_validate_the_same_binding(self):
        workspace, first, next_id = (str(uuid4()) for _ in range(3))
        token = "desktop-test-token-0123456789abcdef"
        base = "http://127.0.0.1/installation/"
        record = {"workspace_id": workspace, "sandbox_id": first, "generation": 1, "transport": "novnc"}
        nil = str(UUID(int=0))
        invalid = [
            {"workspace_id": next_id}, {"sandbox_id": nil}, {"sandbox_id": 123},
            {"sandbox_id": "unexpected-id"}, {"transport": "vnc://example.invalid"},
            *({"generation": value} for value in (0, -1, True, 1.5, 2**64, "1")),
        ]
        for async_api in (False, True):
            with self.subTest(async_api=async_api):
                replies = iter([
                    (200, dict(record, url="https://example.invalid/")),
                    (200, dict(record, sandbox_id=next_id, generation=2**64 - 1)),
                    (403, {"code": "forbidden", "message": "desktop access denied", "retryable": False}),
                    *((200, record | change) for change in invalid),
                ])

                def handler(request):
                    self.assertEqual(request.method, "GET")
                    self.assertEqual(str(request.url), f"{base}v1/workspaces/{workspace}/desktop")
                    self.assertEqual(request.headers["authorization"], f"Bearer {token}")
                    status, payload = next(replies)
                    return httpx.Response(status, json=payload)

                sdk, http = (AsyncClient, "AsyncClient") if async_api else (Client, "Client")
                transport = httpx.MockTransport(handler)
                with patch.object(httpx, http, partial(getattr(httpx, http), transport=transport)):
                    client = sdk(base, token)
                async def lookup(identity):
                    result = client.workspace_desktop(identity)
                    return await result if async_api else result

                try:
                    for malformed in (nil, "../another-workspace", "https://example.invalid/?token=1"):
                        with self.assertRaises(ProtocolError):
                            await lookup(malformed)
                    for sandbox, generation in ((first, 1), (next_id, 2**64 - 1)):
                        desktop = await lookup(workspace.upper())
                        self.assertEqual(desktop, dict(record, sandbox_id=sandbox, generation=generation))
                        self.assertEqual(desktop_socket_path(desktop),
                                         f"/v1/workspaces/{workspace}/desktop/{generation}/socket")
                    with self.assertRaises(ApiError) as ctx:
                        await lookup(workspace)
                    self.assertEqual((ctx.exception.status, ctx.exception.code), (403, "forbidden"))
                    for change in invalid:
                        with self.subTest(change=change), self.assertRaises(ProtocolError):
                            await lookup(workspace)
                    self.assertIsNone(next(replies, None))
                finally:
                    if async_api:
                        await client.close()
                    else:
                        client.close()

    def test_mutated_dictionary_cannot_inject_a_socket_destination(self):
        desktop = {"workspace_id": str(uuid4()), "generation": 1}
        for change in ({"workspace_id": "//example.invalid"}, {"generation": "1/socket?token=x"}):
            with self.subTest(change=change), self.assertRaises(ProtocolError):
                desktop_socket_path(desktop | change)

    async def test_viewer_link_checks_identity_before_issuing_tickets_and_preserves_prefix(self):
        wid, sid = str(uuid4()), str(uuid4())
        bearer, ticket = "b2" * 32, "a1" * 32
        base = "https://gateway.example/edge/team/"
        path = f"v1/workspaces/{wid}/desktop"
        binding = {"workspace_id": wid, "sandbox_id": sid, "generation": 2, "transport": "novnc"}
        for async_api in (False, True):
            sdk, http = (AsyncClient, "AsyncClient") if async_api else (Client, "Client")
            requests = []
            responses = iter([{"ticket": ticket}, {"ticket": ticket, "url": "https://foreign.invalid/"},
                              {"ticket": "a1#ticket=injected"}, {"ticket": bearer}])

            def handler(request):
                actual = str(request.url)
                requests.append(request.method)
                self.assertNotIn(ticket, actual)
                self.assertNotIn(bearer, actual)
                self.assertEqual(request.headers["authorization"], "Bearer " + bearer)
                if request.method == "GET":
                    self.assertEqual(actual, base + path)
                    return httpx.Response(200, json=binding | {"url": "https://foreign.invalid/"})
                self.assertEqual((request.method, actual, request.content), ("POST", base + path + "/2/tickets", b""))
                self.assertNotIn("idempotency-key", request.headers)
                return httpx.Response(200, json=next(responses))

            with patch.object(httpx, http, partial(getattr(httpx, http), transport=httpx.MockTransport(handler))):
                client = sdk(base, bearer)

            async def launch(value):
                result = client.desktop_viewer_link(value)
                return await result if async_api else result

            try:
                for change in ({"generation": 1}, {"sandbox_id": str(uuid4())}):
                    with self.assertRaises(ProtocolError):
                        await launch(binding | change)
                self.assertEqual(requests, ["GET", "GET"])
                link = await launch(binding)
                self.assertEqual(link.url, base + path + "/2/viewer#ticket=" + ticket)
                self.assertNotIn(ticket, repr(link))
                for _ in range(3):
                    with self.assertRaises(ProtocolError) as exc:
                        await launch(binding)
                    self.assertNotIn(ticket, str(exc.exception))
                    self.assertNotIn(bearer, str(exc.exception))
                self.assertIsNone(next(responses, None))
            finally:
                if async_api:
                    await client.close()
                else:
                    client.close()

    async def test_lifecycle_controls_are_generation_bound_and_do_not_poll_or_issue_new_work(self):
        wid, sid = str(uuid4()), str(uuid4())
        root = f"/edge/v1/workspaces/{wid}/desktop"
        for sdk, http in [(Client, "Client"), (AsyncClient, "AsyncClient")]:
            replies = iter([
                ("GET", "-state", wid, 1, "hibernated"),
                ("POST", "/1/hibernate", wid, 1, "hibernating"),
                ("POST", "/1/resume", sid, 2, "active"),
                ("POST", "/1/resume", sid, 3, "active"),
                ("GET", "-state", sid, 1, "active"),
                ("GET", "-state", wid, 1, "invented"),
                ("POST", "/1/discard", wid, 1, "discarding"),
                ("POST", "/1/discard", wid, 1, "discarded"),
                ("POST", "/1/discard", wid, 1, "active"),
            ])
            def handler(req):
                method, suffix, sandbox, gen, phase = next(replies)
                self.assertEqual((req.method, req.url.path, req.content), (method, root + suffix, b""))
                self.assertNotIn("idempotency-key", req.headers)
                return httpx.Response(200, json=dict(workspace_id=wid, sandbox_id=sandbox, generation=gen, phase=phase))
            with patch.object(httpx, http, partial(getattr(httpx, http), transport=httpx.MockTransport(handler))):
                c = sdk("http://localhost/edge", "desktop-test-token-0123456789abcdef")
            async def call(method, *args):
                reply = getattr(c, method)(*args)
                return await reply if sdk == AsyncClient else reply
            try:
                self.assertEqual((await call("workspace_desktop_state", wid))["phase"], "hibernated")
                self.assertEqual((await call("hibernate_workspace", wid, 1))["phase"], "hibernating")
                self.assertEqual((await call("resume_workspace", wid, 1))["sandbox_id"], sid)
                for name, args in [("resume_workspace", (wid, 1)), ("workspace_desktop_state", (wid,)),
                                   ("workspace_desktop_state", (wid,)), ("resume_workspace", (wid, True))]:
                    with self.assertRaises(ProtocolError):
                        await call(name, *args)
                self.assertEqual((await call("discard_workspace", wid, 1))["phase"], "discarding")
                self.assertEqual((await call("discard_workspace", wid, 1))["phase"], "discarded")
                with self.assertRaises(ProtocolError):
                    await call("discard_workspace", wid, 1)
                self.assertIsNone(next(replies, None))
            finally:
                if sdk == AsyncClient:
                    await c.close()
                else:
                    c.close()


    async def test_desktop_commands_pin_target_and_confirm_nontruncated_guest_result(self):
        from unittest.mock import AsyncMock, Mock
        from goldenhoop import RunOutput
        from goldenhoop import _desktop_actions as actions
        wid, sid = str(uuid4()), str(uuid4())
        desktop = dict(workspace_id=wid, sandbox_id=sid, generation=2, transport="novnc")
        ok = dict(id=str(uuid4()), state="succeeded", exit_code=0, output_truncated=False)
        for sdk in (Client, AsyncClient):
            c = sdk("http://localhost", "desktop-test-token-0123456789abcdef")
            mock = Mock if sdk is Client else AsyncMock
            c.workspace_desktop = mock(return_value=desktop)
            c.run = mock(return_value=RunOutput(ok, b"", b""))
            async def invoke(name, *args):
                value = getattr(c, name)(*args)
                return await value if sdk is AsyncClient else value
            try:
                bad = desktop | {"generation": 1}
                for name, args in [("desktop_key", (bad, "Return")), ("desktop_launch", (desktop, "/bin/sh")),
                                   ("desktop_key", (desktop, "ctrl+CTRL+a")),
                                   ("desktop_click", (desktop, 0, 768, 1)), ("desktop_type", (desktop, "line\nbreak"))]:
                    with self.assertRaises(ProtocolError):
                        await invoke(name, *args, "not-sent")
                self.assertFalse(c.run.called)
                for name, args, literal in [
                    ("desktop_type", ("--help '$HOME'",), ["type", "--", "--help '$HOME'"]),
                    ("desktop_click", (1023, 767, 3), ["click", "1023", "767", "3"]),
                    ("desktop_key", ("ctrl+End",), ["key", "ctrl+End"]),
                    ("desktop_launch", ("xterm",), ["launch", "xterm"]),
                    ("desktop_launch", ("chromium",), ["launch", "chromium"]),
                    ("desktop_launch", ("firefox",), ["launch", "firefox"]),
                    ("desktop_write", ("a\nb",), ["write", "--", "a\nb"]),
                    ("desktop_scroll", (-3,), ["scroll", "-3"]),
                ]:
                    await invoke(name, desktop, *args, "action-key")
                    target, cmd, key = c.run.call_args.args
                    self.assertEqual((target, cmd.argv, key), (sid, [actions.HELPER, *literal], "action-key"))
                for status, stdout in [(ok, b"not a screenshot"), (ok | {"output_truncated": True}, b"partial"),
                                       (ok | {"exit_code": 1}, b""), (ok | {"state": "failed"}, b"")]:
                    c.run.return_value = RunOutput(status, stdout, b"")
                    with self.assertRaises(ProtocolError):
                        await invoke("desktop_screenshot", desktop, "frame")
                c.sandbox = mock(return_value=dict(profile="local-firecracker", state="running", desired_state="running"))
                c.start = mock(return_value={"id": str(uuid4())})
                await invoke("start_desktop_service", sid, 540, "start-once")
                _, cmd, _ = c.start.call_args.args
                self.assertEqual((cmd.argv, cmd.timeout_seconds), ([actions.HELPER, "serve"], 540))
            finally:
                if sdk is AsyncClient:
                    await c.close()
                else:
                    c.close()
