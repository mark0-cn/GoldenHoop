"""Failure boundaries of the release verifier with real historical receipts."""
from copy import deepcopy
from io import BytesIO
import json
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest.mock import patch

from m6_stage_report import Archive, HOST, HOST_BIN, HOST_FILES, file_sha, read_archive
from m6_stage_report import verify_host, verify_namespace, verify_retained


MILESTONE_RECEIPTS = Path(__file__).resolve().parent / "fixtures" / "milestone-receipts"


def archived(name):
    return json.loads((MILESTONE_RECEIPTS / name).read_bytes())


class ReleaseEvidence(unittest.TestCase):
    def test_new_attempt_cannot_reuse_a_passing_retained_stage(self):
        report = archived("m5-stage-46636319506-verified.json")["kubernetes"]
        revision, run_id, attempt = (report[name] for name in ("source_commit", "run_id", "run_attempt"))
        verify_retained(report, revision, run_id, attempt)
        with self.assertRaisesRegex(ValueError, "different revision, run or attempt"):
            verify_retained(report, revision, run_id, str(int(attempt) + 1))

    def test_outer_checksum_does_not_hide_changed_archive_member(self):
        revision = "f" * 40
        with tempfile.TemporaryDirectory(prefix="gh-m6-archive-test-") as folder:
            root = Path(folder)
            output = root / (HOST + "-candidate")
            output.mkdir()
            filename = HOST + ".tar.gz"
            payload = {name: (name + "\n").encode() for name in HOST_FILES}
            payload.update({f"bin/{name}": b"fixture exhibit\n" for name in HOST_BIN})
            payload["SOURCE_REVISION"] = (revision + "\n").encode()
            manifest = {name: file_sha(data) for name, data in payload.items()}
            payload["SHA256SUMS"] = "".join(f"{digest}  {name}\n"
                                            for name, digest in sorted(manifest.items())).encode()

            def write():
                with tarfile.open(output / filename, "w:gz") as tar:
                    for name, data in sorted(payload.items()):
                        info = tarfile.TarInfo("./" + name)
                        info.size, info.mode = len(data), 0o755 if name.startswith("bin/") else 0o644
                        tar.addfile(info, BytesIO(data))
                sha = file_sha((output / filename).read_bytes())
                (output / (filename + ".sha256")).write_bytes(f"{sha}  {filename}\n".encode())

            write()
            self.assertEqual(read_archive(root, HOST, revision, HOST_FILES, HOST_BIN).files, manifest)
            payload["bin/goldenhoopd"] += b"changed"
            write()
            with self.assertRaisesRegex(ValueError, "member bytes differ"):
                read_archive(root, HOST, revision, HOST_FILES, HOST_BIN)

    def test_runtime_proofs_refuse_changed_binary_and_unreleased_namespace(self):
        upgrade = archived("m6-installed-sqlite-version-upgrade-46639697702.json")["raw_report"]
        candidate = Archive(HOST + ".tar.gz", "unused", upgrade["candidate_files_sha256"])
        # The archived evidence binds to its original, pre-rewrite revision.
        with patch("m6_stage_report.HOST_BASELINE", upgrade["baseline_source"]):
            verify_host("host-upgrade", upgrade, candidate)
            crossed = deepcopy(upgrade)
            crossed["candidate_services"]["binary_sha256"] = upgrade["baseline_binary_sha256"]
            with self.assertRaisesRegex(ValueError, "upgrade executable identity differs"):
                verify_host("host-upgrade", crossed, candidate)

        namespace = archived("m6-explicit-namespace-retirement-46621955391.json")
        verify_namespace(namespace)
        namespace["actual_namespace_retirement"]["original_descriptor_absent"] = False
        with self.assertRaisesRegex(ValueError, "original_descriptor_absent"):
            verify_namespace(namespace)


if __name__ == "__main__":
    unittest.main()
