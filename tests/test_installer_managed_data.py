"""Exercise offline receipts and Linux atomic cutover with isolated volume directories."""
from contextlib import closing
import importlib.util
import json
import os
from pathlib import Path
import sqlite3
import sys
import tempfile
import unittest
from unittest.mock import patch
from uuid import uuid4


@unittest.skipUnless(sys.platform == "linux" and os.geteuid() == 0, "root in an isolated Linux fixture")
class ManagedData(unittest.TestCase):
    def setUp(self):
        script = Path(__file__).resolve().parents[1] / "packaging/installer/managed_data.py"
        spec = importlib.util.spec_from_file_location("managed_data", script)
        self.data = data = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(data)
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.addCleanup(os.umask, os.umask(0o077))
        root = data.ROOT = Path(scratch.name)
        data.ACTIVE, data.BACKUPS, data.STAGED = root / "docker", root / "archives", root / "candidates"
        self.state, self.artifacts = root / "state", root / "artifacts"
        for directory in (data.ACTIVE, data.BACKUPS, data.STAGED, self.state, self.artifacts):
            directory.mkdir()
        self.volumes = {("state", None): self.state, ("artifacts", None): self.artifacts}
        replacement = patch.object(data, "volume", side_effect=lambda role, group: self.volumes[role, group])
        replacement.start()
        self.addCleanup(replacement.stop)
        self.instance = str(uuid4())
        self.db = self.state / "control.db"
        with closing(sqlite3.connect(self.db)) as conn:
            conn.executescript("""
                CREATE TABLE meta(key, value);
                CREATE TABLE sandboxes(cleanup, handle);
                CREATE TABLE operations(state);
                CREATE TABLE executions(state);
                CREATE TABLE sandbox_pools(retired_at);
                CREATE TABLE managed_volume_attachments(closed);
                CREATE TABLE artifacts(state, desired, cleanup);
            """)
            conn.executemany("INSERT INTO meta VALUES (?,?)", [
                ("installation_id", self.instance), ("schema_version", "33")])
            conn.commit()
        data.put(self.state / "control.worker.lock", b"")
        data.put(self.artifacts / "saved", b"original")
        self.config(data.ACTIVE, None)

    def config(self, folder, group):
        data = self.data
        data.put(folder / "compose.yaml", b"services: {}\n")
        image = "sha256:" + "2" * 64
        fields = {"VERSION":"v0.1.0-beta.3", "API_TOKEN":"a"*64, "SERVER_IMAGE":image,
                  "AGENT_LOCAL_ID":image, "DOCKER_GID":"100", "ALLOW_RUNC_DEVELOPMENT":"0", "PORT":"18080"}
        data.put(folder / ".env", "".join(f"GOLDENHOOP_{k}={v}\n" for k,v in fields.items()).encode())
        receipt = dict(kind="goldenhoop-managed-docker", version="0.1.0-beta.3", profile="local-gvisor",
                       workload_image=image, compose_sha256=data.digest(folder/"compose.yaml"))
        if group:
            data.save(folder / "volumes.json", data.overrides(group))
            receipt.update(volume_set=group, volumes_sha256=data.digest(folder/"volumes.json"))
        data.save(folder / "receipt", receipt)

    def test_copy_and_tamper_detection(self):
        data = self.data
        backup = data.archive()
        folder, manifest, _, _ = data.verify(backup)
        self.assertEqual(manifest["installation"], self.instance)
        self.assertNotIn("a" * 64, json.dumps(manifest))
        self.assertEqual((folder/"artifacts/saved").read_bytes(), b"original")
        (folder/"artifacts/saved").write_bytes(b"changed")
        with self.assertRaises(ValueError):
            data.verify(backup)

    def test_active_or_aliased_inputs_are_refused(self):
        data = self.data
        with closing(sqlite3.connect(self.db)) as conn:
            conn.execute("INSERT INTO sandboxes VALUES ('pending', 'running')")
            conn.commit()
        with self.assertRaises(ValueError):
            data.archive()
        (self.artifacts/"alias").symlink_to(self.db)
        with self.assertRaises(ValueError):
            data.inventory(self.artifacts)
        self.assertEqual(list(data.BACKUPS.iterdir()), [])

    def test_atomic_cutover_refuses_new_writes_and_preserves_original(self):
        data = self.data
        group = uuid4().hex
        stage = data.STAGED / group
        candidate = stage / "instance"
        stage.mkdir()
        candidate.mkdir()
        self.config(candidate, group)
        data.save(stage / "intent.json", dict(original=data.database(self.state),group=group,
                  current_artifacts=data.inventory(self.artifacts),current_config=data.inventory(data.ACTIVE)))
        proof = {"files":data.inventory(candidate)}
        for role in data.ROLES:
            clone = stage / role
            clone.mkdir()
            self.volumes[role,group] = clone
            proof[role] = data.copy_tree(self.volumes[role,None],clone)
        data.save(stage / "prepared.json",proof)
        (self.artifacts/"saved").write_bytes(b"late")
        with self.assertRaises(ValueError):
            data.activate(group,"0.1.0-beta.3")
        (self.artifacts/"saved").write_bytes(b"original")
        data.activate(group,"0.1.0-beta.3")
        self.assertEqual(data.config(data.ACTIVE)[0]["volume_set"],group)
        self.assertNotIn("volume_set",data.config(candidate)[0])
        with self.assertRaises(ValueError):
            data.discard(group)
        restored = self.volumes["artifacts", group] / "saved"
        restored.write_bytes(b"post-cutover")
        with self.assertRaises(ValueError):
            data.activate(group, "0.1.0-beta.3", rollback=True)
        self.assertEqual(data.config(data.ACTIVE)[0]["volume_set"], group)
        restored.write_bytes(b"original")
        data.activate(group, "0.1.0-beta.3", rollback=True)
        self.assertNotIn("volume_set", data.config(data.ACTIVE)[0])
        self.assertEqual(data.config(candidate)[0]["volume_set"], group)
        with self.assertRaises(ValueError):
            data.activate(group, "0.1.0-beta.3", rollback=True)


if __name__ == "__main__":
    unittest.main()
