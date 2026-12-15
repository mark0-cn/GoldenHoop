"""Run the same workload helper used by source review, without executing project hooks."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from uuid import uuid4
from zipfile import ZipFile

SCRIPT = Path(__file__).resolve().parents[1] / "crates/control/src/plane/development/workloads/source.py"


@unittest.skipUnless(os.name == "posix", "Linux workload")
class Changes(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.src = self.root / "project"
        self.src.mkdir()
        (self.root / ".dev-cache").mkdir()

    def command(self, mode, *, ok=True):
        out = self.root / ("source-" + uuid4().hex)
        result = subprocess.run([sys.executable, "-IBS", str(SCRIPT), mode, out.name], cwd=self.root,
                                capture_output=True, timeout=20)
        self.assertEqual(result.returncode == 0, ok, result.stderr[:300])
        return out

    def test_import_edit_export(self):
        (self.src / "src").mkdir()
        for name, data in [
            ("src/hello.txt", "one\n"), ("a.txt", "remove me\n"), ("unchanged", "same"),
            (".env", "private"), ("credentials.json", "private")
        ]:
            (self.src / name).write_text(data)
        (self.src / "linked").symlink_to(self.src / ".env")
        (self.src / "linked-dir").symlink_to(self.root)
        os.mkfifo(self.src / "pipe")
        original = json.loads(self.command("baseline").read_bytes())
        self.assertEqual(set(original["files"]), {"src/hello.txt", "a.txt", "unchanged"})
        (self.src / "src/hello.txt").write_text("two\n")
        (self.src / "untracked").write_bytes(b"a\0b")
        (self.src / "a.txt").unlink()
        updated = json.loads(self.command("inspect").read_bytes())
        self.assertNotEqual(original["files"], updated["files"])
        with ZipFile(self.command("export")) as result:
            self.assertEqual(set(result.namelist()), {"manifest.json", "changes.patch", "files/untracked", "files/src/hello.txt"})
            self.assertEqual(result.read("files/untracked"), b"a\0b")
            meta = json.loads(result.read("manifest.json"))
            self.assertEqual(meta["removed"], ["a.txt"])
            self.assertEqual(meta["not_in_patch"], ["untracked"])
            patch = result.read("changes.patch")
            self.assertIn(b"-one\n+two\n", patch)
            self.assertIn(b"+++ /dev/null", patch)
            self.assertNotIn(b"private", patch)

    def test_untrusted_baseline_cannot_read_another_path(self):
        p = self.root / ".dev-cache/source.json"
        p.write_text(json.dumps({"../outside": "c" * 64}))
        self.command("export", ok=False)
        p.unlink()
        p.symlink_to(self.root / "outside")
        (self.root / "outside").write_text("{}")
        self.command("export", ok=False)

    def test_case_collision_rejected(self):
        (self.src / "Demo").touch()
        (self.src / "demo").touch()
        self.command("baseline", ok=False)


if __name__ == "__main__":
    unittest.main()
