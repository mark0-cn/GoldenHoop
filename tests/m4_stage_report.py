"""Index and verify the M4 acceptance receipts from one GitHub Actions run."""
import argparse
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import subprocess


@dataclass(frozen=True)
class Receipt:
    artifact: str
    file: str
    fixture: str | None = None
    cleanup: str = "complete"
    sections: tuple[str, ...] = ()
    guest: bool = False
    outcome: str = "passed"

    @property
    def label(self):
        return f"{self.artifact}/{self.file}"


def native(artifact, fixture, *, cleanup="complete", sections=(), guest=False, file=None, outcome="passed"):
    return Receipt(artifact, file or artifact + ".json", f"tests/{fixture}.py", cleanup, sections, guest, outcome)


def kvm(artifact, fixture, *sections):
    return native(artifact, fixture, sections=sections, guest=True)


def retained(artifact, *files):
    return tuple(Receipt(artifact, file + ".json") for file in files)


AGENT = ("agent", "api", "context-probe", "contexts-missing", "contexts", "driver",
         "isolated-probe", "kernel", "language-probe", "languages")
NETWORK = ("credential-broker", "dns-recovery", "destination", "effective-policy",
           "egress", "ethernet", "guarded-bootstrap", "guarded-prepared-exit", "ipv6",
           "network-ipv4", "public-network-create", "public-network-policy", "source",
           "worker-network-policy")
REPORTS = {
    "runtime": tuple(receipt for runtime in ("runc", "runsc")
                     for receipt in retained(f"agent-{runtime}", *(f"{case}-{runtime}" for case in AGENT))),
    "network": retained(
        "network-prerequisites", "credential-packet-path", "credential-redirect-readback",
        "dns-set-staging", "native-probe-create-loss", "native-probe-reserve", "native-probe-start-loss",
        "native-probe-table-blocked", "network-prerequisites", "network-provider",
        "quarantine-readback", "policy-readback", "worker-network-recovery",
    ) + tuple(receipt for runtime in ("runc", "runsc")
              for receipt in retained(f"network-ipv4-{runtime}", *(f"{case}-{runtime}" for case in NETWORK)))
      + retained("network-ipv4-runc", "egress-embedded-runc"),
    "artifacts": retained("artifact-s3", "artifact-s3") + retained("api-s3", "api-s3"),
    "kvm_prerequisites": (native("firecracker-prerequisites", "firecracker_prerequisite_contract"),),
    "kvm_core": (
        native("firecracker-continuation", "firecracker_cgroup_contract",
               file="firecracker-cgroup-build.json", cleanup="not_applicable"),
        kvm("firecracker-continuation", "firecracker_continuation_contract",
            "driver", "public", "metadata", "roots", "cgroups", "checkpoint_capture"),
    ),
    "kvm_agent": (kvm("firecracker-agent-tasks", "firecracker_agent_task_contract", "public"),),
    "image_prepare": (
        native("image-prepare-runsc", "image_prepare_contract"),
        native("image-prepare-runsc", "runsc_trace_contract", file="image-prepare-runsc-trace.json",
               outcome="diagnostic"),
    ),
    "image_recovery": (native("image-recovery-runsc", "image_recovery_contract"),),
    "image_boot": (native("image-prepared-guest", "image_prepared_guest_contract"),),
    "image_placement": (
        native("firecracker-image-placement", "firecracker_cgroup_contract",
               file="firecracker-cgroup-build.json", cleanup="not_applicable"),
        kvm("firecracker-image-placement", "firecracker_image_placement_contract",
            "image_placement", "driver", "public", "metadata", "roots", "cgroups"),
    ),
    "memory_restore": (kvm("firecracker-managed-restore", "firecracker_managed_restore_contract", "driver"),),
    "memory_cut": (kvm("firecracker-restore-cut", "firecracker_restore_cut_contract", "driver"),),
    "memory_public": (kvm("firecracker-memory-public", "firecracker_memory_public_contract", "public"),),
    "memory_prepared": (kvm("firecracker-memory-prepared", "firecracker_memory_prepared_contract", "public"),),
    "rootfs_inspection": (
        native("rootfs-inspection-runsc", "rootfs_inspection_contract", file="rootfs-inspection-preflight.json"),
        native("rootfs-inspection-runsc", "rootfs_inspection_contract"),
    ),
    "rootfs_barrier": (kvm("firecracker-rootfs-barrier", "firecracker_rootfs_barrier_contract", "driver"),),
    "rootfs_coldboot": (kvm("firecracker-rootfs-coldboot", "firecracker_rootfs_coldboot_contract", "driver"),),
    "rootfs_public": (kvm("firecracker-rootfs-public", "firecracker_rootfs_public_contract", "public"),),
    "rootfs_prepared": (kvm("firecracker-rootfs-prepared", "firecracker_rootfs_prepared_contract", "public"),),
    "template_catalog": (kvm("firecracker-template-catalog", "firecracker_template_catalog_contract", "public"),),
    "template_pins": (kvm("firecracker-template-pins", "firecracker_template_pins_contract", "public"),),
    "template_allocation": (kvm("firecracker-template-allocation", "firecracker_template_allocation_contract", "public"),),
    "template_startup": (kvm("firecracker-template-startup", "firecracker_template_startup_contract", "public"),),
    "volume_formatter": (native("volume-format-parent-runsc", "volume_format_parent_contract"),),
    "volume_backing": (native("native-volume-runsc", "native_volume_contract"),),
    "volume_aliases": (native("native-volume-prepared-mounts", "native_volume_contract", file="native-volume-runsc.json"),),
    "volume_kvm": (native("firecracker-native-volumes", "firecracker_native_volume_contract"),),
}
JOBS = {"software", *REPORTS}
SHA256 = re.compile(r"[0-9a-f]{64}")
GIT_SHA = re.compile(r"[0-9a-f]{40}")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def file_sha(data):
    return hashlib.sha256(data).hexdigest()


def source_path(name, runner_checkout):
    require(not any(ch in name for ch in "\0\r\n\\") and ".." not in PurePosixPath(name).parts,
            "invalid source path")
    path = PurePosixPath(name)
    if path.is_absolute():
        require(path.is_relative_to(runner_checkout), "source lies outside the runner checkout")
        path = path.relative_to(runner_checkout)
    require(path.parts, "empty source path")
    return path.as_posix()


def git_hashes(repo, revision, paths):
    """Read the actual commit blobs, independently of the checkout's line endings."""
    if not paths:
        return {}
    names = sorted(paths)
    payload = ("\n".join(f"{revision}:{p}" for p in names) + "\n").encode()
    output = subprocess.check_output(["git", "cat-file", "--batch"], cwd=repo, input=payload, timeout=60)
    hashes = {}
    offset = 0
    for path in names:
        end = output.index(b"\n", offset)
        header = output[offset:end].split()
        offset = end + 1
        if header[-1:] == [b"missing"]:
            continue
        require(len(header) == 3 and header[1] == b"blob", "source path is not a Git blob")
        stop = offset + int(header[2])
        require(output[stop:stop + 1] == b"\n", "Git blob boundary differs")
        hashes[path] = file_sha(output[offset:stop])
        offset = stop + 1
    require(offset == len(output), "unexpected Git blob output")
    return hashes


def volume_evidence(report):
    require(report.get("gate_scope") == "full", "volume gate omitted the private KVM suite")
    require(report.get("volume_snapshot_acceptance") == "private_capture_and_cold_restore"
            and report.get("fixture_directory_absent") is True and report.get("public_volume_capability") is True,
            "volume cold restore, public capability or fixture collection is unconfirmed")
    actual = {
        "production_snapshot_copies_exact_original_volume_set_and_releases_same_vm",
        "original_snapshot_import_publishes_the_complete_independent_native_volume_set",
        "fresh_kvm_boot_reads_restored_data_after_original_collection_and_preserves_ro",
        "authenticated_gateway_worker_and_native_probe_observe_real_managed_volume_lifecycle",
    }
    require(actual <= set(report["cases"]), "native snapshot case missing")
    public = report["public_volume_validation"]
    require(public["result"] == "passed" and public["cleanup"] == "complete",
            "public volume operation or collection failed")
    public_cases = {
        "installed_volume_snapshot_probe_proves_independent_read_write_and_exact_collection",
        "real_installed_runtime_capability_requires_original_probe_volume_and_vm_collection",
        "authenticated_rest_volume_creation_is_idempotent_and_observes_owned_backing",
        "rest_volume_snapshot_restore_generates_independent_writable_copy_and_collects_it",
        "rest_volume_snapshot_restore_remains_read_only_after_restart_and_original_collection",
        "rest_mount_conflict_read_only_restart_deferred_delete_and_physical_collection",
        "selected_prepared_image_and_exact_volume_readback_survive_manager_and_worker_restart_after_image_gc",
    }
    require(public_cases <= set(public["cases"]), "public volume snapshot case missing")
    obs = public["observations"]
    contention = obs["volume_metadata_contention"]
    require(contention["error_code"] == "backend_unavailable" and contention["retryable"] is True
            and contention["generation"] == obs["writer"]["owner"]["generation"]
            and contention["state_after"] == "running"
            and contention.get("public_state_during") == "running"
            and contention.get("original_worker_observed_lock") is True,
            "metadata contention did not preserve the original writer and its public state")
    probe, = obs["snapshot_probe_records"]
    require(SHA256.fullmatch(probe["source_unchanged_sha256"]) and probe["checked"] is True
            and "volume_snapshot" in obs["profiles"][0]["capabilities"]
            and obs["original_snapshot_backings_absent"] is True,
            "installed snapshot probe or original backings lack a positive observation")
    for mode, read_only in (("rw", False), ("ro", True)):
        restored = obs[f"{mode}_snapshot_restore"]
        slot, = restored["restored"]["volumes"]
        require(slot["read_only"] is read_only and restored["volume"]["cleanup"] == "complete"
                and restored["snapshot"]["cleanup"] == "complete",
                f"{mode} restored volume or snapshot collection differs")
    require(obs["ro_snapshot_restore"]["cached_probe_reused"] is True, "restarted installation lost its probe")


def receipt_inputs(data, rule, revision, runner_checkout):
    require(data.get("result") == rule.outcome, "contract outcome differs")
    require(data.get("cleanup") == rule.cleanup, "contract cleanup is not confirmed")
    if rule.outcome == "diagnostic":
        require(data.get("trace_root_absent") is True, "diagnostic directory collection is unconfirmed")
    if rule.fixture or "source_commit" in data:
        require(data.get("source_commit") == revision, "report revision differs")
    if rule.guest:
        require(data.get("guest_started") is True and data.get("probe", {}).get("vmm_reaped") is True,
                "no actual jailed guest and VMM collection")
    for name in rule.sections:
        section = data[name]
        require(section.get("result") == "passed" and section.get("cleanup") == "complete" and section.get("cases"),
                f"{name} runtime evidence is incomplete")
    if rule.artifact == "firecracker-native-volumes":
        volume_evidence(data)
    paths = data["source_files_sha256"]
    require(isinstance(paths, dict) and bool(paths), "source fingerprints missing")
    normalized = {}
    for name, digest in paths.items():
        path = source_path(name, runner_checkout)
        require(path not in normalized and isinstance(digest, str) and SHA256.fullmatch(digest),
                "source fingerprint is duplicate or malformed")
        normalized[path] = digest
    if rule.fixture:
        require(rule.fixture in normalized, f"report omits {rule.fixture}")
    return normalized


def verify(repo, revision, runner_checkout, receipts, job_results, download, rules=REPORTS):
    jobs = {"software", *rules}
    result = dict(source_commit=revision, result="failed", required_jobs=sorted(jobs), jobs={},
                  expected_reports=sum(map(len, rules.values())), reports={}, failures=[])
    failures = result["failures"]
    require(GIT_SHA.fullmatch(revision), "invalid source revision")
    checked_out = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=repo, text=True, timeout=30).strip()
    require(checked_out == revision, "verifier checkout does not match the stage revision")

    if set(job_results) != jobs:
        failures.append("required workflow job set differs")
    if download != "success":
        failures.append("same-run artifact download did not complete")
    for job in sorted(jobs):
        status = job_results.get(job, {}).get("result", "missing")
        result["jobs"][job] = status
        if status != "success":
            failures.append(f"{job}: {status}")
    inputs = {}
    for job, reports in rules.items():
        for rule in reports:
            path = receipts / rule.artifact / rule.file
            try:
                require(path.is_file() and not path.is_symlink() and not path.parent.is_symlink(),
                        "required artifact file missing or not regular")
                require(path.stat().st_size <= 16 * 1024**2, "report exceeds the size limit")
                raw = path.read_bytes()
                result["reports"][rule.label] = dict(job=job, sha256=file_sha(raw), result="failed",
                                                     expected_outcome=rule.outcome)
                inputs[rule.label] = receipt_inputs(json.loads(raw), rule, revision, runner_checkout)
            except (OSError, KeyError, TypeError, ValueError, AttributeError) as error:
                failures.append(f"{rule.label}: {str(error)[:200]}")
    computed = git_hashes(repo, revision, {path for group in inputs.values() for path in group})
    for label, expected in inputs.items():
        differences = sorted(p for p, digest in expected.items() if computed.get(p) != digest)
        if differences:
            failures.append(f"{label}: {len(differences)} source fingerprints differ (first: {differences[0]})")
        else:
            result["reports"][label].update(result="passed", verified_source_inputs=len(expected))
    result["verified_reports"] = sum(r["result"] == "passed" for r in result["reports"].values())
    if not failures and result["verified_reports"] == result["expected_reports"]:
        result["result"] = "passed"
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--receipts", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    revision = os.environ["GITHUB_SHA"]
    repo = Path(os.environ["GITHUB_WORKSPACE"])
    try:
        report = verify(repo, revision, PurePosixPath(repo.as_posix()), args.receipts,
                        json.loads(os.environ["M4_JOB_RESULTS"]), os.environ["M4_DOWNLOAD_RESULT"])
    except (OSError, subprocess.SubprocessError, ValueError) as error:
        report = dict(source_commit=revision, result="failed", failures=[str(error)[:200]])
    report.update(run_id=os.environ.get("GITHUB_RUN_ID"), run_attempt=os.environ.get("GITHUB_RUN_ATTEMPT"))
    with args.output.open("x", encoding="utf-8", newline="\n") as file:
        json.dump(report, file, indent=2, sort_keys=True)
        file.write("\n")
    for error in report["failures"]:
        print(error)
    print(f"M4 stage: {report['result']}, verified reports: {report.get('verified_reports', 0)}")
    return 0 if report["result"] == "passed" else 1


if __name__ == "__main__":
    raise SystemExit(main())
