"""Exercise routing, required report groups and evidence ownership across CI attempts."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from ci_evidence import (case_results, cluster, github_json, list_run_pages, read_pages, release,
                         report_jobs, report_owners, required_batches, retry_artifacts, runtime, save, verdict_name)
from ci_plan import BATCHES, ROOT, pull_request, select
from ci_failure_summary import summarize_receipts
from sync_docs import SOURCES, source_blocks_from_text


class RoutingTest(unittest.TestCase):
    def test_failure_summary_does_not_expose_workload_errors(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            save(root / "desktop.json", {"result": "failed", "cleanup": "unknown", "public": {
                "error": "AssertionError: confidential sandbox contents",
                "failure_site": [{"file": "desktop.py", "function": "hibernate"}]}})
            save(root / "seed.json", {"result": "failed", "stage": "verify_inputs", "failure_type": "StreamError"})
            save(root / "interrupted.json", {"stage": "clients", "installations": {"desktop": None}})
            summary = summarize_receipts(sorted(root.iterdir()))
            self.assertIn("interrupted.json` | clients | unknown | unknown", summary)
            self.assertIn("desktop.py / hibernate | AssertionError | unknown", summary)
            self.assertIn("verify_inputs | StreamError", summary)
            self.assertNotIn("confidential", summary)

    def plan(self, *paths, **revisions):
        software, _, profile, cases = pull_request(paths, **revisions)
        return select(profile, cases, software)

    @staticmethod
    def needs(*passed):
        jobs = (*BATCHES, "guest_assets", "maven_seed", "network_build", "gvisor_build")
        return {job: {"result": "success" if job in passed else "skipped"} for job in jobs}

    def test_docs_rust_and_python_do_not_start_unrelated_runners(self):
        self.assertEqual(self.plan("docs/quickstart.zh-CN.md", "docs/site/style.css", "README.md"), [])
        self.assertEqual({row["id"] for row in self.plan("Cargo.lock")}, {"rust-linux", "rust-windows"})
        rows = self.plan("sdk/python/pyproject.toml")
        self.assertEqual([row["id"] for row in rows], ["python"])
        self.assertEqual(rows[0]["params"]["suite"], "python")

    def test_server_distribution_is_exercised_by_host_release(self):
        for path in ("images/server/Dockerfile", "packaging/docker/compose.yaml",
                     "packaging/docker/goldenhoop-docker.sh", "scripts/build_server_image.sh",
                     "scripts/ci_publish_images.sh", "tests/server_image_contract.py", "tests/test_server_launcher.py"):
            with self.subTest(path=path):
                self.assertIn("host-release", {row["id"] for row in self.plan(path)})

    def test_deployed_paths_and_mixed_pr_requirements(self):
        for path in ("crates/guest-init/src/linux.rs", "crates/firecracker/src/machine.rs",
                     "crates/firecracker/src/control.rs", "crates/firecracker/src/machine/bootstrap.rs"):
            selected = {row["id"] for row in self.plan(path)}
            self.assertLessEqual({"kvm-core", "desktop-continuation"}, selected)
        self.assertIn("rootfs-coldboot", {r["id"] for r in self.plan("crates/guest-init/src/main.rs")})
        for path in ("tests/backup_contract.py", "crates/cli/src/backup.rs", "crates/cli/src/backup/database.rs"):
            self.assertIn("storage-recovery", {r["id"] for r in self.plan(path)})
        for path in ("tests/api_contract.py", "crates/cli/src/preview.rs", "crates/agent/src/service/preview.rs"):
            self.assertLessEqual({"agent-runc", "agent-runsc"}, {r["id"] for r in self.plan(path)})
        for change in ("packaging/installer/goldenhoop-install.sh", "scripts/ci_plan.py", ".github/actions/ci-guest/action.yml"):
            paths = ("crates/cli/src/main.rs", change)
            for ordered in (paths, reversed(paths)):
                self.assertIn("host-quickstart", {r["id"] for r in self.plan(*ordered)})

    def test_all_shared_guests_use_one_build_and_packet_checks_are_independent(self):
        cases = {r["id"]: r for r in select("audit")}
        for case in ("kvm-core", "kvm-agent", "memory-restore", "memory-cut", "image-placement",
                     "image-prepare", "image-boot", "rootfs-inspection", "rootfs-barrier", "rootfs-coldboot"):
            self.assertEqual(cases[case]["batch"], "guest")
        for driver in ("runc", "runsc"):
            self.assertEqual(cases[f"network-{driver}"]["params"]["section"], "policy")
            self.assertEqual(cases[f"network-packets-{driver}"]["params"]["section"], "packets")

    @unittest.skipUnless(sys.platform == "linux", "guest assets use the Linux runner shell")
    def test_verified_binaries_survive_a_cargo_target_cleanup(self):
        # Simulate the cache-miss cleanup performed between guest installation
        # and the isolated cgroup test build. Only the Docker load is stubbed.
        script = r"""
set -euo pipefail
export RUNNER_TEMP="$PWD" CI_GUEST_OWNER=123-1 CI_GUEST_IMAGE=guest CI_INSPECTOR_IMAGE=inspector
export CI_GUEST_DIR="$PWD/gh-ci-guest.12345678" GITHUB_SHA=fixture
mkdir "$CI_GUEST_DIR"
programs=(goldenhoop goldenhoopd goldenhoop-firecracker goldenhoop-images)
(
  cd "$CI_GUEST_DIR"
  printf 'fixture\n' > SOURCE_REVISION
  printf '123-1\n' > BUILD_OWNER
  for binary in "${programs[@]}"; do printf '#!/bin/sh\nexit 0\n' > "$binary"; done
  sha256sum SOURCE_REVISION BUILD_OWNER "${programs[@]}" > SHA256SUMS
)
docker() {
  case "$2" in
    load) cat >/dev/null ;;
    inspect)
      if [[ $5 == guest ]]; then echo '123-1 m4-guest'; else echo '123-1 m4-image-builder-fixture'; fi ;;
    *) exit 2 ;;
  esac
}
zstd() { printf 'fixture'; }
export -f docker zstd
bash "$1" install
if [[ -d target ]]; then mv target cold-target; fi
for binary in "${programs[@]}"; do "$CI_GUEST_DIR/$binary"; done
"""
        with tempfile.TemporaryDirectory() as directory:
            subprocess.run(["bash", "-c", script, "test", ROOT / "scripts/ci_guest_assets.sh"],
                           cwd=directory, check=True, timeout=15)

    def test_scheduler_ignores_failed_samples_and_handles_queue_time(self):
        from ci_timing import observations, estimates
        run = {"id": 10, "created_at": "2026-01-01T01:00:00Z", "updated_at": "2026-01-01T01:02:00Z"}
        job = {"name": "tests / kvm-core", "created_at": run["created_at"], "started_at": "2026-01-01T01:00:45Z",
               "completed_at": run["updated_at"], "conclusion": "success"}
        sample = observations(run, [job, {**job, "conclusion": "failure"}, {**job, "conclusion": "skipped"}])
        self.assertEqual((sample["runner"], sample["wall"], sample["max_wait"], sample["failures"]), (150, 120, 45, 1))
        self.assertEqual(estimates([sample]), {"kvm-core": 75})

    def test_undispatched_new_test_is_rejected(self):
        from check import ISOLATED_TESTS, PYTHON_TESTS, verify_test_registry
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            (root / "tests").mkdir()
            for name in (*PYTHON_TESTS, *ISOLATED_TESTS):
                (root / "tests" / f"{name}.py").touch()
            verify_test_registry(root)
            (root / "tests/test_forgotten.py").touch()
            with self.assertRaisesRegex(ValueError, "test_forgotten"):
                verify_test_registry(root)

    def test_desktop_requires_its_own_guest_only_on_affected_paths(self):
        for path in ("tests/firecracker_desktop_contract.py", "images/microvm/desktop/desktop.py",
                     "crates/control/src/worker/desktop.rs", "tests/firecracker_desktop_clients.py",
                     "scripts/install_desktop_viewer.py", "crates/client/src/desktop.rs",
                     "images/agent/Dockerfile", "tests/firecracker_public_contract.py"):
            with self.subTest(path=path):
                self.assertIn("desktop-continuation", {row["id"] for row in self.plan(path)})
        for path in ("tests/firecracker_memory_public_contract.py", "docs/choose-runtime.md"):
            self.assertNotIn("desktop-continuation", {row["id"] for row in self.plan(path)})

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

    def test_menu_routes_do_not_suppress_packaging_or_release_coverage(self):
        menu = "packaging/installer/management.sh"
        self.assertEqual({row["id"] for row in self.plan(menu)}, {"python"})
        self.assertEqual(pull_request([menu, "packaging/installer/cluster_bootstrap.py"])[2], "audit")
        self.assertEqual({row["os"] for row in select("release")
                          if row["id"] in ("host-release", "kubernetes-package")}, {"ubuntu-22.04"})

    def test_wider_network_check_subsumes_focused_cases(self):
        rows = self.plan("crates/credentials/src/lib.rs", "crates/egress/src/lib.rs",
                         "tests/public_network_create_contract.py")
        routes = {row["id"] for row in rows if row["action"] == "runtime"}
        self.assertEqual(routes, {"network-host", "network-runsc", "network-runc",
                                  "network-packets-runc", "network-packets-runsc"})

    def test_agent_task_fixture_runs_its_own_kvm_case(self):
        rows = self.plan("tests/firecracker_agent_task_contract.py")
        self.assertEqual([row["id"] for row in rows if row["action"] == "firecracker"], ["kvm-agent"])

    def test_install_checks_share_the_package_build(self):
        rows = self.plan("tests/kubernetes_installation_contract.py", "tests/firecracker_installed_upgrade_contract.py")
        self.assertEqual([row["id"] for row in rows if row["batch"] == "package"], ["kubernetes-package"])
        self.assertEqual({row["id"] for row in rows if row["batch"] == "installed"},
                         {"installed-foundation", "installed-kata", "installed-firecracker", "native-upgrade"})
        self.assertEqual({row["id"] for row in rows if row["batch"] == "installed_gvisor"},
                         {"installed-gvisor-lifecycle", "installed-gvisor-volumes"})

    def test_public_upgrade_runs_both_real_routes_without_publishing(self):
        cases = {"public-host-upgrade", "public-kube-upgrade"}
        for path in ("tests/installer_public_host_upgrade.py", "tests/installer_public_kube_upgrade.py"):
            rows = self.plan(path)
            self.assertTrue(cases <= {row["id"] for row in rows})
        for profile in ("release", "weekly"):
            self.assertFalse(cases & {row["id"] for row in select(profile)})

    def test_typescript_changes_use_the_scope_job_and_keep_other_cases(self):
        self.assertEqual(pull_request(["sdk/typescript/src/index.ts"]), ("typescript", False, "pr", set()))
        self.assertEqual(pull_request(["sdk/typescript/package.json","sdk/python/pyproject.toml"])[3], {"python"})
        self.assertIn("desktop-continuation", pull_request(["crates/control/src/api/recorder.js"])[3])

    def test_only_selected_binary_consumers_require_their_producer(self):
        for case, jobs in (
            ("network", {"network", "network_build", "checks"}),
            ("network-creation", {"network", "network_build"}),
            ("network-credentials", {"network", "network_build"}),
            ("kubernetes-gvisor", {"gvisor", "gvisor_build"}),
            ("installed-gvisor", {"installed_gvisor", "gvisor_build", "package"}),
            ("installed-kata", {"installed", "package"}),
        ):
            with self.subTest(case=case):
                rows = select("pr", [case])
                needs = self.needs(*jobs)
                self.assertFalse(required_batches(rows, needs))
                for producer in ("network_build", "gvisor_build"):
                    if producer in jobs:
                        unavailable = {**needs, producer: {"result": "failure"}}
                        self.assertEqual(required_batches(rows, unavailable).keys(), {producer})
        for case in ("network", "network-creation", "network-credentials"):
            pair = {row["options"]["runtime"] for row in select("pr", [case]) if row["batch"] == "network"}
            self.assertEqual(pair, {"runc", "runsc"})

    def test_shared_binary_recipe_changes_trigger_an_audit(self):
        for path in (".github/actions/ci-shared-binaries/action.yml", "scripts/ci_fixture_images.sh",
                     "scripts/ci_shared_binaries.py"):
            with self.subTest(path=path):
                self.assertEqual(pull_request([path])[2], "audit")
                self.assertIn("desktop-continuation", {row["id"] for row in self.plan(path)})
        self.assertIn("desktop-continuation", {row["id"] for row in select("release")})
        for profile in ("audit", "release", "weekly", "pr"):
            row, = (row for row in select(profile, ["desktop-continuation"]) if row["id"] == "desktop-continuation")
            self.assertEqual(row.get("params", {}).get("installer", False), profile in ("audit", "release"))

    def test_only_six_language_consumers_wait_for_maven(self):
        for cases, consumers in [(["agent-kernel"], set()), (["network"], set()),
                                 (["agent"], {"agent-runc", "agent-runsc"}),
                                 (["artifacts"], {"artifacts-api"})]:
            with self.subTest(cases=cases):
                rows = select("pr", cases)
                self.assertEqual({r["id"] for r in rows if r["batch"] == "languages"}, consumers)
        rows = select("audit")
        self.assertEqual({r["id"] for r in rows if r["batch"] == "languages"},
                         {"agent-runc", "agent-runsc", "artifacts-api"})
        needs = self.needs(*BATCHES, "guest_assets", "maven_seed", "network_build", "gvisor_build")
        self.assertFalse(required_batches(rows, needs))
        needs["maven_seed"]["result"] = "failure"
        needs["languages"]["result"] = "skipped"
        self.assertEqual(required_batches(rows, needs).keys(), {"maven_seed", "languages"})

    def test_ci_migration_audit_runs_all_release_checks_without_a_publish_case(self):
        rows = self.plan(".github/actions/ci-guest/action.yml")
        cases = {row["id"] for row in rows}
        self.assertLessEqual({row["id"] for row in select("release")}, cases)
        self.assertIn("sqlite-upgrade", cases)
        self.assertFalse({"deploy", "publish"} & {row["action"] for row in rows})
        self.assertFalse(any(row["batch"] in {"package", "installed", "installed_gvisor"} for row in select("weekly")))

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
        needs = self.needs("checks", "guest_assets")
        self.assertEqual(required_batches(rows, needs).keys(), {"guest"})


class EvidenceTest(unittest.TestCase):
    def test_transient_page_error_does_not_lose_or_repeat_jobs(self):
        def page(*ids):
            body = json.dumps({"total_count": 3, "jobs": [{"id": i} for i in ids]}).encode()
            return subprocess.CompletedProcess([], 0, body, b"")

        unavailable = subprocess.CompletedProcess([], 1, b'{"jobs":', b"gh: Server Error (HTTP 502)")
        with patch("ci_evidence.subprocess.run", side_effect=[page(1, 2), unavailable, page(3)]) as request, \
                patch("ci_evidence.time.sleep"):
            pages = list_run_pages("test/run", "jobs", "filter=all&", 2)
        self.assertEqual([c.args[0][-1] for c in request.call_args_list],
                         ["test/run/jobs?filter=all&per_page=2&page=" + n for n in ("1", "2", "2")])
        with tempfile.TemporaryDirectory() as scratch:
            path = Path(scratch) / "jobs.json"
            save(path, pages)
            self.assertEqual([j["id"] for j in read_pages(path, "jobs")], [1, 2, 3])

    def test_api_read_failures_cannot_become_evidence(self):
        for status, expected in ((502, 3), (403, 1)):
            with self.subTest(status=status), patch("ci_evidence.time.sleep"), \
                    patch("ci_evidence.subprocess.run", return_value=subprocess.CompletedProcess(
                        [], 1, b"{}", f"gh: error (HTTP {status})".encode())) as request:
                with self.assertRaisesRegex(RuntimeError, f"HTTP {status}"):
                    github_json("test/run")
                self.assertEqual(request.call_count, expected)

    def test_verdict_binds_profile_revision_run_and_attempt(self):
        identity = {"source_commit": "a" * 40, "run_id": "12", "run_attempt": "2"}
        variants = {"good": {}, "old": {"run_attempt": "1"}, "failed": {"result": "failure"},
                    "wrong-profile": {"profile": "release"}, "wrong-run": {"run_id": "17"},
                    "wrong-sha": {"source_commit": "f" * 40}, "wrong-case": {"case": "something-else"}}
        rows = [{"id": case} for case in (*variants, "missing")]
        with tempfile.TemporaryDirectory(prefix="goldenhoop-ci-evidence-") as scratch:
            root = Path(scratch)
            for case, overrides in variants.items():
                artifact = root / verdict_name("2", case)
                artifact.mkdir()
                save(artifact / "verdict.json", {**identity, "profile": "audit", "case": case,
                                                "result": "success", **overrides})
            older = root / verdict_name("1", "old")
            older.mkdir()
            save(older / "verdict.json", {**identity, "profile": "audit", "run_attempt": "1",
                                          "case": "old", "result": "success"})
            self.assertEqual(case_results(rows, root, identity, "audit"),
                             {r["id"]: "success" if r["id"] == "good" else "failure" for r in rows})
            self.assertEqual(case_results([{"id": "old"}], root, identity, "audit", {"old": "1"}), {"old": "success"})

    def test_rerun_selects_only_artifacts_from_each_actual_producer(self):
        rows = select("audit")
        ident = {"source_commit": "a" * 40, "run_id": "12", "run_attempt": "2"}
        with self.assertRaisesRegex(ValueError, "allowed only for audit or weekly"):
            retry_artifacts("release", select("release"), ident, Path("."))
        head = "b" * 40  # GitHub's PR head and the code exercised by the checkout differ.

        def at(n, second):
            return f"2026-12-03T00:0{n}:{second:02d}Z"

        attempts = [{"id": 12, "head_sha": head, "run_attempt": n, "run_started_at": at(n, 0)} for n in (1, 2)]
        jobs, artifacts = [], []

        def upload(name, n, second=8):
            # IDs deliberately decrease with each upload; the largest ID is not necessarily newest.
            item = dict(name=name, id=10000 - len(artifacts), created_at=at(n, second), expired=False,
                        workflow_run={"id": 12, "head_sha": head})
            artifacts.append(item)
            return item

        for row in rows:
            case = row["id"]
            job = dict(name=f"Affected checks / {case}", run_id=12, run_attempt=1, head_sha=head, id=len(jobs) + 1,
                       status="completed", conclusion="failure" if case == "agent-runc" else "success",
                       started_at=at(1, 2), completed_at=at(1, 10))
            jobs.append(job)
            if case == "agent-runc":
                rerun = {**job, "id": len(jobs) + 1, "run_attempt": 2, "conclusion": "success",
                         "started_at": at(2, 3), "completed_at": at(2, 15)}
                jobs.append(rerun)
                upload(verdict_name(2, case), 2)
            else:
                jobs.append({**job, "id": len(jobs) + 1, "run_attempt": 2})  # GitHub's retained job
            upload(verdict_name(1, case), 1)
        for name in report_owners("audit", rows):
            upload(name, 1)
        latest_report = upload("agent-runc", 2)

        def index():
            with tempfile.TemporaryDirectory() as work:
                path = Path(work)
                for name, data in [("attempts", attempts), ("jobs", [{"total_count": len(jobs), "jobs": jobs}]),
                                   ("artifacts", [{"total_count": len(artifacts), "artifacts": artifacts}])]:
                    save(path / (name + ".json"), data)
                return retry_artifacts("audit", rows, ident, path)

        source, ids = index()
        self.assertEqual({k: v for k, v in source.items() if v != "1"}, {"agent-runc": "2"})
        self.assertIn(verdict_name(1, "agent-runsc"), ids)
        self.assertNotIn(verdict_name(1, "agent-runc"), ids)
        self.assertEqual(ids["agent-runc"], latest_report["id"])
        # The same audit runs directly on the schedule, without a reusable-workflow prefix.
        for job in jobs:
            job["name"] = job["name"].removeprefix("Affected checks / ")
        self.assertEqual(index(), (source, ids))
        # Even a successful earlier execution with complete uploads cannot rescue a failed rerun.
        original = next(j for j in jobs if j["name"] == rerun["name"] and j["run_attempt"] == 1)
        original["conclusion"], rerun["conclusion"] = "success", "failure"
        with self.assertRaisesRegex(ValueError, r"agent-runc: latest execution \(attempt 2\) was not successful"):
            index()
        original["conclusion"], rerun["conclusion"] = "failure", "success"
        for target, key, value, message in [
            (rerun, "conclusion", "cancelled", "was not successful"),
            (latest_report, "expired", True, "expired"),
            (latest_report, "workflow_run", {"id": 13, "head_sha": head}, "different run"),
            (latest_report, "created_at", at(2, 16), "missing artifacts"),
        ]:
            with self.subTest(key=key, value=value):
                previous, target[key] = target[key], value
                with self.assertRaisesRegex(ValueError, message):
                    index()
                target[key] = previous
        duplicate = upload("agent-runc", 2)
        with self.assertRaisesRegex(ValueError, "duplicate"):
            index()
        artifacts.remove(duplicate)
        artifacts.remove(latest_report)
        with self.assertRaisesRegex(ValueError, "missing artifacts"):
            index()


if __name__ == "__main__":
    unittest.main()
