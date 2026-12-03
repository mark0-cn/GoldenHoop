"""Regression coverage for exact-ID receipt downloads on a partial rerun."""

import hashlib
import io
import json
from pathlib import Path
import stat
import subprocess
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


class FixtureDownloads(unittest.TestCase):
    endpoint = "repos/acme/example/actions/artifacts/15734788455"
    artifact_id = 15734788455

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.target = Path(tmp.name) / "input"
        self.target.mkdir()
        self.bundle = archive(("fixture/bundle.tar", b"verified build"))
        self.item = metadata(self.artifact_id, self.bundle, name="ubuntu-fixture")

    def fetch(self):
        receipts.fetch_fixture(self.target, "acme/example", "123", str(self.artifact_id))

    def test_exact_fixture_without_listing_run_artifacts(self):
        # A partial rerun may put the original build past the first 100 artifacts.
        def blob(command, *, check, stdout, **kwargs):
            self.assertEqual(command, ["gh", "api", self.endpoint + "/zip"])
            self.assertTrue(check)
            stdout.write(self.bundle)

        with (
            patch.object(receipts.subprocess, "check_output", return_value=json.dumps(self.item).encode()) as meta,
            patch.object(receipts.subprocess, "run", side_effect=blob) as binary,
        ):
            self.fetch()
        meta.assert_called_once()
        self.assertEqual(meta.call_args.args[0], ["gh", "api", self.endpoint])
        binary.assert_called_once()
        self.assertEqual((self.target / "fixture/bundle.tar").read_bytes(), b"verified build")

    def test_absent_wrong_or_expired_fixture_is_not_replaced_by_name(self):
        missing = subprocess.CalledProcessError(1, ["gh", "api", self.endpoint], stderr=b"HTTP 404")
        for reason, response in [
            ("absent", missing), ("wrong ID", dict(self.item, id=self.artifact_id + 1)),
            ("wrong run", dict(self.item, workflow_run={"id": 122})),
            ("expired", dict(self.item, expired=True)),
        ]:
            with self.subTest(reason=reason):
                with (
                    patch.object(receipts.subprocess, "check_output") as meta,
                    patch.object(receipts.subprocess, "run") as binary,
                ):
                    if isinstance(response, Exception):
                        meta.side_effect = response
                    else:
                        meta.return_value = json.dumps(response).encode()
                    with self.assertRaises((ValueError, subprocess.CalledProcessError)):
                        self.fetch()
                    meta.assert_called_once()
                    self.assertEqual(meta.call_args.args[0], ["gh", "api", self.endpoint])
                    binary.assert_not_called()
                self.assertEqual(list(self.target.iterdir()), [])

    def test_verification_and_extraction_failures_leave_no_partial_fixture(self):
        unsafe = archive(("would-be-partial.tar", b"valid"), ("../outside", b"unsafe"))
        corrupt = b"not a ZIP"
        for reason, item, body in [
            ("size", self.item, self.bundle[:-1]),
            ("digest", self.item, bytes(len(self.bundle))),
            ("malformed", metadata(self.artifact_id, corrupt), corrupt),
            ("unsafe later member", metadata(self.artifact_id, unsafe), unsafe),
        ]:
            with self.subTest(reason=reason):
                with (
                    patch.object(receipts.subprocess, "check_output", return_value=json.dumps(item).encode()),
                    patch.object(receipts.subprocess, "run", side_effect=lambda *a, stdout, **kw: stdout.write(body)),
                ):
                    with self.assertRaises((ValueError, zipfile.BadZipFile)):
                        self.fetch()
                self.assertEqual(list(self.target.iterdir()), [])
                self.assertEqual(list(self.target.parent.iterdir()), [self.target])

    def test_occupied_target_is_not_overwritten(self):
        (self.target / "existing").write_bytes(b"keep")
        with (
            patch.object(receipts.subprocess, "check_output", return_value=json.dumps(self.item).encode()),
            patch.object(receipts.subprocess, "run") as binary,
        ):
            with self.assertRaises((ValueError, FileExistsError)):
                self.fetch()
            binary.assert_not_called()
        self.assertEqual(list(self.target.iterdir()), [self.target / "existing"])
        self.assertEqual((self.target / "existing").read_bytes(), b"keep")


if __name__ == "__main__":
    unittest.main()
