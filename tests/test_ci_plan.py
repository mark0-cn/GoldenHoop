"""Exercise routing, required legacy report groups and exact-attempt evidence."""

from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from ci_evidence import case_results, cluster, release, report_jobs, required_batches, runtime, save, verdict_name
from ci_plan import ROOT, pull_request, select
from sync_docs import SOURCES, source_blocks_from_text


class RoutingTest(unittest.TestCase):
    def plan(self, *paths, **revisions):
        software, _, profile, cases = pull_request(paths, **revisions)
        return select(profile, cases, software)

    def test_docs_rust_and_python_do_not_start_unrelated_runners(self):
        self.assertEqual(self.plan("docs/quickstart.zh-CN.md", "docs/site/style.css", "README.md"), [])
        self.assertEqual({row["id"] for row in self.plan("Cargo.lock")}, {"rust-linux", "rust-windows"})
        rows = self.plan("sdk/python/pyproject.toml")
        self.assertEqual([row["id"] for row in rows], ["python"])
        self.assertEqual(rows[0]["params"]["suite"], "python")

    def test_runnable_quickstart_changes_are_compared_at_the_pr_fork(self):
        source = {path: (ROOT / path).read_text(encoding="utf-8") for path in SOURCES}
        blocks = source_blocks_from_text(source)
        rust = "docs/quickstart-rust.md"
        python = "docs/quickstart.md"
        with tempfile.TemporaryDirectory(prefix="goldenhoop-ci-routing-") as scratch:
            repo = Path(scratch)
            (repo / "docs").mkdir()

            def git(*args):
                return subprocess.run(["git", "-c", "user.name=CI", "-c", "user.email=ci@example.invalid",
                                       "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false", *args],
                                      cwd=repo, check=True, capture_output=True, text=True).stdout.strip()

            def commit(files):
                for path in source:
                    if path in files:
                        (repo / path).write_text(files[path], encoding="utf-8", newline="\n")
                    else:
                        (repo / path).unlink(missing_ok=True)
                git("add", "--all")
                git("commit", "-qm", "guide")
                return git("rev-parse", "HEAD")

            # The base branch advances independently while this PR edits prose.
            git("init", "-q")
            fork = commit(source)
            expected = blocks["expected-output"]
            base = commit({**source, rust: source[rust].replace(expected, expected + "Changed on main\n")})
            git("switch", "--detach", fork)
            head = commit({**source, rust: source[rust] + "\nAnother Rust example:\n\n```rust\nfn demo() {}\n```\n"})
            self.assertEqual(self.plan(rust, base=base, head=head, repo=repo), [])

            for path, name, extra in ((rust, "rust-example", "fn demo() {}\n"),
                                      (rust, "expected-output", "Changed output\n"),
                                      (python, "python-install", "echo install\n")):
                with self.subTest(name=name):
                    body = blocks[name]
                    head = commit({**source, path: source[path].replace(body, body + extra, 1)})
                    self.assertEqual([row["id"] for row in self.plan(path, base=fork, head=head, repo=repo)],
                                     ["host-quickstart"])

            unmarked = commit({**source, rust: "# Guide before snippet markers\n"})
            missing = commit({python: source[python]})
            restored = commit(source)
            for left, right in ((fork, unmarked), (unmarked, restored), (fork, missing)):
                self.assertEqual([row["id"] for row in self.plan(rust, base=left, head=right, repo=repo)],
                                 ["host-quickstart"])

    def test_quickstart_check_survives_mixed_changes_and_a_routing_audit(self):
        ids = {row["id"] for row in self.plan("docs/quickstart.md", "sdk/python/pyproject.toml")}
        self.assertEqual(ids, {"host-quickstart", "python"})
        rows = self.plan("docs/quickstart.md", "scripts/ci_plan.py")
        self.assertEqual({row["id"] for row in rows},
                         {row["id"] for row in select("audit")} | {"host-quickstart"})

    def test_wider_network_check_subsumes_focused_cases(self):
        rows = self.plan("crates/credentials/src/lib.rs", "crates/egress/src/lib.rs",
                         "tests/public_network_create_contract.py")
        routes = {row["id"] for row in rows if row["action"] == "runtime"}
        self.assertEqual(routes, {"network-host", "network-runsc", "network-runc"})

    def test_agent_task_fixture_runs_its_own_kvm_case(self):
        rows = self.plan("tests/firecracker_agent_task_contract.py")
        self.assertEqual([row["id"] for row in rows if row["action"] == "firecracker"], ["kvm-agent"])

    def test_install_checks_share_the_package_build(self):
        rows = self.plan("tests/kubernetes_installation_contract.py", "tests/firecracker_installed_upgrade_contract.py")
        self.assertEqual([row["id"] for row in rows if row["batch"] == "package"], ["kubernetes-package"])
        self.assertEqual({row["id"] for row in rows if row["batch"] == "installed"},
                         {"installed-foundation", "installed-gvisor-lifecycle", "installed-gvisor-volumes",
                          "installed-kata", "installed-firecracker", "native-upgrade"})

    def test_ci_migration_audit_runs_all_release_checks_without_a_publish_case(self):
        rows = self.plan(".github/actions/ci-guest/action.yml")
        cases = {row["id"] for row in rows}
        self.assertLessEqual({row["id"] for row in select("release")}, cases)
        self.assertIn("sqlite-upgrade", cases)
        self.assertFalse({"deploy", "publish"} & {row["action"] for row in rows})
        self.assertFalse(any(row["batch"] in {"package", "installed"} for row in select("weekly")))

    def test_audit_resolves_every_required_release_report_group(self):
        rows = select("audit")
        passed = {row["id"]: "success" for row in rows}
        self.assertEqual(report_jobs(rows, passed, "runtime").keys(), runtime.JOBS)
        self.assertEqual(report_jobs(rows, passed, "cluster").keys() | {"m4_evidence"}, cluster.JOBS)
        self.assertEqual(report_jobs(rows, passed, "release").keys() | {"m5_evidence"}, release.JOBS)
        passed["installed-firecracker"] = "failure"
        self.assertEqual(report_jobs(rows, passed, "release")["m6_kubernetes"], {"result": "failure"})

    def test_required_unsupported_or_skipped_group_does_not_pass(self):
        rows = self.plan("tests/firecracker_template_startup_contract.py")
        needs = {name: {"result": result}
                 for name, result in [("checks", "success"), ("guest_assets", "success"),
                                      ("guest", "skipped"), ("package", "skipped"), ("installed", "skipped")]}
        self.assertEqual(required_batches(rows, needs).keys(), {"guest"})


class EvidenceTest(unittest.TestCase):
    def test_missing_cross_attempt_or_failed_case_cannot_fill_a_required_slot(self):
        identity = {"source_commit": "a" * 40, "run_id": "12", "run_attempt": "2"}
        rows = [{"id": case} for case in ("good", "old", "failed", "missing")]
        with tempfile.TemporaryDirectory(prefix="goldenhoop-ci-evidence-") as scratch:
            root = Path(scratch)
            for case, overrides in (("good", {}), ("old", {"run_attempt": "1"}), ("failed", {"result": "failure"})):
                artifact = root / verdict_name("2", case)
                artifact.mkdir()
                save(artifact / "verdict.json", {**identity, "case": case, "result": "success", **overrides})
            self.assertEqual(case_results(rows, root, identity),
                             {"good": "success", "old": "failure", "failed": "failure", "missing": "failure"})


if __name__ == "__main__":
    unittest.main()
