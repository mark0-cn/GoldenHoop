"""Only attributable manual baseline artifacts can become public Pages history."""

from datetime import datetime, timezone
import hashlib
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import benchmark_history as history


SHA = "a" * 40
REPO = "owner/project"
NOW = datetime(2026, 2, 7, tzinfo=timezone.utc)


class HistoryTest(unittest.TestCase):
    def setUp(self):
        self.run = dict(id=15, run_attempt=2, path=".github/workflows/ci.yml", event="workflow_dispatch",
                        head_sha=SHA, head_branch="main", head_repository={"full_name": REPO},
                        display_title="Sandbox benchmark / baseline / off", status="in_progress",
                        created_at=NOW.isoformat(), conclusion=None)
        self.job = dict(name="Measure the sandbox", status="completed", conclusion="success",
                        run_attempt=1, head_sha=SHA, completed_at=NOW.isoformat())
        self.report = dict(repository=REPO, event="workflow_dispatch", ref="refs/heads/main",
                           profiling={"scenario": "off"})
        self.zip = self.make_zip({"report.json": json.dumps(self.report)})
        self.artifact = dict(name="benchmark-baseline-15-1", id=456, expired=False, **self.metadata(self.zip))
        self.current = (15, 2, SHA)
        self.dest = Path(self.enterContext(tempfile.TemporaryDirectory())) / "history"

    @staticmethod
    def metadata(blob):
        return {"size_in_bytes": len(blob), "digest": "sha256:" + hashlib.sha256(blob).hexdigest()}

    @staticmethod
    def make_zip(files):
        data = io.BytesIO()
        with ZipFile(data, "w") as archive:
            for name, body in files.items():
                archive.writestr(name, body)
        return data.getvalue()

    def api(self, url, binary=False):
        prefix = f"repos/{REPO}/actions/"
        path = url.removeprefix(prefix)
        if path.startswith("workflows/ci.yml/runs?"):
            return {"workflow_runs": [self.run]}
        if path == "runs/15":
            return self.run
        if path.startswith("runs/15/jobs?filter=latest&"):
            return {"jobs": [self.job]}
        if path.startswith("runs/15/artifacts?"):
            return {"artifacts": [self.artifact]}
        if path == "artifacts/456/zip" and binary:
            return self.zip
        self.fail(f"Unexpected request: {url}")

    def test_current_run_with_only_deployment_rerun_uses_original_measurement_once(self):
        with patch("benchmark_report.validate_published") as check:
            n = history.fetch(REPO, self.dest, current=self.current, get=self.api, now=NOW)
        check.assert_called_once_with(self.report, 15, 1, SHA)
        self.assertEqual(n, 1)
        self.assertEqual(json.loads((self.dest / "15-1/report.json").read_bytes()), self.report)

    def test_failed_latest_measurement_cannot_reuse_old_success(self):
        self.job.update(run_attempt=2, conclusion="failure")
        with self.assertRaisesRegex(ValueError, "No successful measurement"):
            history.fetch(REPO, self.dest, current=self.current, get=self.api, now=NOW)
        self.assertEqual(list(self.dest.iterdir()), [])

    def test_old_measurements_not_republished_by_recent_site_build(self):
        self.job.update(completed_at="2025-11-01T00:00:00Z")
        self.assertEqual(history.fetch(REPO, self.dest, get=self.api, now=NOW), 0)

    def test_non_main_quick_pr_and_cancelled_runs_ineligible(self):
        for change in (dict(head_branch="other"), dict(head_repository={"full_name": "fork/project"}),
                       dict(display_title="Sandbox benchmark / quick / off"), dict(event="push"),
                       dict(event="pull_request"), dict(path=".github/workflows/release-linux.yml"),
                       dict(status="completed", conclusion="cancelled")):
            with self.subTest(change=change):
                self.assertFalse(history.eligible({**self.run, **change}, REPO))

    def test_archive_bound_to_digest_repository_and_exact_members(self):
        bad_repo = {**self.report, "repository": "other/repo"}
        for files, change_digest in (({"report.json": "{}", "../file": "oops"}, False),
                                     ({"report.json": "{}", "perf.data": "raw"}, False),
                                     ({"report.json": json.dumps(bad_repo)}, False),
                                     ({"report.json": json.dumps({**self.report, "profiling": {"scenario": "agent"}})}, False),
                                     ({"report.json": json.dumps(self.report)}, True)):
            blob = self.make_zip(files)
            meta = dict(id=456, **self.metadata(blob))
            if change_digest:
                meta["digest"] = "sha256:" + "b" * 64
            with self.subTest(files=list(files), change_digest=change_digest), \
                    patch("benchmark_report.validate_published"), self.assertRaises(ValueError):
                history.read_archive(blob, meta, REPO, self.run, 1)


if __name__ == "__main__":
    unittest.main()
