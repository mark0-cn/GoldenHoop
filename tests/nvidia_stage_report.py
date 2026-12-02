"""Bind live NVIDIA acceptance to the exact tested Kubernetes release archive."""

import argparse
import base64
import gzip
import io
import json
from pathlib import Path
import re
import subprocess
import tempfile
import zlib

from kubernetes_nvidia_public_contract import read_bounded, verify_binding, verify_cuda, uuid
from m4_stage_report import file_sha, git_hashes, require


REPORT = "nvidia-stage-report.json"
SIGNATURE = REPORT + ".sig"
CHECKER = "bin/goldenhoop-kube-nvidia-check"
CONTROL = "bin/goldenhoopd"
OPERATOR = "bin/goldenhoop-kube-operator"
PRINCIPAL = "goldenhoop-nvidia-lab"
NAMESPACE = "goldenhoop-nvidia-stage-v1"
MAX_PACKET = 64_000
MAX_REPORT = 512 * 1024
MAX_SIGNATURE = 4096
# The hardware report comes from a Linux x86-64 child. The verifier can
# also run on Windows, whose signal module does not define SIGKILL.
LINUX_SIGKILL_EXIT = -9
BASE_SOURCE = {"tests/kubernetes_nvidia_public_contract.py", "tests/kubernetes_bundle.py"}
RECOVERY_SOURCE = BASE_SOURCE | {"tests/kubernetes_nvidia_recovery_contract.py"}
RUN_SOURCE = RECOVERY_SOURCE | {"tests/run_nvidia_stage.py", "tests/nvidia_stage_report.py"}


def needs_nvidia(version):
    return "-" not in version and version.split(".", 1)[0] != "0"


def verify_signature(report, signature, trusted_key):
    require(0 < len(report) <= MAX_REPORT and 0 < len(signature) <= MAX_SIGNATURE,
            "NVIDIA evidence exceeds its allowed size")
    require(isinstance(trusted_key, str) and re.fullmatch(r"ssh-ed25519 [A-Za-z0-9+/]{68}", trusted_key),
            "configure one trusted NVIDIA lab Ed25519 public key without a comment")
    encoded = trusted_key.split()[1]
    blob = base64.b64decode(encoded, validate=True)
    require(len(blob) == 51 and blob[:19] == b"\x00\x00\x00\x0bssh-ed25519\x00\x00\x00\x20",
            "invalid NVIDIA lab public key")
    with tempfile.TemporaryDirectory(prefix="gh-nvidia-signature-") as temporary:
        allowed = Path(temporary) / "allowed_signers"
        detached = Path(temporary) / SIGNATURE
        allowed.write_text(f"{PRINCIPAL} {trusted_key}\n", encoding="ascii")
        detached.write_bytes(signature)
        result = subprocess.run(["ssh-keygen", "-Y", "verify", "-f", str(allowed), "-I", PRINCIPAL,
                                 "-n", NAMESPACE, "-s", str(detached)],
                                input=report, capture_output=True, timeout=15)
        require(result.returncode == 0, "NVIDIA report signature did not match the trusted lab key")
    return file_sha(blob)


def pack_evidence(report, signature):
    require(0 < len(report) <= MAX_REPORT and 0 < len(signature) <= MAX_SIGNATURE,
            "NVIDIA evidence exceeds its allowed size")
    packet = json.dumps({"report_gzip": base64.b64encode(gzip.compress(report, mtime=0)).decode("ascii"),
                         "signature": base64.b64encode(signature).decode("ascii")}, separators=(",", ":"))
    require(len(packet) <= MAX_PACKET, "NVIDIA evidence does not fit the release input")
    return packet


def unpack_evidence(packet):
    require(0 < len(packet) <= MAX_PACKET, "missing or oversized NVIDIA evidence packet")
    envelope = json.loads(packet)
    require(isinstance(envelope, dict) and set(envelope) == {"report_gzip", "signature"}, "invalid NVIDIA evidence packet")
    try:
        compressed = base64.b64decode(envelope["report_gzip"], validate=True)
        signature = base64.b64decode(envelope["signature"], validate=True)
        with gzip.GzipFile(fileobj=io.BytesIO(compressed)) as source:
            raw = source.read(MAX_REPORT + 1)
    except (OSError, EOFError, zlib.error) as error:
        raise ValueError("invalid compressed NVIDIA report") from error
    require(0 < len(raw) <= MAX_REPORT and 0 < len(signature) <= MAX_SIGNATURE, "NVIDIA evidence exceeds its allowed size")
    return raw, signature


def process(receipt, digest):
    require(receipt["sha256"] == digest and type(receipt["pid"]) is int and receipt["pid"] > 1
            and type(receipt["start_ticks"]) is int and receipt["start_ticks"] > 0,
            "invalid candidate process identity")


def execution(trial, expected, count, identity):
    record, cuda = trial["execution"], trial["cuda"]
    uuid(record["id"])
    require(record["sandbox_id"] == identity and record["state"] == "succeeded"
            and record["exit_code"] == 0 and record["cleanup"] == "complete" and not record["output_truncated"]
            and record["started_at"] and record["finished_at"],
            "NVIDIA command did not have successful original execution and cleanup")
    require(verify_cuda(cuda, cuda["challenge"], count) == expected, "NVIDIA device set differs from the verified pool")


def private_pool(report):
    require(report["protocol"] == 1 and report["finishedAt"] and report["node"] and report["namespace"]
            and report["runtimeClass"] and re.fullmatch(r"[^\s]+@sha256:[a-f0-9]{64}", report["image"]),
            "unverified NVIDIA pool or image")
    for key in ("installationId", "namespaceUid", "runtimeClassUid"):
        uuid(report[key])
    devices = report["allocated"]["cuda"]["devices"]
    count = len(devices)
    require(1 <= count <= 16, "physical NVIDIA report has no positive CUDA allocation")
    expected = {device["id"] for device in devices}
    distinct = []
    for name, size, expected_set in (("zero", 0, set()), ("allocated", count, expected), ("reallocated", count, expected)):
        trial = report[name]
        observed = {**trial, "gpuCount": size or None}
        original = {**observed, "podTermination": None}
        verify_binding(observed, sandbox=trial["sandboxId"], count=size, installation=report["installationId"],
                       node=report["node"], original=original)
        require(trial["allocation"]["namespaceUid"] == report["namespaceUid"], "private NVIDIA scope changed")
        execution(trial, expected_set, size, "00000000-0000-0000-0000-000000000000")
        distinct.append(trial)
    for field in ("podUid", "containerId", "runtimeId"):
        require(len({trial["native"][field] for trial in distinct}) == 3, f"private NVIDIA trials reused {field}")
    return count, expected


def public_binding(trial, scope, count):
    original = trial["original"]
    args = {"sandbox": original["sandboxId"], "count": count, "installation": scope["installationId"],
            "node": scope["node"]}
    verify_binding(original, **args)
    verify_binding(trial["collected"], original=original, **args)
    require(original["allocation"]["namespaceUid"] == scope["namespaceUid"]
            and original["native"]["certificateSha256"] == scope["allocated"]["native"]["certificateSha256"]
            and trial["delayedCreateKeptOriginal"] is True,
            "public NVIDIA receipt omitted the original namespace, route or delayed replay")
    uuid(trial["createOperation"])
    uuid(trial["terminationOperation"])
    return original


def verify_admission(observed, scope, count, archive):
    receipt = observed["receipt"]
    require(observed["operator_sha256"] == archive.files[OPERATOR]
            and receipt["protocol"] == 1 and receipt["maxDevices"] == count
            and re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+[A-Za-z0-9.+-]*", receipt["kubernetesVersion"])
            and all(receipt[key] == scope[key] for key in (
                "installationId", "namespace", "namespaceUid", "runtimeClass", "runtimeClassUid", "image",
            )),
            "NVIDIA admission did not use the exact candidate operator and verified scope")
    exact = {"original_gpu_pod": "accepted_with_gate", "cpu_only_pod": "accepted_without_devices",
             "pod_above_limit": "admission_denied", "gpu_on_guard": "admission_denied",
             "dry_run_objects_absent": "confirmed"}
    outcomes = dict(receipt["outcomes"])
    limit = outcomes.pop("allocation_above_limit")
    require(limit == "admission_denied" or (count == 16 and limit == "schema_denied"),
            "NVIDIA allocation above the configured limit was not denied")
    changes = ["missing_gpu_binding"] + (["changed_gpu_binding"] if count > 1 else [])
    require(all(outcomes.pop(case) in ("admission_denied", "denied_before_scheduling") for case in changes)
            and outcomes == exact,
            "NVIDIA server admission or original device-binding guards were not confirmed")


def verify_report(raw, *, repo, revision, repository, stage_run_id, stage_run_attempt, archive):
    """Rehash report inputs; the release job also verifies the trusted lab signature."""
    try:
        doc = json.loads(raw)
        require(doc["contract"] == "goldenhoop-nvidia-stage" and doc["result"] == "passed"
                and doc["repository"] == repository and doc["source_commit"] == revision
                and doc["m6_stage_run"] == stage_run_id and doc["m6_stage_attempt"] == stage_run_attempt
                and doc["candidate_archive_sha256"] == archive.sha256
                and doc["checker_sha256"] == archive.files[CHECKER],
                "NVIDIA report differs from the exact source, run attempts or package")
        source = git_hashes(repo, revision, RUN_SOURCE)
        require(doc["source_files_sha256"] == source, "NVIDIA stage sources differ from the tested revision")
        lifecycle, recovery = doc["lifecycle"], doc["recovery"]
        for item, name, files in ((lifecycle, "public-lifecycle", BASE_SOURCE), (recovery, "recovery", RECOVERY_SOURCE)):
            require(item["contract"] == "kubernetes-nvidia-" + name and item["result"] == "passed"
                    and item["source_commit"] == revision and item["candidate_archive_sha256"] == archive.sha256
                    and item["checker_sha256"] == archive.files[CHECKER]
                    and item["source_files_sha256"] == {path: source[path] for path in files},
                    f"NVIDIA {name} receipt is missing or from a different candidate")
        scope, recovered_scope = lifecycle["private"], recovery["private"]
        require(all(scope[key] == recovered_scope[key] for key in (
            "installationId", "namespace", "namespaceUid", "runtimeClass", "runtimeClassUid", "node", "image",
        )) and doc["image"] == scope["image"], "NVIDIA receipts disagree on the tested pool or image")
        count, devices = private_pool(scope)
        require(private_pool(recovered_scope) == (count, devices), "NVIDIA recovery private allocation changed devices")
        verify_admission(doc["admission"], scope, count, archive)

        profile = lifecycle["profile"]
        require((profile["id"], profile["placement"], profile["isolation"], profile["availability"])
                == ("kubernetes-gvisor", "kubernetes", "gvisor", "available")
                and {"commands", "gpu"} <= set(profile["capabilities"])
                and lifecycle["invalid_counts_refused"] == [0, 17] and lifecycle["gpu_denied_by_feature_ceiling"] is True,
                "NVIDIA public profile or refusal evidence is incomplete")
        originals = []
        for name, size, expected in (("zero", 0, set()), ("allocated", count, devices), ("reallocated", count, devices)):
            trial = lifecycle[name]
            original = public_binding(trial, scope, size)
            execution(trial, expected, size, original["sandboxId"])
            originals.append(original)
        require(len({trial["native"]["podUid"] for trial in originals}) == 3
                and len({trial["native"]["runtimeId"] for trial in originals}) == 3,
                "public NVIDIA lifecycle reused a native identity")

        for row in (lifecycle["processes"], recovery["initial"], recovery["recovered"], recovery["after_drain"]):
            require(set(row) == {"api", "worker"} and row["api"]["pid"] != row["worker"]["pid"],
                    "invalid NVIDIA release process pair")
            process(row["api"], archive.files[CONTROL])
            process(row["worker"], archive.files[CONTROL])
        initial, recovered, drained = recovery["initial"], recovery["recovered"], recovery["after_drain"]
        worker_ids = {(row["worker"]["pid"], row["worker"]["start_ticks"]) for row in (initial, recovered, drained)}
        require(initial["api"] == recovered["api"] == drained["api"] == lifecycle["processes"]["api"]
                and len(worker_ids) == 3 and recovery["worker_crash_exit_status"] == LINUX_SIGKILL_EXIT
                and recovery["new_gpu_disabled_on_recovery"] is True,
                "NVIDIA recovery did not observe an original worker exit and distinct successors")
        scheduler = recovery["exhaustion"]["scheduler"]
        require(scheduler["runtimeClass"] == scope["runtimeClass"] and scheduler["gpuRequest"] == 1
                and scheduler["phase"] == "Pending" and scheduler["condition"] == "Unschedulable"
                and scheduler["shortage"] == "nvidia.com/gpu"
                and recovery["exhaustion"]["pod_and_allocation_absent"] is True,
                "NVIDIA linked scheduler shortage or collection is missing")
        for key in ("allocationUid", "podUid"):
            uuid(scheduler[key])
        for key in ("sandbox_id", "create_operation", "termination_operation"):
            uuid(recovery["exhaustion"][key])
        holder = public_binding(recovery["holder"], recovered_scope, count)
        fresh = public_binding(recovery["fresh_after_drain"], recovered_scope, count)
        require(holder["sandboxId"] != fresh["sandboxId"]
                and holder["native"]["podUid"] != fresh["native"]["podUid"]
                and holder["native"]["runtimeId"] != fresh["native"]["runtimeId"]
                and recovery["original_execution"]["id"] != recovery["recovered_execution"]["id"],
                "NVIDIA recovery or reuse replaced the required lifecycle evidence")
        for prefix in ("original", "recovered"):
            execution({"execution": recovery[prefix + "_execution"], "cuda": recovery[prefix + "_cuda"]},
                      devices, count, holder["sandboxId"])
        execution(recovery["fresh_after_drain"], devices, count, fresh["sandboxId"])
        return {"image": scope["image"], "devices": count}
    except (RuntimeError, KeyError, TypeError, AttributeError, IndexError) as error:
        raise ValueError(f"invalid NVIDIA acceptance evidence: {error}") from error


def main():
    parser = argparse.ArgumentParser(description="Pack a signed lab report into release dispatch inputs.")
    parser.add_argument("--report", required=True, type=Path)
    parser.add_argument("--signature", required=True, type=Path)
    parser.add_argument("--version", required=True)
    args = parser.parse_args()
    raw, sig = read_bounded(args.report, MAX_REPORT), read_bounded(args.signature, MAX_SIGNATURE)
    report = json.loads(raw)
    require(report["contract"] == "goldenhoop-nvidia-stage" and report["result"] == "passed"
            and re.fullmatch(r"[1-9][0-9]{0,19}", report["m6_stage_run"]), "invalid NVIDIA report")
    print(json.dumps({"version": args.version, "stage_run": report["m6_stage_run"],
                      "nvidia_evidence": pack_evidence(raw, sig), "validate_only": True}, separators=(",", ":")))


if __name__ == "__main__":
    main()
