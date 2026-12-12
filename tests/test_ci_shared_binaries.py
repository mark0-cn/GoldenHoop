"""Check the producer/consumer contract without a Docker daemon or a Rust compilation."""

import os
from pathlib import Path
import stat
import sys
import tempfile
import unittest
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import ci_shared_binaries as bundles


class SharedBinaries(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.consumer = self.root / "consumer"
        self.consumer.mkdir()
        self.bundle = self.root / "bundle.zip"

    def build(self, family="gvisor", tools="false"):
        scope = {"revision": "a" * 40, "run": "456", "family": family, "source_tools": tools}
        source = self.root / "build"
        for name, mode in bundles.files(family, tools).items():
            path = source / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(name.encode())
            path.chmod(mode)
        return scope, bundles.pack(source, self.bundle, scope, 2)

    def test_consumer_only_retry_uses_original_build(self):
        for family, tools in (("network", "false"), ("languages", "false"), ("gvisor", "true"), ("gvisor", "false")):
            with self.subTest(family=family, tools=tools):
                scope, sha = self.build(family, tools)
                checkout = self.consumer / (family + tools)
                bundles.restore(checkout, self.bundle, scope, 3, sha)
                paths = {p.relative_to(checkout).as_posix(): p for p in checkout.rglob("*") if p.is_file()}
                if family == "gvisor" and tools == "false":
                    self.assertEqual(set(paths), {bundles.HARNESS})
                elif family == "languages":
                    self.assertEqual(set(paths), {"target/ci-fixtures/languages-agent.tar"})
                else:
                    self.assertEqual(len(paths), 7)
                    self.assertTrue(any(p.endswith(".tar") for p in paths))
                for name, path in paths.items():
                    self.assertEqual(path.read_text(), name)
                    if os.name == "posix":
                        self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o644 if name.endswith(".tar") else 0o755)
                self.bundle.unlink()

    def test_mismatched_build_never_installs_a_file(self):
        scope, sha = self.build()
        for changes, attempt, digest in (({"revision": "b" * 40}, 2, sha), ({"run": "999"}, 2, sha),
                                         ({"family": "network"}, 2, sha), ({"source_tools": "true"}, 2, sha),
                                         ({}, 1, sha), ({}, 2, "0" * 64)):
            with self.subTest(changes=changes, attempt=attempt, digest=digest):
                with self.assertRaises(ValueError):
                    bundles.restore(self.consumer, self.bundle, {**scope, **changes}, attempt, digest)
                self.assertFalse(list(self.consumer.iterdir()))

    def test_rejects_traversal_and_links_even_with_matching_digest(self):
        scope, _ = self.build()
        for extra, mode in (("../escape", stat.S_IFREG), (bundles.HARNESS, stat.S_IFLNK)):
            with self.subTest(extra=extra, mode=mode):
                altered = self.root / "altered.zip"
                with zipfile.ZipFile(self.bundle) as original, zipfile.ZipFile(altered, "w") as out:
                    for info in original.infolist():
                        if info.filename != extra:
                            out.writestr(info, original.read(info))
                    member = zipfile.ZipInfo(extra)
                    member.external_attr = (mode | 0o755) << 16
                    out.writestr(member, "../escape")
                with self.assertRaises(ValueError):
                    bundles.restore(self.consumer, altered, scope, 2, bundles.digest(altered))
                self.assertFalse(list(self.consumer.iterdir()))
                self.assertFalse((self.root / "escape").exists())

    def test_preserves_occupied_destinations(self):
        scope, sha = self.build()
        occupied = self.consumer / bundles.HARNESS
        occupied.parent.mkdir(parents=True)
        occupied.write_bytes(b"already here")
        with self.assertRaisesRegex(ValueError, "occupied"):
            bundles.restore(self.consumer, self.bundle, scope, 2, sha)
        self.assertEqual(occupied.read_bytes(), b"already here")


if __name__ == "__main__":
    unittest.main()
