import hashlib
import hmac
import json
import sqlite3
import unittest
from types import SimpleNamespace
from unittest.mock import Mock
from uuid import uuid4

import httpx

from goldenhoop import GoldenHoop, ProtocolError
from goldenhoop.compat import Sandbox, Daytona
from goldenhoop.job_events import deliver


class WorkspaceTools(unittest.TestCase):
    def test_file_and_command_adapters_delegate_to_the_selected_sandbox(self):
        service = Mock()
        handle = service.sandboxes.create.return_value
        handle.id = str(uuid4())
        handle.run.return_value = SimpleNamespace(execution=dict(state="succeeded", exit_code=0,
                                                                  cleanup="complete", output_truncated=False),
                                                   stdout=b"ok", stderr=b"")
        handle.download.return_value = b"example"
        with Sandbox.create(client=service) as box:
            self.assertEqual(box.commands.run("echo ok").exit_code, 0)
            self.assertEqual(box.files.read("/workspace/input"), "example")
            box.files.write("output", "test")
            handle.upload.assert_called_once_with("output", b"test")
            with self.assertRaises(ValueError):
                box.files.read("../secret")
            with self.assertRaises(ValueError):
                box.files.read("/etc/passwd")
        handle.close.assert_called_once()
        daytona = Daytona(client=service)
        box = daytona.create()
        self.assertEqual(box.process.exec("printf ok").result, "ok")
        self.assertEqual(box.fs.download_file("input"), b"example")
        handle.run.return_value.execution["cleanup"] = "pending"
        with self.assertRaises(ProtocolError):
            box.commands.run("echo ok")
        daytona.delete(box)

    def test_job_and_preview_use_expected_scope(self):
        sid, jid = str(uuid4()), str(uuid4())
        with GoldenHoop("https://example.invalid/team", "x" * 42) as c:
            c._request = Mock(return_value={"id":jid, "sandbox_id":sid})
            c.submit_job(sid, {"title":"data"}, "unique")
            c._request.assert_called_once_with("POST",f"v1/sandboxes/{sid}/jobs",{"title":"data"},key="unique")
            c._request.return_value["id"] = str(uuid4())
            with self.assertRaises(ProtocolError):
                c.control_job(sid,jid,{"action":"cancel","expected_revision":1},"stop")
            c.preview_link(sid,8000)
            c._request.assert_called_with("POST",f"v1/sandboxes/{sid}/preview-links",{"port":8000,"ttl_seconds":600})

    def test_signed_changes_redact_and_resume_without_duplicate_success(self):
        sid,jid = str(uuid4()),str(uuid4())
        secret = b"w"*32
        job = dict(id=jid,sandbox_id=sid,phase="running",revision=1,elapsed_ms=7,completed=0,title="private")
        endpoint = "https://events.invalid/job"
        service = Mock()
        service.jobs.return_value = {"items":[job],"next_cursor":None}
        events=[]
        def send(request):
            self.assertNotIn("authorization", request.headers)
            self.assertNotIn(b"private", request.content)
            stamp=request.headers["X-GoldenHoop-Time"].encode()
            expected=hmac.new(secret, stamp+b"."+request.content,hashlib.sha256).hexdigest()
            self.assertEqual(request.headers["X-GoldenHoop-Signature"],"sha256="+expected)
            events.append(json.loads(request.content))
            return httpx.Response(503 if len(events)==1 else 204)
        db=sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        with httpx.Client(transport=httpx.MockTransport(send)) as http:
            with self.assertRaises(RuntimeError):
                deliver(service,endpoint,secret,db,http)
            self.assertEqual(deliver(service,endpoint,secret,db,http),1)
            self.assertEqual(deliver(service,endpoint,secret,db,http),0)
            job.update(phase="succeeded",revision=2)
            self.assertEqual(deliver(service,endpoint,secret,db,http),1)
            self.assertEqual([e["revision"] for e in events],[1,1,2])
            with self.assertRaises(ValueError):
                deliver(service,"http://events.invalid",secret,db,http)
