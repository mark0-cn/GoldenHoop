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
from m6_stage_report import KUBE, package_specs, verify_gvisor_payload, verify_host, verify_namespace, verify_retained


MILESTONE_RECEIPTS = Path(__file__).resolve().parent / "fixtures" / "milestone-receipts"


def archived(name):
    return json.loads((MILESTONE_RECEIPTS / name).read_bytes())


class ReleaseEvidence(unittest.TestCase):
    def test_gvisor_payload_is_bound_to_the_archive_generation_and_the_exercised_case(self):
        # The lifecycle installer copies the CLI, wizard and service; CSI tests
        # install only the three common programs, but apply two additional journals.
        helpers = {"goldenhoop-cluster.py", "goldenhoop-cluster-service.py"}
        common = {"goldenhoopd", "goldenhoop-kube-node-route", "goldenhoop-kube-operator"}
        for schema in (1, 2, 3, 4):
            files, binaries = package_specs(schema)[KUBE]
            archive = Archive(KUBE, "unused", {p: file_sha(p.encode()) for p in
                              {*files, *(f"bin/{n}" for n in binaries)}})
            expected_helpers = helpers if schema >= 4 else set()
            self.assertEqual({p[4:] for p in files if p.startswith("bin/")}, expected_helpers)
            for key in ("gvisor-lifecycle", "gvisor-volumes"):
                names = common | ({"goldenhoop"} | expected_helpers if key == "gvisor-lifecycle" else set())
                sql = {"allocation-journal-v1.sql"}
                if key == "gvisor-volumes":
                    sql |= {"volume-journal-v1.sql", "volume-leases-v1.sql"}
                installed = {"installed_binaries_sha256": archive.selected("bin", names),
                             "applied_journals_sha256": archive.selected("sql", sql)}
                bundle = {"image_agent_sha256": archive.files["bin/goldenhoop-agent"]}
                verify_gvisor_payload(key, installed, bundle, archive)
                for name in helpers:
                    forged = deepcopy(installed)
                    programs = forged["installed_binaries_sha256"]
                    if name in programs:
                        del programs[name]
                        with self.subTest(schema=schema, case=key, missing=name), self.assertRaisesRegex(ValueError, "program digests"):
                            verify_gvisor_payload(key, forged, bundle, archive)
                    programs[name] = "0" * 64
                    with self.subTest(schema=schema, case=key, altered_or_added=name), self.assertRaisesRegex(ValueError, "program digests"):
                        verify_gvisor_payload(key, forged, bundle, archive)
                with self.assertRaisesRegex(ValueError, "journal digests"):
                    verify_gvisor_payload(key, dict(installed, applied_journals_sha256={}), bundle, archive)
                with self.assertRaisesRegex(ValueError, "image agent digest"):
                    verify_gvisor_payload(key, installed, {"image_agent_sha256": "0" * 64}, archive)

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
