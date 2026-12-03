"""Regression coverage for exact-ID receipt downloads on a partial rerun."""

import hashlib
import io
import json
from pathlib import Path
import stat
import sys
import tempfile
import unittest
from unittest.mock import patch
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import ci_download_receipts as receipts


def archive(*entries):
    data = io.BytesIO()
    with zipfile.ZipFile(data, "w") as out:
        for name, content in entries:
            out.writestr(name, content)
    return data.getvalue()


def metadata(i, blob, **overrides):
    return dict(dict(id=i, name="agent-runc", workflow_run={"id": 123}, expired=False,
                     size_in_bytes=len(blob), digest="sha256:" + hashlib.sha256(blob).hexdigest()), **overrides)


class Downloads(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.scratch = Path(tmp.name)
        self.index = self.scratch / "artifacts.json"

    def pages(self, *items):
        self.index.write_text(json.dumps([{"total_count": len(items), "artifacts": [item]} for item in items]))

    def download(self, ids, blobs):
        def gh(command, *, check, stdout, timeout):
            i = int(command[-1].split("/")[-2])
            self.assertEqual(command, ["gh", "api", f"repos/acme/example/actions/artifacts/{i}/zip"])
            stdout.write(blobs[i])
        with patch.object(receipts.subprocess, "run", side_effect=gh):
            receipts.fetch(self.scratch, "acme/example", "123", ids)

    def test_exact_id_wins_over_same_name_and_other_attempt(self):
        old = archive(("data/report.json", b"failed"))
        new = archive(("data/report.json", b"passed"))
        self.pages(metadata(1, old), metadata(2, new))
        self.download("2", {2: new})
        self.assertEqual((self.scratch / "receipts/agent-runc/data/report.json").read_bytes(), b"passed")
        self.assertEqual({p.name for p in self.scratch.iterdir()}, {"receipts", "artifacts.json"})

    def test_rejects_untrusted_identity_before_downloading(self):
        b = archive(("verdict.json", b"ok"))
        for ids, items in [
            ("1,2", [metadata(1, b), metadata(2, b)]),
            ("2", [metadata(1, b)]),
            ("1,1", [metadata(1, b)]),
            ("1", [metadata(1, b, workflow_run={"id": 124})]),
            ("1", [metadata(1, b, expired=True)]),
            ("1", [metadata(1, b, name="../escaped")]),
        ]:
            with self.subTest(ids=ids, items=items):
                self.pages(*items)
                with self.assertRaises(ValueError):
                    self.download(ids, {})

    def test_corrupt_or_unsafe_zip_leaves_no_partial_receipts(self):
        old = archive(("verdict.json", b"no"))
        new = archive(("verdict.json", b"ok"))
        link = zipfile.ZipInfo("link")
        link.external_attr = (stat.S_IFLNK | 0o777) << 16
        bad = [archive(("../escaped", b"bad")), archive((link, b"../escaped")),
               archive(("report", b"x"), ("REPORT", b"y")), archive(("empty", b""))]
        for entry, response in [(metadata(2, old), new)] + [(metadata(2, blob), blob) for blob in bad]:
            with self.subTest(digest=entry["digest"]):
                self.pages(metadata(1, new, name="completed"), entry)
                with self.assertRaises(ValueError):
                    self.download("1,2", {1: new, 2: response})
                self.assertEqual(list(self.scratch.iterdir()), [self.index])


if __name__ == "__main__":
    unittest.main()
