"""Exercise the release entry itself without installing services on a developer machine."""
import hashlib
import io
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest

from release_installer import create_offline, render, sums, verify_offline


REPO = Path(__file__).resolve().parents[1]
ENTRY = (REPO / "packaging/installer/goldenhoop-install.sh").read_bytes().replace(b"\r\n", b"\n")
BASH = shutil.which("bash") if sys.platform != "win32" else next(
    (str(p) for p in (Path("E:/Git/bin/bash.exe"), Path("C:/Program Files/Git/bin/bash.exe")) if p.is_file()), None)


class InstallerEntry(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.name = "goldenhoop-compose.yaml"
        self.content = b"name: goldenhoop\n"
        self.pins = {self.name: hashlib.sha256(self.content).hexdigest()}
        self.archive = self.root / "offline.tar.gz"
        self.dest = self.root / "inputs"
        self.dest.mkdir()
        (self.dest / "pins").write_bytes(sums(self.pins))
        self.entry = self.root / "goldenhoop-install.sh"
        self.entry.write_bytes(render(ENTRY, "0.1.0-beta.3", self.pins))

    def consume(self, *names):
        # Run the exact embedded stdlib consumer from the rendered entry, also on Windows.
        source = self.entry.read_bytes().split(b"<<'PY'\n", 1)[1].split(b"\nPY\n", 1)[0]
        return subprocess.run([sys.executable, "-I", "-", self.archive, self.dest, *names],
                              input=source, capture_output=True, timeout=15)

    def test_offline_producer_roundtrip(self):
        data = self.root / self.name
        data.write_bytes(self.content)
        create_offline(self.archive, {self.name: data}, self.pins)
        verify_offline(self.archive, self.pins)
        result = self.consume(self.name)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((self.dest / self.name).read_bytes(), self.content)

    def test_broken_or_hostile_archives_stop_before_use(self):
        for reason, entries in [
            ("different", [(self.name, b"substituted")]), ("missing", []),
            ("duplicate", [(self.name, self.content)] * 2),
            ("unexpected path", [("../outside", b"x"), (self.name, self.content)]),
            ("symlink", [(self.name, None)])]:
            with self.subTest(reason=reason):
                with tarfile.open(self.archive, "w:gz") as archive:
                    for name, content in entries:
                        info = tarfile.TarInfo(name)
                        if content is None:
                            info.type, info.linkname = tarfile.SYMTYPE, "../outside"
                            archive.addfile(info)
                        else:
                            info.size = len(content)
                            archive.addfile(info, io.BytesIO(content))
                self.assertNotEqual(self.consume(self.name).returncode, 0)
                self.assertFalse((self.root / "outside").exists())

    @unittest.skipUnless(BASH, "requires Bash")
    def test_cancel_mixed_install_before_fetch_or_platform_check(self):
        command = [BASH, str(self.entry)]
        result = subprocess.run(command, input=b"3\n5\n0\n0\n", capture_output=True, timeout=15)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("同时部署".encode(), result.stderr)
        self.assertIn(b"0.1.0-beta.3", result.stdout)
        self.assertNotIn(b"@", self.entry.read_bytes().split(b"readonly version=", 1)[1].splitlines()[0])

    @unittest.skipUnless(BASH, "requires Bash")
    def test_unsupported_combination_is_not_substituted(self):
        result = subprocess.run([BASH, str(self.entry)], input=b"3\n5\n9\n",
                                capture_output=True, timeout=15)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("未知本机组合".encode(), result.stderr)


if __name__ == "__main__":
    unittest.main()
