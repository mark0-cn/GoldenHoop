"""Exercise public checks with a real, loopback-only origin and a synthetic clock."""
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import importlib.util
import json
import os
from pathlib import Path
import tempfile
import threading
import sys
import unittest
from unittest.mock import patch
from urllib.error import HTTPError

SCRIPTS = Path(__file__).resolve().parents[1] / "crates/control/src/api/skills/goldenhoop/scripts"


def module(name):
    spec = importlib.util.spec_from_file_location(name, SCRIPTS / (name + ".py"))
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


with patch.dict(sys.modules, {"discover": module("discover")}):
    updates = module("updates")


def manifest(data=b"first", name="SKILL.md"):
    digest = hashlib.sha256(data).hexdigest()
    return {"name": "goldenhoop", "version": "0.1.0-alpha.2", "schema_version": 1,
            "sha256": digest, "archive": "bundle.tar", "bytes": 10240,
            "files": [{"path": name, "sha256": digest, "bytes": len(data)}]}


class Updates(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name).resolve()
        self.skill = self.root / "goldenhoop"
        self.skill.mkdir()
        self.entry = self.skill / "SKILL.md"
        self.entry.write_bytes(b"first")
        self.calls = []
        self.document = manifest()
        self.failure = None
        self.truncate = False
        self.extra_length = 0
        fixture = self

        class Server(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                fixture.calls.append((self.path, self.headers.get("Authorization"), self.headers.get("If-None-Match")))
                if fixture.failure:
                    self.send_response(fixture.failure)
                    self.send_header("Location", "/other")
                    self.end_headers()
                    return
                if fixture.truncate:
                    self.send_response(200)
                    self.send_header("Transfer-Encoding", "chunked")
                    self.end_headers()
                    self.wfile.write(b'100\r\n{"version":"0.1.0"')
                    self.close_connection = True
                    return
                payload = json.dumps(fixture.document).encode()
                etag = '"' + hashlib.sha256(payload).hexdigest() + '"'
                cached = self.headers.get("If-None-Match") == etag
                self.send_response(304 if cached else 200)
                self.send_header("ETag", etag)
                if not cached:
                    self.send_header("Content-Length", str(len(payload) + fixture.extra_length))
                self.end_headers()
                if not cached:
                    self.wfile.write(payload)

        server = ThreadingHTTPServer(("127.0.0.1", 0), Server)
        self.addCleanup(server.server_close)
        thread = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.01})
        thread.start()
        self.addCleanup(thread.join, 5)
        self.addCleanup(server.shutdown)
        self.base = f"http://127.0.0.1:{server.server_port}/tenant/"
        env = patch.dict(os.environ, {"GOLDENHOOP_ENDPOINT": self.base, "GOLDENHOOP_API_TOKEN": "private" * 6,
                                      "LOCALAPPDATA": str(self.root / "state")})
        env.start()
        self.addCleanup(env.stop)

    def check(self, hour, **args):
        return updates.check(root=self.skill, now=1_800_000_000 + hour * 3600, **args)

    def test_once_per_period_with_conditional_refresh_and_same_version_update(self):
        first = self.check(0)
        self.assertEqual(first["status"], "current")
        self.assertTrue(first["checked_now"])
        self.assertFalse(self.check(23)["checked_now"])
        self.assertEqual(self.calls, [("/tenant/console/skills/goldenhoop/manifest.json", None, None)])
        self.assertTrue(self.check(24)["checked_now"])
        self.assertTrue(self.calls[-1][2])
        self.document = manifest(b"second")
        next_check = self.check(48)
        self.assertEqual(first["version"], next_check["version"])
        self.assertEqual(next_check["status"], "update_available")
        self.assertEqual(next_check["changed_files"], ["SKILL.md"])
        self.assertEqual(self.entry.read_bytes(), b"first")
        self.entry.write_bytes(b"second")
        self.assertEqual(self.check(49)["status"], "current")
        self.assertEqual(len(self.calls), 3)
        self.assertTrue(self.check(49, force=True)["checked_now"])
        self.assertTrue(all(auth is None for _, auth, _ in self.calls))
        record = next((self.root / "state/goldenhoop").glob("*.json")).read_text()
        for item in ["private", self.base, str(self.skill)]:
            self.assertNotIn(item, record)

    def test_local_edits_and_offline_retry_without_replacing_customizations(self):
        self.check(0)
        self.entry.write_bytes(b"custom")
        self.assertEqual(self.check(1)["status"], "different")
        self.failure = 503
        with self.assertRaises(HTTPError):
            self.check(24)
        self.failure = None
        self.assertTrue(self.check(24)["checked_now"])
        self.assertEqual(self.entry.read_bytes(), b"custom")
        self.failure = 302
        with self.assertRaises(HTTPError):
            self.check(25, force=True)
        self.assertNotIn("/other", [name for name, _, _ in self.calls])

    def test_json_null_is_not_a_conditional_response_and_does_not_advance_cache(self):
        self.check(0)
        self.document = None
        with self.assertRaises(ValueError):
            self.check(24)
        self.document = manifest(b"corrected")
        self.assertEqual(self.check(24)["status"], "update_available")
        self.assertEqual(len(self.calls), 3)

    def test_short_body_cannot_pass_even_when_its_json_is_valid(self):
        self.extra_length = 3
        with self.assertRaises(ValueError):
            self.check(0)
        self.extra_length = 0
        self.assertTrue(self.check(1)["checked_now"])
        self.assertIsNone(self.calls[-1][2])

    def test_interrupted_chunked_response_does_not_stop_watch(self):
        self.truncate = True
        with patch.object(sys, "argv", ["updates.py", "--watch"]), patch.object(
                updates.time, "sleep", side_effect=KeyboardInterrupt) as sleep, patch("builtins.print") as output:
            with self.assertRaises(KeyboardInterrupt):
                updates.main()
        sleep.assert_called_once_with(300)
        self.assertEqual(json.loads(output.call_args.args[0])["status"], "unavailable")
        self.truncate = False
        self.assertEqual(self.check(0)["status"], "current")

    def test_customized_before_first_check_still_notices_remote_update(self):
        self.entry.write_bytes(b"deliberate local edits")
        self.assertEqual(self.check(0)["status"], "different")
        self.document = manifest(b"second")
        result = self.check(24)
        self.assertTrue(result["remote_changed"])
        self.assertEqual(result["status"], "update_available")
        self.assertEqual(self.check(25)["status"], "update_available")
        self.assertEqual(self.entry.read_bytes(), b"deliberate local edits")
        self.entry.write_bytes(b"second")
        self.assertEqual(self.check(26)["status"], "current")
        self.entry.write_bytes(b"second customization")
        self.assertEqual(self.check(27)["status"], "different")

    def test_mirrors_and_clock_rollback(self):
        self.check(24)
        self.assertTrue(self.check(1)["checked_now"])
        self.assertFalse(self.check(6, hours=6)["checked_now"])
        self.assertTrue(self.check(7, hours=6)["checked_now"])
        with patch.dict(os.environ, {"GOLDENHOOP_ENDPOINT": self.base + "two/"}):
            self.assertTrue(self.check(7)["checked_now"])
            self.assertIsNone(self.calls[-1][2])
        with self.assertRaises(ValueError):
            self.check(7, hours=0)

    def test_malformed_contract_or_unsafe_path_fails_without_modification(self):
        for path in ["../SKILL.md", "/secret", "a/../SKILL.md", "C:/data", "a\\b", "a//b", "aux.txt", "foo."]:
            self.document = manifest(name=path)
            with self.subTest(path=path), self.assertRaises(ValueError):
                self.check(0)
        self.document = manifest()
        self.document["files"] *= 2
        with self.assertRaises(ValueError):
            self.check(0)
        for item in ("archive", "file"):
            self.document = manifest()
            target = self.document if item == "archive" else self.document["files"][0]
            target["sha256"] = int("1" * 64)
            with self.subTest(item=item), self.assertRaises(ValueError):
                self.check(0)
        self.document = dict(manifest(), schema_version=2)
        with self.assertRaises(ValueError):
            self.check(0)
        self.assertEqual(self.entry.read_bytes(), b"first")

    def test_watch_sleeps_until_next_due_check_and_retries_errors(self):
        with patch.object(sys, "argv", ["updates.py", "--watch"]), patch.object(updates, "check", side_effect=[
            OSError("unavailable"),
            {"status": "current", "changed_files": [], "next_check_at": updates.utc(7200)}
        ]), patch.object(updates.time, "time", return_value=3600), patch.object(
                updates.time, "sleep", side_effect=[None, KeyboardInterrupt]) as sleep, patch("builtins.print"):
            with self.assertRaises(KeyboardInterrupt):
                updates.main()
        self.assertEqual([x.args[0] for x in sleep.call_args_list], [300, 3600])


if __name__ == "__main__":
    unittest.main()
