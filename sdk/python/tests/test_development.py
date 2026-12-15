"""No fixture uses the operator's real checkout, credentials, or local compilers."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

from goldenhoop import Development, ProtocolError, detect_environment
from goldenhoop.development import changes, source_manifest, source_path


class RemoteDevelopment(unittest.TestCase):
    def test_three_way_updates_do_not_clobber_independent_edits(self):
        plan = changes({"a": "original", "b": "old", "delete": "old", "keep": "old"},
                       {"a": "local", "b": "new", "keep": "old", "untracked": "local"},
                       {"a": "other", "b": "old", "delete": "old", "keep": "new", "remote": "extra"})
        self.assertEqual(plan, {"upload": ["b", "untracked"], "remove": ["delete"], "conflicts": ["a"]})

    def test_manifest_excludes_unsafe_entries_and_generated_content(self):
        for name in [".git/config", ".env", "src/.env.local", ".npmrc", "keys/build.pem",
                     "target/debug/lib", "node_modules/hidden", "../other", "C:/path",
                     ".ssh/identity", "x/CON", "a\\b", "script.txt:extra", "/root"]:
            self.assertFalse(source_path(name), name)
        with tempfile.TemporaryDirectory() as location:
            root = Path(location)
            (root / ".git").mkdir()
            (root / "hello.py").write_text("print(42)")
            result = Mock(stdout=b".env\x00hello.py\x00new.key\x00")
            with patch("goldenhoop.development.subprocess.run", return_value=result):
                self.assertEqual(list(source_manifest(root)), ["hello.py"])

    def test_devcontainer_is_configuration_only(self):
        with tempfile.TemporaryDirectory() as location:
            root = Path(location)
            (root / "Cargo.toml").write_text("")
            self.assertEqual(detect_environment(root), ("rust", {}))
            path = root / ".devcontainer.json"
            path.write_text(json.dumps({"image": "python:3.12", "containerEnv": {"DEBUG": "1"}}))
            self.assertEqual(detect_environment(root), ("python", {"DEBUG": "1"}))
            for item in [{"image": "base", "postCreateCommand": "no"}, {"mounts": []},
                         {"image": "rust", "containerEnv": {"X": "${localEnv:X}"}}]:
                path.write_text(json.dumps(item))
                with self.assertRaises(ValueError):
                    detect_environment(root)

    def test_no_execution_before_open_or_after_incorrect_identity(self):
        client = Mock()
        workspace = Development(client, "c48850db-1b33-4836-96df-172f83645f68")
        with self.assertRaises(ProtocolError):
            workspace.run(["cargo", "test"])
        client._request.return_value = {"id": "unrelated", "ready": True}
        with self.assertRaises(ProtocolError):
            workspace.open()
        client.run.assert_not_called()
