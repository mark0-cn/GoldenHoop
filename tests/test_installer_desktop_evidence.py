"""The diagnostic artifact may contain typed facts, never arbitrary API/guest output."""
import contextlib
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import tempfile
import unittest
from unittest.mock import patch
from uuid import uuid4

from installer_desktop_evidence import clients_receipt, compact, observe, report


class ColdFailureEvidence(unittest.TestCase):
    def test_transition_failure_excludes_values_outside_the_allowlist(self):
        row = clients_receipt({"transition": {"target":"hibernated", "observed":"failed",
            "reason":"failed", "generation":2, "elapsed_ms":1250, "credential":"SECRET",
            "ledger":{"source_fenced":True,"capture_error_code":"backend_unavailable",
                      "capture_operation":"SECRET","message":"SECRET"}}})
        self.assertNotIn("SECRET",json.dumps(row))
        self.assertEqual(row["transition"]["reason"],"failed")
        self.assertEqual(row["transition"]["ledger"],{"source_fenced":True,"capture_error_code":"backend_unavailable"})

    def test_only_typed_browser_observations_survive_a_failed_capture(self):
        row = clients_receipt({"browser_failure": {"stage":"framebuffer", "reason":"first_frame_deadline",
            "binary_frames":11, "page_errors":["SECRET"], "ws_errors":True,
            "display":{"viewer":"connected", "width":1024, "url":"SECRET", "height":"SECRET"},
            "last_sample":{"viewer":"SECRET", "distinct_sampled_colors":0}}})
        self.assertEqual(row["browser_failure"], {"stage":"framebuffer", "reason":"first_frame_deadline",
            "binary_frames":11, "display":{"viewer":"connected", "width":1024},
            "last_sample":{"distinct_sampled_colors":0}})
        self.assertNotIn("SECRET", json.dumps(row))

    def test_disabled_route_only_records_the_two_observed_numeric_statuses(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, GITHUB_SHA="f"*40,
                                                              GITHUB_RUN_ID="123", GITHUB_RUN_ATTEMPT="1"):
            root = Path(tmp)
            (root/"commands-only.check-disabled-route.rc").write_text("1")
            for anon, auth, expected in (
                (401, 200, {"anonymous_http_status":401, "desktop_http_status":200}),
                (100, 599, {"anonymous_http_status":100, "desktop_http_status":599}),
                (True, False, {}),
                (99, 600, {}),
                ({"token":"SECRET"}, "404", {}),
                (None, 404, {"desktop_http_status":404}),
            ):
                with self.subTest(anonymous=anon, authenticated=auth):
                    (root/"commands-only.check-disabled-route.json").write_text(json.dumps({
                        "anonymous_http_status":anon, "desktop_http_status":auth, "headers":{"Authorization":"SECRET"},
                        "response_body":"SECRET", "http_status":200, "sandbox_id":str(uuid4())}))
                    observed = report(root, "commands-only", "check-disabled-route", 1)
                    step = observed["installations"]["commands-only"]["check-disabled-route"]
                    self.assertEqual(step["exit_code"], 1)
                    self.assertEqual(step["receipt"], expected)
                    self.assertNotIn("SECRET", json.dumps(observed))

    def test_two_installations_primary_error_and_private_payloads(self):
        first, second, sandbox, op = (str(uuid4()) for _ in range(4))
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            def step(name, code, row):
                data = json.dumps(row).encode()
                (root/(name+".rc")).write_text(str(code))
                (root/(name+".json")).write_bytes(data)
                return hashlib.sha256(data).hexdigest()
            step("desktop.doctor",0,{"installation_id":first,"mode":"firecracker"})
            digest = step("desktop.clients",0,{"result":"passed","installation_id":first,"completed_kvm_cycles":2,
                "browser_generations":3,"same_process":True,"public_cleanup":"complete","native_cleanup":"complete",
                "frames":[{"generation":1,"before":"a"*64,"after":"b"*64,"other":"SECRET"}],"extra":"SECRET"})
            step("desktop.retire",0,{"retired":first,"preserved":["SECRET"]})
            step("commands-only.doctor",0,{"installation_id":second,"mode":"commands-only"})
            step("commands-only.smoke",33,{})
            err = root/"commands-only.smoke.stderr"
            err.write_text("goldenhoop-desktop: PRIVATE_STUFF\n" + "\n".join("goldenhoop-smoke: "+json.dumps(row) for row in [
                {"stage":"create","sandbox_id":sandbox,"operation_id":op,"state":"failed","code":"quota_exceeded","body":"SECRET"},
                {"stage":"collection","sandbox_id":sandbox,"public_cleanup":"complete","native_phase":"missing","token":"SECRET"}]))
            with patch.dict(os.environ, GITHUB_SHA="f"*40,GITHUB_RUN_ID="123",GITHUB_RUN_ATTEMPT="1"):
                received = report(root,"commands-only","smoke",33)
            self.assertEqual(received["exit_code"],33)
            previous = received["installations"]["desktop"]
            self.assertEqual(previous["retire"]["receipt"],{"retired":first})
            self.assertEqual(previous["clients"]["receipt_sha256"],digest)
            self.assertEqual(previous["clients"]["receipt"]["public_cleanup"],"complete")
            failed = received["installations"]["commands-only"]["smoke"]
            self.assertEqual([r["stage"] for r in failed["errors"]],["create","collection"])
            self.assertEqual(failed["errors"][0]["code"],"quota_exceeded")
            self.assertEqual(failed["errors"][1]["native_phase"],"missing")
            self.assertNotIn("cleanup",failed["receipt"])
            self.assertNotIn("SECRET",json.dumps(received))
            self.assertNotIn("PRIVATE_STUFF",json.dumps(received))
            oversized = root/"desktop.clients.json"
            oversized.write_bytes(b'{"result":"passed"}'+b" "*70000)
            with patch.dict(os.environ, GITHUB_SHA="f"*40,GITHUB_RUN_ID="123",GITHUB_RUN_ATTEMPT="1"):
                self.assertNotIn("receipt_sha256",report(root,"commands-only","smoke",33)["installations"]["desktop"]["clients"])

    def test_sql_and_native_records_must_match_the_failed_sandbox_and_owner(self):
        install, sid, other, op, unrelated, execution = (str(uuid4()) for _ in range(6))
        schema = Path(__file__).resolve().parents[1]/"crates/store/src"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            dbpath = root/"control.db"
            with contextlib.closing(sqlite3.connect(dbpath)) as db:
                db.executescript((schema/"schema.sql").read_text())
                db.executescript((schema/"schema-v2.sql").read_text())
                db.execute("INSERT INTO sandboxes VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
                           (sid,"terminated","terminated","complete","SECRET","SECRET",None,0,500,1,2,op))
                db.executemany("INSERT INTO operations(id,resource_id,kind,state,payload) VALUES(?,?,?,?,?)",
                               [(op,sid,"create","failed",'{"error":{"code":"quota_exceeded","message":"SECRET"}}'),
                                (unrelated,other,"create","failed","{}")])
                db.execute("INSERT INTO executions(id,sandbox_id,state,payload,spec) VALUES(?,?,?,?,?)",
                           (execution,sid,"failed",'{"cleanup":"unknown","reason":"SECRET"}',"SECRET"))
                db.commit()
            (root/"records").mkdir()
            rec = root/"records"/(sid+".json")
            with patch("installer_desktop_evidence.unit_status",return_value={"ActiveState":"active"}):
                for phase in ("reserved","preparing","launch_intent","tracked","paused","collecting","vm_collected","collected"):
                    rec.write_text(json.dumps({"owner":{"installation_id":install,"sandbox_id":sid},"phase":phase}))
                    observed = observe(install,sid,dbpath,root)
                    self.assertEqual(observed["native_record"]["native_phase"],phase)
                self.assertEqual(observed["operations"],[{"operation_id":op,"state":"failed","code":"quota_exceeded"}])
                self.assertEqual(observed["executions"],[{"execution_id":execution,"state":"failed","cleanup":"unknown"}])
                self.assertNotIn("SECRET",json.dumps(observed))
                self.assertNotIn(unrelated,json.dumps(observed))
                self.assertEqual(observe(other,sid,dbpath,root)["native_record"],{"observed":False})
            self.assertEqual(compact({"native_phase":"missing"}),{"native_phase":"missing"})


if __name__ == "__main__":
    unittest.main()
