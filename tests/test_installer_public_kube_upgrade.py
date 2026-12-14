"""Candidate plan preparation must keep application writers stopped."""

from contextlib import ExitStack
import json
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch


@unittest.skipUnless(sys.platform.startswith("linux"), "the installed service fixture needs Linux imports")
class CandidatePlanTest(unittest.TestCase):
    def setUp(self):
        import installer_public_kube_upgrade as harness

        resources = self.enterContext(ExitStack())
        root = Path(resources.enter_context(tempfile.TemporaryDirectory(prefix="gh-node-reader-plan-")))
        state = root / "state"
        state.mkdir()
        for name in ("worker.json", "scope.json"):
            (state / name).write_text("{}", encoding="utf-8")

        upgrade = harness.VersionSwitch.__new__(harness.VersionSwitch)
        upgrade.roles = {"node": ("node.service", "goldenhoop-kube-node-route"),
                         "operator": ("operator.service", "goldenhoop-kube-operator"),
                         "service": ("api-worker.service", "goldenhoop-cluster.py")}
        upgrade.bundle = root / "candidate"
        upgrade.old = root / "published"
        upgrade.state = state
        upgrade.candidate = False
        upgrade.report = {}
        upgrade.last_processes = [{"pid": 995, "start_ticks": 4}]
        unit = root / "node.service"
        unit.write_text("original unit", encoding="utf-8")
        upgrade.original = {unit.name: unit.read_bytes()}
        upgrade.inodes = {unit.name: unit.stat().st_ino}
        self.upgrade = upgrade
        self.node_active = False
        self.events = []

        def systemctl(tool, verb, unit_name, *, timeout):
            self.assertEqual((tool, unit_name), ("systemctl", unit.name))
            self.assertIn(verb, ("start", "stop"))
            self.node_active = verb == "start"
            self.events.append(verb)

        def status(name, field):
            active = self.node_active and name == "node.service"
            return ("432" if active else "0") if field == "MainPID" else ("active" if active else "inactive")

        def boot_fingerprint(pid, expected):
            self.assertTrue(self.node_active)
            self.assertEqual(pid, 432)
            self.assertEqual(expected, upgrade.old / "goldenhoop-kube-node-route")
            return {"pid": 432, "start_ticks": 8, "sha256": "ab" * 32}

        def route(_rules, _worker, _scope):
            self.assertTrue(self.node_active)
            self.events.append("mTLS")
            return 1

        for field, replacement in (("SYSTEM_UNITS", root), ("run", systemctl), ("state_of", status),
                                   ("pid_file", boot_fingerprint),
                                   ("process_start", lambda pid: 8 if self.node_active and pid == 432 else None)):
            resources.enter_context(patch.object(harness, field, replacement))
        resources.enter_context(patch.object(harness.fixture, "rules", object(), create=True))
        resources.enter_context(patch.object(harness.fixture, "services", SimpleNamespace(node_routes=route), create=True))
        resources.enter_context(patch.object(harness.fixture, "install_type"))

    def test_planner_runs_only_with_original_node_available(self):
        def plan():
            self.assertTrue(self.node_active)
            self.events.append("plan")

        with patch.object(self.upgrade, "stage_plan", side_effect=plan):
            self.upgrade.stage()
        self.assertEqual(self.events, ["start", "mTLS", "plan", "stop"])
        self.assertFalse(self.node_active)
        self.assertTrue(self.upgrade.report["candidate_plan_node_reader"]["writers_remained_stopped"])

    def test_failed_plan_still_stops_probe_and_emits_no_success(self):
        with patch.object(self.upgrade, "stage_plan", side_effect=ValueError("candidate scope differs")):
            with self.assertRaisesRegex(ValueError, "candidate scope differs"):
                self.upgrade.stage()
        self.assertEqual(self.events, ["start", "mTLS", "stop"])
        self.assertFalse(self.node_active)
        self.assertNotIn("candidate_plan_node_reader", self.upgrade.report)


if __name__ == "__main__":
    unittest.main()
