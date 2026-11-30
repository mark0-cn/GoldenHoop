"""Regression checks for admitting or rejecting a stage evidence bundle."""
import json
from pathlib import Path, PurePosixPath
import subprocess
import tempfile
import unittest

from m4_stage_report import Receipt, file_sha, verify


class StageReportTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="goldenhoop-stage-")
        self.addCleanup(temporary.cleanup)
        directory = Path(temporary.name)
        self.repo = directory / "repo"
        self.repo.mkdir()
        (self.repo / "fixture.py").write_bytes(b"# original Git bytes\n")
        self.git("init", "-q")
        self.git("config", "--local", "core.autocrlf", "false")
        self.git("add", "--", "fixture.py")
        self.git("-c", "user.name=Stage test", "-c", "user.email=stage-test@example.invalid",
                 "-c", f"core.hooksPath={directory / 'no-hooks'}", "commit", "-qm", "fixture")
        self.revision = self.git("rev-parse", "HEAD")
        self.receipts = directory / "receipts"
        self.runner = PurePosixPath("/home/runner/work/GoldenHoop/GoldenHoop")
        self.rules = {"hardware": (Receipt("hardware-case", "case.json", "fixture.py"),)}
        self.jobs = {"software": {"result": "success"}, "hardware": {"result": "success"}}
        self.receipt = dict(result="passed", cleanup="complete", source_commit=self.revision,
                            source_files_sha256={str(self.runner / "fixture.py"): file_sha(b"# original Git bytes\n")})
        self.path = self.receipts / "hardware-case" / "case.json"
        self.path.parent.mkdir(parents=True)

    def git(self, *args):
        return subprocess.check_output(["git", *args], cwd=self.repo, text=True, timeout=30).strip()

    def verify_status(self, download="success", write=True):
        if write:
            self.path.write_text(json.dumps(self.receipt), encoding="utf-8")
        return verify(self.repo, self.revision, self.runner, self.receipts, self.jobs, download, self.rules)

    def test_success_is_bound_to_git_blobs_and_all_required_work(self):
        (self.repo / "fixture.py").write_bytes(b"# later worktree change\n")
        result = self.verify_status()
        self.assertEqual(result["result"], "passed")
        self.assertEqual(result["reports"]["hardware-case/case.json"]["verified_source_inputs"], 1)
        self.assertEqual(result["verified_reports"], 1)

    def test_required_hardware_skipped_and_receipt_missing_stay_failed(self):
        self.jobs["hardware"]["result"] = "skipped"
        result = self.verify_status(download="failure", write=False)
        self.assertEqual(result["result"], "failed")
        self.assertIn("hardware: skipped", result["failures"])
        self.assertIn("same-run artifact download did not complete", result["failures"])
        self.assertEqual(result["verified_reports"], 0)

    def test_incomplete_cleanup_or_changed_report_source_cannot_pass(self):
        original = dict(self.receipt)
        for change, expected in (
            ({"cleanup": "unknown"}, "contract cleanup is not confirmed"),
            ({"result": "diagnostic"}, "contract outcome differs"),
            ({"source_commit": "0" * 40}, "report revision differs"),
            ({"source_files_sha256": {"fixture.py": "0" * 64}}, "source fingerprints differ"),
            ({"source_files_sha256": {"/foreign/fixture.py": "0" * 64}}, "source lies outside"),
        ):
            with self.subTest(change=change):
                self.receipt = original | change
                report = self.verify_status()
                self.assertEqual(report["result"], "failed")
                self.assertTrue(any(expected in line for line in report["failures"]), report["failures"])


if __name__ == "__main__":
    unittest.main()
