"""Exercise release-gate failure boundaries without requiring a test cluster."""
from copy import deepcopy
import json
from pathlib import Path
import tempfile
import unittest
import subprocess

from m5_stage_report import JOBS, file_sha, verify, verify_firecracker


MILESTONE_RECEIPTS = Path(__file__).resolve().parent / "fixtures" / "milestone-receipts"


class StageEvidence(unittest.TestCase):
    def test_native_receipt_rejects_missing_hold_even_when_job_passed(self):
        exact = MILESTONE_RECEIPTS / "m5-kubernetes-firecracker-46600573182.json"
        data = json.loads(exact.read_bytes())
        revision = data["source_commit"]
        verify_firecracker("firecracker-node", data, revision)
        mutated = deepcopy(data)
        mutated["kubernetes_node_worker"]["node"]["reservationHeldUntilNativeReceipt"] = False
        with self.assertRaisesRegex(ValueError, "reservationHeldUntilNativeReceipt"):
            verify_firecracker("firecracker-node", mutated, revision)

    def test_same_commit_gate_rejects_old_source_and_report_even_with_green_jobs(self):
        with tempfile.TemporaryDirectory(prefix="gh-m5-report-test-") as directory:
            root = Path(directory).resolve()
            repo = root / "checkout"
            repo.mkdir()

            def git(*args):
                return subprocess.check_output(["git", *args], cwd=repo, text=True, timeout=10).strip()

            git("init", "-q")
            inputs = {
                "Cargo.toml": b"current workspace\n",
                "Cargo.lock": b"current lockfile\n",
                "crates/kubernetes/Cargo.toml": b"current runtime\n",
                "tests/kubernetes_stage_csi.py": b"current fixture\n",
            }
            for name, body in inputs.items():
                path = repo / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(body)
            git("-c", "core.autocrlf=false", "add", ".")
            git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "commit", "-qm", "Current source")
            revision = git("rev-parse", "HEAD")
            receipts = root / "receipts"

            def save(artifact, name, value):
                path = receipts / artifact / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(json.dumps(value), encoding="utf-8")

            # A current job can finish green even if the evidence was produced
            # by a stale helper binary, or this run downloaded the old report.
            save("runtime-acceptance-report", "runtime-acceptance-report.json", {
                "source_commit": revision, "run_id": "30", "run_attempt": "1", "result": "passed",
            })
            fake = {
                "source_commit": revision, "suite": "kubernetes-gvisor-volumes", "result": "passed",
                "cleanup": "complete",
                "owned_workloads_absent_before_cluster_removal": True, "owned_cluster_absent": True,
                "owned_volumes_absent": True, "owned_network_absent": True, "temporary_directory_absent": True,
                "source_files_sha256": {name: file_sha(body) for name, body in inputs.items()},
                "csi_driver": {"node_registration": True, "honor_pv_reclaim_policy": True},
                "public": {"backend_fixtures_absent": True, "csi": {
                    "capability_after_collected_probe": True, "snapshot_not_advertised": True,
                    "conflicting_mount_refused": True, "worker_restart_preserved_original_backing": True,
                    "data_retained_in_read_only_pod": True, "write_refused_by_public_api_and_guest": True,
                    "volume_delete_waited_for_original_holder": True, "original_csi_backing_reclaimed": True,
                }},
            }
            fake["source_files_sha256"]["tests/kubernetes_stage_csi.py"] = file_sha(b"old fixture\n")
            save("kubernetes-gvisor-volumes", "gvisor-volumes.json", fake)
            jobs = {name: {"result": "success"} for name in JOBS}
            report = verify(repo, revision, receipts, jobs, "success", "30", "2")
            self.assertEqual(report["result"], "failed")
            self.assertIn("retained: retained report belongs to a different source, run or attempt", report["failures"])
            self.assertIn("gvisor-volumes: source fingerprint differs for tests/kubernetes_stage_csi.py",
                          report["failures"])
            self.assertIn("firecracker-public: required report missing or not a regular file", report["failures"])


if __name__ == "__main__":
    unittest.main()
