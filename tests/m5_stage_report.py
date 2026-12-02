"""Verify exactly one M5 workflow run and its source-bound runtime evidence."""
import argparse
import json
import os
from pathlib import Path, PurePosixPath
import subprocess

from m4_stage_report import GIT_SHA, JOBS as M4_JOBS, REPORTS as M4_REPORTS
from m4_stage_report import SHA256, file_sha, git_hashes, require, source_path


JOBS = {"m4_evidence", "gvisor", "kata", "firecracker_node", "firecracker_public"}
RECEIPTS = {
    "gvisor-lifecycle": ("kubernetes-gvisor-lifecycle", "gvisor-lifecycle.json", "kubernetes_gvisor_stage.py"),
    "gvisor-volumes": ("kubernetes-gvisor-volumes", "gvisor-volumes.json", "kubernetes_stage_csi.py"),
    "kata": ("kubernetes-kata-public", "kubernetes-kata-native.json", "kubernetes_kata_contract.py"),
    "firecracker-node": ("kubernetes-firecracker-native", "kubernetes-firecracker-native.json",
                         "kubernetes_firecracker_node_contract.py"),
    "firecracker-public": ("kubernetes-firecracker-public", "kubernetes-firecracker-native.json",
                           "kubernetes_firecracker_gateway.py"),
}


def true_fields(value, *fields):
    require(isinstance(value, dict), "missing evidence section")
    absent = [field for field in fields if value.get(field) is not True]
    require(not absent, "unconfirmed: " + ", ".join(absent))


def loaded(receipts, artifact, name):
    path = receipts / artifact / name
    require(not path.is_symlink() and not path.parent.is_symlink() and path.is_file(),
            "required report missing or not a regular file")
    require(path.stat().st_size <= 16 * 1024**2, "report exceeds the size limit")
    raw = path.read_bytes()
    return json.loads(raw), file_sha(raw)


def source_inputs(report, fixture, checkout):
    paths = report.get("source_files_sha256")
    require(isinstance(paths, dict) and bool(paths), "source fingerprints missing")
    normalized = {}
    for name, digest in paths.items():
        path = source_path(name, checkout)
        require(path not in normalized and isinstance(digest, str) and SHA256.fullmatch(digest),
                "source fingerprint is duplicate or malformed")
        normalized[path] = digest
    required = {"Cargo.toml", "Cargo.lock", f"tests/{fixture}", "crates/kubernetes/Cargo.toml"}
    require(required <= normalized.keys(), "report omits required source fingerprints")
    return normalized


def verify_gvisor(name, report):
    require(report["suite"] == f"kubernetes-{name}", "wrong gVisor suite")
    require(report["cleanup"] == "complete", "gVisor fixture cleanup incomplete")
    true_fields(report, "owned_workloads_absent_before_cluster_removal", "owned_cluster_absent",
                "owned_volumes_absent", "owned_network_absent", "temporary_directory_absent")
    public = report["public"]
    true_fields(public, "backend_fixtures_absent")
    if name == "gvisor-volumes":
        true_fields(report["csi_driver"], "node_registration", "honor_pv_reclaim_policy")
        true_fields(public["csi"], "capability_after_collected_probe", "snapshot_not_advertised",
                    "conflicting_mount_refused", "worker_restart_preserved_original_backing",
                    "data_retained_in_read_only_pod", "write_refused_by_public_api_and_guest",
                    "volume_delete_waited_for_original_holder", "original_csi_backing_reclaimed")
        return
    require(public["runtime"] == "kubernetes-gvisor" and public["metadata_backend"] == "postgres",
            "gVisor public runtime or metadata backend differs")
    true_fields(public, "postgres_session_loss", "worker_restart_kept_original_and_no_command_replay",
                "event_resume_matches_original_history", "public_delete_collected_original",
                "ttl_collected_original", "s3_artifact_recovered_and_collected")
    true_fields(public["batch"], "duplicate_create_returned_original_members",
                "worker_restart_preserved_observed_kubernetes_allocations", "workspaces_distinct",
                "individual_delete_preserved_siblings", "all_original_pods_and_allocations_collected",
                "actual_rust_cli_create_get_list_and_terminate")
    true_fields(public["warm_pool"], "worker_restart_reused_original_reservation",
                "one_concurrent_claim_for_one_ready_slot", "new_claim_pod_and_workspace_distinct",
                "retirement_collected_only_unclaimed_standby", "all_original_pods_and_allocations_collected",
                "actual_rust_cli_exercised")


def verify_kata(report):
    true_fields(report, "originalPodVmCriAndStateCollected", "originalCniAndIpamCollected",
                "runcBehindIdenticalHandlerRefused", "originalDevShmRestored")
    true_fields(report["networkBoundary"], "qemuNetdevAbsent", "guestToRoutedPeerBlocked",
                "routedPeerToGuestBlocked", "guestLoopbackConnected")
    gateway = report["publicGateway"]
    require(gateway["profile"] == "kubernetes-kata", "wrong public Kata profile")
    true_fields(gateway, "postgresControlAndJournal", "workerLostSession", "sameVmAfterTakeover",
                "executionNotReplayed", "apiReplayPreserved", "originalCollected", "ttlVmCollected",
                "sqliteFallbackAbsent", "ownedBackendsAbsent")
    require(gateway["artifactBytesRecoveredAndCollected"] == 32768, "Kata artifact evidence differs")
    true_fields(report["fixtureCleanup"], "nodeAbsent", "networkAbsent", "nodeVolumesAbsent",
                "fixtureDirectoryAbsent")


def verify_firecracker(name, report, revision):
    require(report["cleanup"] == "complete", "Firecracker fixture cleanup incomplete")
    true_fields(report, "guest_started", "fixture_absent", "export_container_absent")
    true_fields(report["probe"], "vmm_reaped")
    node = report["kubernetes_node_worker"]
    require(node["result"] == "passed" and node["cleanup"] == "complete" and node["sourceCommit"] == revision,
            "Firecracker node observation or its commit differs")
    true_fields(node, "native_manager_collected", "postgresAbsent", "nodeContainersAbsent",
                "nodeVolumesAbsent", "networkAbsent")
    if name == "firecracker-public":
        true_fields(node, "artifactBackendAbsent")
        gateway = node["gateway"]
        require(gateway["profile"] == "kubernetes-firecracker", "wrong public Firecracker profile")
        true_fields(gateway, "postgresControlAndJournal", "workerLostSession", "sameVmAfterTakeover",
                    "executionNotReplayed", "apiReplayPreserved", "guestNetworkInterfacesRestricted",
                    "originalCollected", "originalReservationCriCollected", "ttlVmCollected",
                    "sqliteFallbackAbsent")
        require(gateway["artifactBytesRecoveredAndCollected"] == 32768, "Firecracker artifact evidence differs")
        return
    true_fields(node["postgresJournal"], "oneCommittedGrant", "bindAndStopSerialized",
                "unopenedFenced", "prepareAndUnopenedFenceSerialized")
    true_fields(node["node"], "originalReservationAfterLostReply", "unrecordedStartReplyRecovered",
                "inFlightExecutionRecovered", "commandRanOnce", "wrongNodeRefused", "wrongNodeCertificateRefused",
                "unregisteredControllerRefused", "replacementReservationUntouched",
                "reservationHeldUntilNativeReceipt", "receiptRecoveredWithNodeOffline", "originalCollected",
                "ttlCollected")


def verify(repo, revision, receipts, jobs, download, run_id, attempt):
    require(GIT_SHA.fullmatch(revision), "invalid source revision")
    actual = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=repo, text=True, timeout=30).strip()
    require(actual == revision, "verifier checkout differs from stage revision")
    checkout = PurePosixPath(repo.as_posix())
    report = {"source_commit": revision, "run_id": run_id, "run_attempt": attempt,
              "result": "failed", "jobs": {}, "reports": {}, "failures": []}
    failed = report["failures"]
    if set(jobs) != JOBS:
        failed.append("required workflow job set differs")
    if download != "success":
        failed.append("same-run artifacts were not downloaded")
    for name in sorted(JOBS):
        verdict = jobs.get(name, {}).get("result", "missing")
        report["jobs"][name] = verdict
        if verdict != "success":
            failed.append(f"{name}: {verdict}")

    try:
        data, digest = loaded(receipts, "runtime-acceptance-report", "runtime-acceptance-report.json")
        require(data["source_commit"] == revision and data["run_id"] == run_id and data["run_attempt"] == attempt,
                "retained report belongs to a different source, run or attempt")
        require(data["result"] == "passed" and not data["failures"] and set(data["required_jobs"]) == M4_JOBS
                and data["expected_reports"] == data["verified_reports"] == sum(map(len, M4_REPORTS.values())),
                "retained release gate did not pass")
        report["reports"]["retained"] = {"sha256": digest, "verified_reports": data["verified_reports"]}
    except (OSError, KeyError, TypeError, ValueError, AttributeError) as error:
        failed.append(f"retained: {error}")

    checks = {}
    for name, (artifact, file, fixture) in RECEIPTS.items():
        try:
            data, digest = loaded(receipts, artifact, file)
            require(data.get("source_commit", data.get("sourceCommit")) == revision and data["result"] == "passed",
                    "runtime report failed or belongs to a different commit")
            if name.startswith("gvisor-"):
                verify_gvisor(name, data)
            elif name == "kata":
                verify_kata(data)
            else:
                verify_firecracker(name, data, revision)
            checks[name] = source_inputs(data, fixture, checkout)
            report["reports"][name] = {"sha256": digest, "verified_source_inputs": 0}
        except (OSError, KeyError, TypeError, ValueError, AttributeError) as error:
            failed.append(f"{name}: {error}")
    actual_hashes = git_hashes(repo, revision, {path for group in checks.values() for path in group})
    for name, paths in checks.items():
        changed = sorted(path for path, digest in paths.items() if actual_hashes.get(path) != digest)
        if changed:
            failed.append(f"{name}: source fingerprint differs for {changed[0]}")
        else:
            report["reports"][name]["verified_source_inputs"] = len(paths)
    if not failed:
        report["result"] = "passed"
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--receipts", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    revision = os.environ["GITHUB_SHA"]
    try:
        result = verify(Path(os.environ["GITHUB_WORKSPACE"]), revision, args.receipts,
                        json.loads(os.environ["M5_JOB_RESULTS"]), os.environ["M5_DOWNLOAD_RESULT"],
                        os.environ["GITHUB_RUN_ID"], os.environ["GITHUB_RUN_ATTEMPT"])
    except (OSError, KeyError, TypeError, ValueError, subprocess.SubprocessError) as error:
        result = {"source_commit": revision, "result": "failed", "failures": [str(error)]}
    with args.output.open("x", encoding="utf-8", newline="\n") as file:
        json.dump(result, file, indent=2, sort_keys=True)
        file.write("\n")
    print(f"M5 stage: {result['result']}")
    for error in result["failures"]:
        print(error)
    return 0 if result["result"] == "passed" else 1


if __name__ == "__main__":
    raise SystemExit(main())
