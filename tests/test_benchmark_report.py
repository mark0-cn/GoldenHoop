"""Reporting, provenance and comparability checks; no sandbox or network access."""

from collections import Counter
import hashlib
import json
import sys
import tempfile
import unittest
from datetime import datetime, timedelta, timezone
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import benchmark_report as br


def write_profile(root, r, roles, errors=None):
    sys.path.insert(0, str(br.TESTS))
    import manual_benchmark_profile as flame
    r["binary_sha256"] = "e"*64
    profile = dict(status="ok" if errors is None else "partial", scenario="burst",
                   source_commit=r["source_commit"], run_id="11", run_attempt="1",
                   binary_sha256=r["binary_sha256"], replay_succeeded=True, profiles={})
    if errors is not None:
        profile["errors"] = errors
    r["profiling"] = profile
    for role in roles:
        name, build_id = role + ".svg", "c" * 40
        title = flame.graph_title(role, "burst", r["source_commit"], 11, 1, build_id)
        data = flame.render(Counter({("main", "run"): 200}), title)
        (root / name).write_bytes(data)
        profile["profiles"][role] = dict(file=name, sha256=hashlib.sha256(data).hexdigest(),
                                          samples=200, build_id=build_id)
    return profile


def report(run=11, attempt=1, ready=200, rate=1.2, ago=0):
    end = datetime.now(timezone.utc) - timedelta(days=ago, seconds=2)
    machine = dict(architecture="x86_64", kernel="6.8", cpu_model="fixture", available_logical_cpus=4,
                   physical_memory_bytes=1 << 34, runner_image="ubuntu24", runner_image_version="v1")
    r = dict(schema_version=1, workload_version=1, suite="manual_sandbox_benchmark", mode="baseline",
             profile="local-gvisor", source_commit="a" * 40, run_id=run, run_attempt=attempt, result="passed",
             ref="refs/heads/main", event="workflow_dispatch", repository="mark0-cn/GoldenHoop",
             cleanup="complete", started_at=(end - timedelta(minutes=20)).isoformat(), finished_at=end.isoformat(),
             machine=machine, versions=dict(docker="27", gvisor="runsc"), measurement=dict(store="sqlite"), groups=[])
    for scenario, load, number, planned in [
            *(("burst", c, n, 40) for c in (1, 2, 4, 8) for n in range(1, 6)),
            *(("steady", t, 1, 300 * t) for t in (1, 2, 4)), ("agent", 1, 1, 50)]:
        sample = dict(result="passed", cleanup="complete")
        if scenario == "agent":
            sample["steps"] = [dict(name=f"step {i}", elapsed_ms=5) for i in range(10)]
        steady = scenario == "steady"
        submitted = planned - 2 if steady else planned
        r["groups"].append(dict(scenario=scenario, round=number, concurrency=4 if steady else load,
                                rate_per_second=load if steady else None, duration_seconds=300 if steady else None,
                                planned=planned, submitted=submitted, not_submitted=planned-submitted,
                                completed_in_window=submitted-1 if steady else None, successes=submitted, failures=0,
                                unconfirmed_collection=0, throughput_per_second=round((submitted-1)/300, 4) if steady else rate,
                                latency_ms={br.READY: dict(p50=50, p95=ready)}, samples=[sample] * submitted))
    return r


class BenchmarkReports(unittest.TestCase):
    def test_ineligible_reports_are_not_publishable(self):
        for change in (dict(mode="quick"), dict(result="failed"), dict(cleanup="unknown"), dict(event="pull_request"),
                       dict(ref="refs/heads/topic"), dict(run_attempt=2), dict(source_commit="b"*40)):
            with self.subTest(change=change), self.assertRaises(ValueError):
                br.validate_published(report() | change, 11, 1, "a"*40)
        r = report()
        br.validate_published(r, 11, 1)
        for change in (lambda g: g.pop(), lambda g: g.append(g[0]), lambda g: g[-3].update(completed_in_window=9999),
                       lambda g: g[-1]["samples"][0]["steps"].pop(),
                       lambda g: g[0]["samples"][0].update(cleanup="unknown")):
            r = report()
            change(r["groups"])
            with self.assertRaises(ValueError):
                br.validate_published(r, 11, 1)

    def test_history_selects_unique_recent_runs(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for run, attempt, age in [(99, 1, 91), (10, 2, 3), *((i, 1, i) for i in range(1, 15))]:
                path = root / f"{run}-{attempt}"
                path.mkdir()
                (path / "report.json").write_text(json.dumps(report(run, attempt, ago=age)))
            history = br.read_history(root)
            selected = {r["run_id"]: r["run_attempt"] for r, _ in history}
            self.assertEqual((len(history), selected[10]), (12, 2))
            self.assertNotIn(99, selected)
            self.assertNotIn(14, selected)

    def test_regression_only_for_comparable_baselines(self):
        previous = [report(i, ready=200) for i in range(3)]
        self.assertEqual(br.regression([report(ready=249), *previous]), "normal")
        self.assertEqual(br.regression([report(ready=250), *previous]), "review")
        self.assertEqual(br.regression([report(rate=.95), *previous]), "review")
        previous[0]["machine"]["cpu_model"] = "another CPU"
        self.assertEqual(br.regression([report(ready=600), *previous]), "insufficient")

    def test_bilingual_pages_and_actions_use_same_source(self):
        r = report(ready=357.8)
        r["machine"]["cpu_model"] = '<script>alert("x")</script>'
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for view in (br.summary(r, root), *(br.dashboard([(r, root)], zh, {}) for zh in (False, True))):
                self.assertIn("357.8", view)
                self.assertIn("runs/11/attempts/1", view)
                self.assertNotIn("<script>", view)
                self.assertIn("&lt;script&gt;", view)
        for zh in (False, True):
            self.assertIn("90", br.dashboard([], zh, {}))

    def test_wrong_graph_revision_never_appears(self):
        r = report()
        r["profiling"] = dict(status="ok", scenario="burst", source_commit="b"*40, run_id="11", run_attempt="1")
        with tempfile.TemporaryDirectory() as tmp:
            self.assertEqual(br.verified_graphs(r, Path(tmp)), {})
            self.assertNotIn("worker.svg", br.dashboard([(r, Path(tmp))], False, {}))

    def test_graphs_require_both_roles_from_measured_binary(self):
        r = report()
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            write_profile(root, r, ("api", "worker"))
            self.assertEqual(set(br.verified_graphs(r, root)), {"api", "worker"})
            r["binary_sha256"] = "0"*64
            self.assertFalse(br.verified_graphs(r, root))
            r["binary_sha256"] = r["profiling"]["binary_sha256"]
            api = (root / "api.svg").read_bytes()
            (root / "worker.svg").write_bytes(api)
            r["profiling"]["profiles"]["worker"]["sha256"] = hashlib.sha256(api).hexdigest()
            self.assertFalse(br.verified_graphs(r, root))

    def test_partial_displays_only_verified_role_and_reason_everywhere(self):
        for success, failed in (("worker", "api"), ("api", "worker")):
            with self.subTest(success=success), tempfile.TemporaryDirectory() as tmp:
                root, r = Path(tmp), report()
                write_profile(root, r, [success], {failed: "too few stacks <30"})
                graphs = br.verified_graphs(r, root)
                self.assertEqual(set(graphs), {success})
                for output in (br.summary(r, root), *(br.dashboard([(r, root)], zh, graphs) for zh in (True, False))):
                    self.assertIn(success + ".svg", output)
                    self.assertNotIn(failed + ".svg", output)
                    self.assertIn("too few stacks &lt;30", output)
                    self.assertIn("200", output)

    def test_partial_requires_complementary_roles_and_trusted_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            root, r = Path(tmp), report()
            profile = write_profile(root, r, ["worker"], {"api": "no symbols"})
            for change in ({"status": "ok"}, {"run_attempt": "2"}, {"source_commit": "c"*40},
                           {"binary_sha256": "0"*64}, {"replay_succeeded": False},
                           {"errors": {}}, {"errors": {"api": ""}},
                           {"errors": {"worker": "wrong role"}}, {"errors": {"api": "failure", "other": "extra"}}):
                r["profiling"] = profile | change
                with self.subTest(change=change):
                    self.assertFalse(br.verified_graphs(r, root))
                    self.assertNotIn("worker.svg", br.summary(r, root))
            r["profiling"] = profile
            (root / "api.svg").write_bytes((root / "worker.svg").read_bytes())
            self.assertFalse(br.verified_graphs(r, root))
            (root / "api.svg").unlink()
            (root / "worker.svg").write_bytes(b"tampered")
            self.assertFalse(br.verified_graphs(r, root))

    def test_unavailable_keeps_legacy_and_role_diagnostics_without_graphs(self):
        r = report()
        prior = "insufficient usable stacks (532 samples, 433 unknown leaves, 0 lost, 5 with GoldenHoop symbols)"
        r["profiling"] = {"status": "unavailable", "reason": prior}
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.assertIn(prior, br.summary(r, root))
            r["profiling"] = {"status": "unavailable", "errors": {"api": "no samples", "worker": "too much loss"}}
            for out in (br.summary(r, root), br.dashboard([(r, root)], True, {})):
                self.assertIn("no samples", out)
                self.assertIn("too much loss", out)
                self.assertNotIn(".svg", out)


if __name__ == "__main__":
    unittest.main()
