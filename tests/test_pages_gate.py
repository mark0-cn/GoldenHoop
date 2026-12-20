"""Only evidence for the merged PR can authorize deployment."""

import json
import sys
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from verify_pages_gate import GateError, Pending, pages, verify


class PagesGateTest(unittest.TestCase):
    def setUp(self):
        self.pr = {
            "number": 42, "merged_at": "2026-05-01", "merge_commit_sha": "merged",
            "base": {"ref": "main", "repo": {"full_name": "owner/repo"}},
            "head": {"ref": "docs", "sha": "topic"},
        }
        self.run = {
            "id": 107, "run_number": 7, "run_attempt": 2, "event": "pull_request",
            "head_branch": "docs", "head_sha": "topic", "pull_requests": [{"number": 42}],
            "status": "completed", "conclusion": "success",
        }
        self.job = {
            "name": "GoldenHoop PR gate", "head_sha": "topic",
            "status": "completed", "conclusion": "success", "steps": [],
        }
        self.pulls, self.runs, self.jobs = [self.pr], [self.run], [self.job]

    def check(self):
        # Use multiple pages and pin all requests, including workflow and attempt.
        results = {
            "commits/merged/pulls": [[], self.pulls],
            "actions/workflows/ci.yml/runs?event=pull_request&head_sha=topic": [
                {"workflow_runs": []}, {"workflow_runs": self.runs},
            ],
            "actions/runs/107/attempts/2/jobs": [{"jobs": []}, {"jobs": self.jobs}],
        }
        return verify("owner/repo", "merged", lambda path: results[path.removeprefix("repos/owner/repo/")])

    def test_successful_gate_for_merged_pr(self):
        self.assertIn("PR #42", self.check())

    def test_gate_on_second_page_of_a_large_attempt(self):
        jobs = [{"id": i, "name": f"check-{i}"} for i in range(1, 85)]
        jobs.append(dict(self.job, id=85))
        results = [
            [[self.pr]],
            [{"workflow_runs": self.runs}],
            [{"total_count": 85, "jobs": jobs[:50]}, {"total_count": 85, "jobs": jobs[50:]}],
        ]
        with patch("verify_pages_gate.subprocess.check_output", side_effect=map(json.dumps, results)) as command:
            self.assertIn("PR #42", verify("owner/repo", "merged"))
        self.assertEqual(command.call_args.args[0], [
            "gh", "api", "--paginate", "--slurp",
            "repos/owner/repo/actions/runs/107/attempts/2/jobs?per_page=50",
        ])
        self.assertIn("&per_page=100", command.call_args_list[1].args[0][-1])

    def test_partial_or_overlapping_attempt_cannot_authorize_pages(self):
        first = {"total_count": 2, "jobs": [dict(self.job, id=1)]}
        for response in (
            [], [first], [first, first],
            [first, {"total_count": 3, "jobs": [{"id": 2}]}],
            [first, {"total_count": 2, "jobs": [{}]}],
        ):
            with self.subTest(response=response), patch(
                "verify_pages_gate.subprocess.check_output", return_value=json.dumps(response)
            ), self.assertRaises(GateError):
                pages("repos/owner/repo/actions/runs/107/attempts/2/jobs")

    def test_direct_push_or_wrong_merge(self):
        self.pulls = []
        with self.assertRaises(GateError):
            self.check()
        self.pulls = [self.pr]
        for target, key, value in (
            (self.pr, "merged_at", None), (self.pr, "merge_commit_sha", "earlier"),
            (self.pr["base"], "ref", "staging"), (self.pr["base"]["repo"], "full_name", "fork/repo"),
        ):
            with self.subTest(key=key), patch.dict(target, {key: value}), self.assertRaises(GateError):
                self.check()

    def test_unrelated_head_event_branch_or_pr(self):
        for key, value in (
            ("head_sha", "older"), ("event", "push"), ("head_branch", "other"),
            ("pull_requests", [{"number": 7}]),
        ):
            with self.subTest(key=key), patch.dict(self.run, {key: value}), self.assertRaises(GateError):
                self.check()

    def test_older_success_does_not_mask_newer_failure_or_pending_run(self):
        self.runs.append(dict(self.run, id=100, run_number=1))
        with patch.dict(self.run, conclusion="failure"), self.assertRaises(GateError):
            self.check()
        with patch.dict(self.run, status="in_progress", conclusion=None), self.assertRaises(Pending):
            self.check()

    def test_gate_must_have_completed_successfully_on_this_head(self):
        for key, value in (
            ("head_sha", "older"), ("name", "different"), ("status", "in_progress"),
            ("conclusion", "skipped"), ("conclusion", "cancelled"), ("conclusion", "failure"),
        ):
            with self.subTest(key=key), patch.dict(self.job, {key: value}), self.assertRaises(GateError):
                self.check()

    def test_deleted_branch_uses_gate_step_bound_to_pr_number(self):
        self.run["pull_requests"] = []
        step = {"name": "Require every applicable check for PR #42", "conclusion": "success"}
        self.job["steps"] = [step]
        self.assertIn("PR #42", self.check())
        for change in ({"name": "Require every applicable check for PR #7"}, {"conclusion": "skipped"}):
            with patch.dict(step, change), self.assertRaises(GateError):
                self.check()
        self.job["steps"] = []
        with self.assertRaises(GateError):
            self.check()


if __name__ == "__main__":
    unittest.main()
