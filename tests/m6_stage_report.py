"""Verify same-run acceptance reports and the exact release archives."""
import argparse
from dataclasses import dataclass
import hashlib
import json
import math
import os
from pathlib import Path, PurePosixPath
import re
import subprocess
import tarfile
import tomllib

from kubernetes_stage_csi import CSI_IMAGES
from m4_stage_report import GIT_SHA, SHA256, REPORTS as M4_REPORTS, file_sha, git_hashes, require, source_path
from m5_stage_report import JOBS as M5_JOBS, RECEIPTS as M5_RECEIPTS
from m5_stage_report import loaded, true_fields, verify_firecracker, verify_gvisor, verify_kata


HOST = "goldenhoop-host-linux-amd64"
KUBE = "goldenhoop-kubernetes-linux-amd64"
HOST_BASELINE = "40cf9eb7b18b48330749566cff857c152911ba46"
NATIVE_BASELINE = "bb9f10039c11e5a16acd9dc469c9df91e2ec3622"
JOBS = {"m5_evidence", "m6_package", "m6_host", "m6_kubernetes", "m6_namespace",
        "m6_native_install", "m6_native_upgrade"}
REPORTS = {
    "retained": ("cluster-acceptance-report", "cluster-acceptance-report.json", ()),
    "host-install": ("single-host-install", "single-host-install.json", ("tests/single_host_install_contract.py",)),
    "host-benchmark": ("single-host-benchmark", "single-host-benchmark.json",
                       ("tests/single_host_benchmark_contract.py",)),
    "host-upgrade": ("single-host-version-upgrade", "single-host-version-upgrade.json",
                     ("tests/single_host_version_upgrade_contract.py", "crates/control/src/upgrade.rs")),
    "foundation": ("kubernetes-installation-foundation", "kubernetes-installation-foundation.json",
                   ("tests/kubernetes_installation_contract.py",)),
    "gvisor-lifecycle": ("kubernetes-installed-gvisor-lifecycle", "gvisor-lifecycle.json",
                         ("tests/kubernetes_gvisor_stage.py",)),
    "gvisor-volumes": ("kubernetes-installed-gvisor-volumes", "gvisor-volumes.json",
                       ("tests/kubernetes_gvisor_stage.py", "tests/kubernetes_stage_csi.py")),
    "kata": ("kubernetes-installed-kata", "kubernetes-kata-native.json", ("tests/kubernetes_kata_contract.py",)),
    "firecracker-node": ("kubernetes-installed-firecracker", "kubernetes-firecracker-native.json",
                         ("tests/kubernetes_firecracker_gateway.py", "tests/firecracker_guest_contract.py")),
    "namespace": ("firecracker-install-namespace", "firecracker-install-namespace.json",
                  ("tests/firecracker_install_mount_namespace.py",)),
    "native-install": ("firecracker-installed-native-volumes", "firecracker-native-volumes.json",
                       ("tests/firecracker_native_volume_contract.py", "tests/firecracker_installed_volume_manager.py")),
    "native-upgrade": ("firecracker-installed-supervisor-upgrade", "firecracker-native-volumes.json",
                       ("tests/firecracker_public_volume_contract.py",
                        "crates/firecracker/src/lifecycle/installation/upgrade.rs")),
}
NATIVE_GUEST_ASSETS = ("bin/goldenhoop-agent", "bin/goldenhoop-init", "config/microvm-guest.json")
HOST_FILES = {
    "LICENSE": "LICENSE", "INSTALL.md": "docs/single-host-installation.md",
    "systemd/goldenhoop-api.service": "packaging/systemd/goldenhoop-api.service",
    "systemd/goldenhoop-worker.service": "packaging/systemd/goldenhoop-worker.service",
    "sysusers.d/goldenhoop.conf": "packaging/sysusers.d/goldenhoop.conf",
}
KUBE_INSTALLER_FILES = {
    "bin/goldenhoop-cluster.py": "packaging/installer/cluster.py",
    "bin/goldenhoop-cluster-service.py": "packaging/installer/cluster_service.py",
}
KUBE_FILES = {
    **KUBE_INSTALLER_FILES,
    "LICENSE": "LICENSE", "config/agent.dockerfile": "images/agent/Dockerfile",
    "config/microvm-guest.json": "images/microvm/guest.json",
    "config/firecracker-instance.service": "packaging/systemd/goldenhoop-firecracker@.service",
    "sql/allocation-journal-v1.sql": "crates/kubernetes/src/allocation-journal-v1.sql",
    "sql/node-vm-journal-v1.sql": "crates/kubernetes/src/node_vm/native/journal-v1.sql",
    "sql/volume-journal-v1.sql": "crates/kubernetes/src/volume/journal-v1.sql",
    "sql/volume-leases-v1.sql": "crates/kubernetes/src/volume/leases-v1.sql",
    **{f"docs/{name}.md": f"docs/{name}.md" for name in ("kubernetes-installation", "kubernetes-reservation",
       "kubernetes-firecracker", "kubernetes-managed-volumes", "kubernetes-gpu", "firecracker-installation")},
}
HOST_BIN = ("goldenhoop", "goldenhoopd")
KUBE_BIN = HOST_BIN + ("goldenhoop-kube-operator", "goldenhoop-kube-node-route", "goldenhoop-kube-node-exec",
                      "goldenhoop-kube-firecracker-node", "goldenhoop-kube-nvidia-check",
                      "goldenhoop-firecracker", "goldenhoop-images",
                      "goldenhoop-agent", "goldenhoop-init", "goldenhoop-kube-guard")


def package_specs(schema):
    # The schema comes from Cargo.toml at the accepted commit, never from an archive or receipt.
    kube = KUBE_FILES if schema >= 4 else {k: v for k, v in KUBE_FILES.items() if k not in KUBE_INSTALLER_FILES}
    return {HOST: (HOST_FILES, HOST_BIN), KUBE: (kube, KUBE_BIN)}


@dataclass(frozen=True)
class Archive:
    filename: str
    sha256: str
    files: dict[str, str]

    def selected(self, directory, names):
        return {name: self.files[f"{directory}/{name}"] for name in names}

    def bind(self, receipt, revision):
        require(receipt["source_revision"] == revision and receipt["archive_sha256"] == self.sha256
                and receipt["verified_files_sha256"] == self.files,
                "runtime did not use the exact release archive")


def disk_sha(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def read_archive(root, name, revision, files, binaries):
    filename = name + ".tar.gz"
    artifact = root / (name + "-candidate")
    path, checksum = artifact / filename, artifact / (filename + ".sha256")
    require(not artifact.is_symlink() and all(p.is_file() and not p.is_symlink() for p in (path, checksum)),
            "candidate package or checksum missing")
    require(0 < path.stat().st_size <= 512 * 1024**2 and 0 < checksum.stat().st_size <= 160,
            "unexpected candidate package size")
    digest = disk_sha(path)
    require(checksum.read_bytes() == f"{digest}  {filename}\n".encode(), "candidate archive checksum differs")
    expected = {"SOURCE_REVISION", "SHA256SUMS", *files, *(f"bin/{name}" for name in binaries)}
    directories = {".", *(PurePosixPath(member).parent.as_posix() for member in expected)}
    seen, member_hashes, metadata = set(), {}, {}
    with tarfile.open(path, "r|gz") as source:
        for member in source:
            member_name = member.name.removeprefix("./")
            require(member_name not in seen, "duplicate candidate archive entry")
            seen.add(member_name)
            if member.isdir():
                require(member_name in directories, "unexpected candidate archive directory")
                continue
            require(member.isfile() and member_name in expected and 0 < member.size <= 512 * 1024**2,
                    "unexpected candidate archive entry")
            require(member.mode & 0o7777 == (0o755 if member_name.startswith("bin/") else 0o644),
                    "unexpected candidate archive permissions")
            with source.extractfile(member) as stream:
                if member_name in ("SOURCE_REVISION", "SHA256SUMS"):
                    require(member.size <= 16 * 1024, "candidate metadata is too large")
                    metadata[member_name] = stream.read()
                    member_hashes[member_name] = file_sha(metadata[member_name])
                else:
                    member_hashes[member_name] = hashlib.file_digest(stream, "sha256").hexdigest()
    require(set(member_hashes) == expected, "candidate file set differs")
    require(metadata["SOURCE_REVISION"] == f"{revision}\n".encode(), "candidate source revision differs")
    listed = {}
    for line in metadata["SHA256SUMS"].decode("ascii").splitlines():
        parts = line.split("  ", 1)
        require(len(parts) == 2 and SHA256.fullmatch(parts[0]) and parts[1] not in listed,
                "malformed or duplicate candidate manifest entry")
        listed[parts[1]] = parts[0]
    del member_hashes["SHA256SUMS"]
    require(listed == member_hashes, "candidate member bytes differ from the manifest")
    return Archive(filename, digest, member_hashes)


def source_inputs(receipt, required, checkout):
    raw = receipt["source_files_sha256"]
    require(isinstance(raw, dict) and 0 < len(raw) <= 4000, "invalid source fingerprint inventory")
    actual = {}
    for name, digest in raw.items():
        key = source_path(name, checkout)
        require(key not in actual and isinstance(digest, str) and SHA256.fullmatch(digest),
                "source fingerprint is duplicate or malformed")
        actual[key] = digest
    require({"Cargo.lock", *required} <= actual.keys(), "required fixture source fingerprints are missing")
    return actual


def verify_retained(receipt, revision, run_id, attempt):
    require((receipt["source_commit"], receipt["run_id"], receipt["run_attempt"]) == (revision, run_id, attempt),
            "retained stage belongs to a different revision, run or attempt")
    require(receipt["result"] == "passed" and not receipt["failures"]
            and receipt["jobs"] == dict.fromkeys(M5_JOBS, "success")
            and set(receipt["reports"]) == {"retained", *M5_RECEIPTS}, "cluster acceptance did not pass")
    require(receipt["reports"]["retained"]["verified_reports"] == sum(map(len, M4_REPORTS.values()))
            and all(SHA256.fullmatch(r["sha256"]) for r in receipt["reports"].values())
            and all(receipt["reports"][name]["verified_source_inputs"] > 0 for name in M5_RECEIPTS),
            "retained source and runtime receipts are incomplete")


def verify_host(key, receipt, archive):
    require(receipt["candidate_files_sha256"] == archive.files, "single-host package bytes differ")
    if key == "host-install":
        true_fields(receipt, "actual_command_succeeded", "disabled_runtime_refused",
                    "file_and_artifact_retained_after_restart", "original_container_and_artifact_collected")
        require(receipt["original_runtime"]["runtime"] == "runsc"
                and receipt["original_runtime"]["image_id"] == receipt["agent_image_id"],
                "original installed gVisor runtime identity differs")
        require(len(set(receipt["api_pids"])) >= 2 and len(set(receipt["worker_pids"])) >= 2,
                "original services were not restarted")
        return
    if key == "host-benchmark":
        verify_benchmark(receipt)
        return
    true_fields(receipt, "delayed_command_refused", "exact_old_create_replayed_without_allocation",
                "new_candidate_sandbox_collected", "old_binary_refused_candidate_database_copy",
                "original_artifact_collected", "original_artifact_same_host_file_after_upgrade",
                "original_configuration_unchanged", "original_sandbox_collected",
                "pre_admission_rollback_restored_original_artifact", "staging_absent")
    old, new = receipt["baseline_binary_sha256"], archive.files["bin/goldenhoopd"]
    require(receipt["baseline_source"] == HOST_BASELINE and SHA256.fullmatch(old) and old != new
            and receipt["original_services"]["binary_sha256"] == receipt["pre_admission_rollback_services"]["binary_sha256"]
            == old and receipt["candidate_services"]["binary_sha256"] == new, "upgrade executable identity differs")
    for phase in ("before_rollback_preflight", "final_preflight"):
        preflight = receipt[phase]
        require(preflight["installation"] == receipt["installation"]
                and preflight["source_sha256"] == preflight["backup_sha256"]
                and preflight["from_schema"] == receipt["original_services"]["schema"]
                < preflight["to_schema"] == receipt["candidate_services"]["schema"]
                and all(preflight["retained_rows"][resource] > 0 for resource in ("sandboxes", "executions", "artifacts")),
                "upgrade preflight does not prove the populated original installation")


def verify_benchmark(receipt):
    require(receipt["profile"] == "local-gvisor" and receipt["suite"] == "installed_host_lifecycle_benchmark"
            and receipt["remaining_original_engine_ids"] == [], "benchmark runtime or collection differs")
    require(all(receipt["machine"][name] for name in ("architecture", "kernel", "distribution", "cpu_model",
                "available_logical_cpus", "physical_memory_bytes"))
            and all(receipt["versions"][name] for name in ("docker", "gvisor", "systemd", "python"))
            and all(receipt["workload"][name] for name in ("cache", "program", "input_bytes", "limits"))
            and receipt["measurement"]["operation_poll_interval_ms"] > 0, "benchmark conditions are incomplete")
    groups = receipt["groups"]
    require([g["name"] for g in groups] == ["warmup", "serial", "concurrent"], "benchmark groups differ")
    seen = set()
    metrics = {"create_ack_ms", "create_operation_ms", "verified_agent_ready_ms",
               "command_complete_ms", "collection_complete_ms"}
    for group, count, concurrency in zip(groups, (2, 20, 20), (1, 1, 4), strict=True):
        summary = group["summary"]
        require(group["concurrency"] == concurrency and len(group["samples"]) == count
                and count == summary["attempts"] == summary["successes"]
                and summary["failures"] == summary["unconfirmed_collection"] == 0,
                "benchmark sample count or results differ")
        for ordinal, sample in enumerate(group["samples"], 1):
            runtime, latency = sample["runtime_identity"], sample["latency_ms"]
            identity = runtime["container_id"]
            require(sample["ordinal"] == ordinal and sample["result"] == "passed" and sample["cleanup"] == "complete"
                    and identity not in seen and SHA256.fullmatch(identity) and runtime["runtime"] == "runsc"
                    and runtime["image_id"] == receipt["agent_image_id"] and runtime["pid"] > 1
                    and runtime["start_ticks"] > 0, "benchmark did not observe a distinct collected sandbox")
            seen.add(identity)
            require(set(latency) == metrics and all(type(value) in (int, float) and math.isfinite(value) and value >= 0
                    for value in latency.values()) and latency["create_ack_ms"] <= latency["create_operation_ms"]
                    <= latency["verified_agent_ready_ms"], "benchmark timing is missing or invalid")
            require(all(sample["engine_stats_after_command"].get(name)
                        for name in ("CPUPerc", "MemUsage", "NetIO", "BlockIO", "PIDs")),
                    "benchmark resource observations are missing")
        require(set(summary["latency_ms"]) == metrics, "benchmark latency summaries are incomplete")
        for metric in sorted(metrics):
            values = sorted(s["latency_ms"][metric] for s in group["samples"])
            expected = {"min": values[0], "max": values[-1], "p50": values[math.ceil(.5 * count) - 1],
                        "p95": values[math.ceil(.95 * count) - 1]}
            require(summary["latency_ms"][metric] == expected, f"benchmark summary differs for {metric}")


def verify_scope(install, profile, archive):
    true_fields(install, "operator_rendered_and_applied")
    require(install["operator_sha256"] == archive.files["bin/goldenhoop-kube-operator"]
            and install["profile"] == profile and install["objects"]
            and SHA256.fullmatch(install["manifest_sha256"]), "cluster scope was not applied by the shipped operator")


def verify_gvisor_payload(key, installed, bundle, archive):
    programs = ("goldenhoopd", "goldenhoop-kube-operator", "goldenhoop-kube-node-route")
    journals = ("allocation-journal-v1.sql",)
    if key == "gvisor-lifecycle":
        programs += ("goldenhoop",)
        # Only the lifecycle fixture installs the bundled wizard and service.
        # read_archive already required the exact candidate format's member set.
        if KUBE_INSTALLER_FILES.keys() <= archive.files.keys():
            programs += tuple(path.removeprefix("bin/") for path in KUBE_INSTALLER_FILES)
    elif key == "gvisor-volumes":
        journals += ("volume-journal-v1.sql", "volume-leases-v1.sql")
    else:
        raise ValueError(f"unknown installed gVisor case {key}")
    require(installed["installed_binaries_sha256"] == archive.selected("bin", programs),
            "gVisor installed program digests differ from the release archive")
    require(installed["applied_journals_sha256"] == archive.selected("sql", journals),
            "gVisor applied journal digests differ from the release archive")
    require(bundle["image_agent_sha256"] == archive.files["bin/goldenhoop-agent"],
            "gVisor image agent digest differs from the release archive")


def verify_kube(key, receipt, archive, revision):
    if key == "foundation":
        true_fields(receipt, "owned_cluster_network_and_volumes_absent", "temporary_directory_absent")
        require(receipt["operator_sha256"] == archive.files["bin/goldenhoop-kube-operator"],
                "administrative installation used a different operator")
        return
    archive.bind(receipt["bundle"], revision)
    if key.startswith("gvisor-"):
        verify_gvisor(key, receipt)
        installed = receipt["public"]["installed_bundle"]
        true_fields(installed, "operator_rendered_and_applied")
        require(installed["applied_objects"] > 0, "gVisor installed no administrative objects")
        verify_gvisor_payload(key, installed, receipt["bundle"], archive)
        if key == "gvisor-volumes":
            images = receipt["csi_driver"]["images"]
            require(images.keys() == {tag for tag, _ in CSI_IMAGES.values()}, "CSI images are missing")
            for tag, pinned in CSI_IMAGES.values():
                obs = images[tag]
                require(obs["expected"] == pinned and obs["node_image_id"] == obs["archive_config_id"]
                        and re.fullmatch(r"sha256:[0-9a-f]{64}", obs["archive_config_id"]),
                        "CSI did not load the exact pinned single-platform image")
        true_fields(receipt["bundle"], "image_export_container_absent")
        return
    if key == "kata":
        verify_kata(receipt)
        verify_scope(receipt["operatorRoutedKata"]["bundleInstallation"], "pod", archive)
        for field, program in (("operatorBinarySha256", "goldenhoop-kube-operator"),
                               ("startGuardSha256", "goldenhoop-kube-guard"),
                               ("publicGatewayBinarySha256", "goldenhoopd"), ("agentSha256", "goldenhoop-agent")):
            require(receipt[field] == archive.files[f"bin/{program}"], f"Kata used a different {program}")
        require(receipt["publicGateway"]["appliedJournalSha256"] == archive.files["sql/allocation-journal-v1.sql"],
                "Kata applied a different allocation journal")
        return
    verify_firecracker("firecracker-public", receipt, revision)
    node = receipt["kubernetes_node_worker"]
    verify_scope(node["bundleInstallation"], "firecracker", archive)
    require(node["apiBinarySha256"] == archive.files["bin/goldenhoopd"]
            and node["nodeBinarySha256"] == archive.files["bin/goldenhoop-kube-firecracker-node"]
            and receipt["binary_sha256"] == archive.files["bin/goldenhoop-firecracker"]
            and node["appliedJournalSha256"] == archive.files["sql/node-vm-journal-v1.sql"],
            "Firecracker used a different installed binary or journal")
    require(receipt["bundle"]["guest_config_sha256"] == archive.files["config/microvm-guest.json"]
            and receipt["guest_binaries"]["agent"]["sha256"] == archive.files["bin/goldenhoop-agent"]
            and receipt["guest_binaries"]["init"]["sha256"] == archive.files["bin/goldenhoop-init"],
            "Firecracker guest assets differ")


def verify_namespace(receipt):
    true_fields(receipt, "clean_restart_consumed_previous_drain_receipt",
                "late_mount_blocked_retirement_and_preserved_original_descriptor",
                "mount_refused_drain_with_original_descriptor_held", "owned_cluster_network_and_volumes_absent",
                "original_private_probe_unmounted", "retired_scope_cannot_admit_new_work",
                "retirement_request_refused_changed_configuration", "retirement_request_refused_running_manager",
                "same_mount_after_sigkill", "same_mount_after_stop_start", "scope_missing_fd_refused",
                "systemd_released_fixture_descriptor", "temporary_directory_absent", "wrong_fd_type_refused")
    drain, retirement = receipt["actual_manager_drain"], receipt["actual_namespace_retirement"]
    require(SHA256.fullmatch(drain["config_sha256"]) and drain["inventory"]["vm_generations"] == 0
            and drain["inventory"]["volumes"] is None and retirement["phase"] == "retired"
            and retirement["recorded_namespace"]["inode"] > 0,
            "software namespace drain or retirement record differs")
    true_fields(retirement, "original_descriptor_absent")


def verify_native(key, receipt, archive, revision):
    upgrade = key == "native-upgrade"
    require(receipt["gate_scope"] == ("installed-upgrade" if upgrade else "installed"), "wrong installed native scope")
    true_fields(receipt, "fixture_directory_absent", "public_volume_capability")
    archive.bind(receipt["bundle"], revision)
    public = receipt["public_volume_validation"]
    require(receipt["binary_sha256"] == archive.files["bin/goldenhoop-firecracker"]
            and receipt["installed_service_template_sha256"] == archive.files["config/firecracker-instance.service"]
            and receipt["installed_guest_assets_sha256"] == {name: archive.files[name] for name in NATIVE_GUEST_ASSETS}
            and public["control_sha256"] == archive.files["bin/goldenhoopd"]
            and public["images_binary_sha256"] == archive.files["bin/goldenhoop-images"],
            "native workload did not use the installed service and guest assets from the release archive")
    require(public["result"] == "passed" and public["cleanup"] == "complete", "native public runtime did not pass")
    required = {"installed_namespace_retirement_refused_live_volume_workload",
                "installed_service_recovered_original_kvm_vm_volume_mounts_and_guest_io",
                "rest_mount_conflict_read_only_restart_deferred_delete_and_physical_collection"}
    require(required <= set(public["cases"]), "native live refusal, recovery or physical collection is missing")
    observed = public["observations"]
    mounts = observed["original_installed_volume_mounts"]
    require(mounts == observed["recovered_installed_volume_mounts"] and len(mounts["mounts"]) >= 2
            and mounts["namespace"] != receipt["mount_scope"]["original_namespace"],
            "original VM mount or namespace identity differs")
    manager = observed["manager"]
    true_fields(manager, "unit_collected")
    require(manager["actual_manager_deaths"] and manager["owner"]["process"]["executable_sha256"] == receipt["binary_sha256"],
            "manager process recovery did not observe the shipped executable")
    retirement = receipt["installed_volume_namespace_retirement"]
    require(retirement == manager["retirement"] and retirement["record"]["phase"] == "retired"
            and mounts["namespace"] == f'mnt:[{retirement["record"]["namespace"]["inode"]}]',
            "native retirement did not release the original namespace")
    true_fields(retirement, "actual_stored_descriptor_absent")
    leases = retirement["original_mounts_and_leases"]
    true_fields(leases, "original_kernel_mount_ids_absent", "original_alias_closed")
    require(leases["original_attachment_leases_closed"], "original attachment leases are not confirmed closed")
    if upgrade:
        changes = observed["supervisor_upgrade"]
        true_fields(changes, "fresh_candidate_volume_probe", "candidate_kvm_guest_read_original_volume_bytes",
                    "pre_activation_rollback_preserved_original_backing", "collected_writer_journal_unchanged")
        require("actual_installed_supervisor_replaced_after_drain_on_original_backing" in public["cases"]
                and changes["baseline_source"] == NATIVE_BASELINE
                and changes["candidate_binary_sha256"] == receipt["binary_sha256"] != changes["baseline_binary_sha256"]
                and SHA256.fullmatch(changes["baseline_binary_sha256"])
                and changes["original_manager_epoch"] != changes["candidate_manager_epoch"]
                and changes["late_previous_command_refused"], "native supervisor change or fencing is incomplete")
        disk, drain = changes["original_backing"], changes["original_drain"]
        require(all(disk[name] > 0 for name in ("device", "inode", "size")) and SHA256.fullmatch(disk["sha256"])
                and drain["inventory"]["volumes"]["attachment_leases"] > 0
                and changes["original_api_installation"] == retirement["record"]["installation"]
                and changes["namespace"] == retirement["record"]["namespace"],
                "native original backing or installation identity is incomplete")


def verify(repo, revision, receipts, jobs, download, run_id, attempt, *, distribution_attempt=None, desktop_attempt=None):
    require(GIT_SHA.fullmatch(revision) and re.fullmatch(r"[1-9][0-9]*", run_id)
            and re.fullmatch(r"[1-9][0-9]*", attempt), "invalid release revision or Actions identity")
    actual = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=repo, text=True, timeout=30).strip()
    require(actual == revision, "verifier checkout differs from release revision")
    source = subprocess.check_output(["git", "show", f"{revision}:Cargo.toml"], cwd=repo, timeout=20)
    workspace = tomllib.loads(source.decode())["workspace"]
    version = workspace["package"]["version"]
    failed, archives, claims, inputs = [], {}, {}, {}
    result = {"release_version": version, "source_commit": revision, "run_id": run_id, "run_attempt": attempt,
              "result": "failed", "jobs": {name: jobs.get(name, {}).get("result", "missing") for name in sorted(JOBS)},
              "archives": {}, "reports": claims, "failures": failed}
    if set(jobs) != JOBS:
        failed.append("required workflow job set differs")
    if download != "success":
        failed.append("same-run artifacts were not downloaded")
    for name, verdict in result["jobs"].items():
        if verdict != "success":
            failed.append(f"{name}: {verdict}")
    from release_distribution import ARTIFACT, RECEIPT, distribution_format, read_receipt

    schema = distribution_format(workspace)
    specs = package_specs(schema)
    for name, (files, binaries) in specs.items():
        try:
            archive = read_archive(receipts, name, revision, files, binaries)
            archives[name] = archive
        except (OSError, KeyError, ValueError, tarfile.TarError, EOFError) as error:
            failed.append(f"{name}: {error}")
    checkout = PurePosixPath(repo.as_posix())
    for key, (artifact, name, required) in REPORTS.items():
        try:
            receipt, digest = loaded(receipts, artifact, name)
            if key == "retained":
                verify_retained(receipt, revision, run_id, attempt)
                claims[key] = {"sha256": digest, "verified_kubernetes_receipts": len(M5_RECEIPTS)}
                continue
            require(receipt.get("source_commit", receipt.get("sourceCommit")) == revision
                    and receipt["result"] == "passed", "runtime report failed or belongs to a different commit")
            if key not in ("kata", "firecracker-node"):
                require(receipt["cleanup"] == "complete", "runtime fixture cleanup is incomplete")
            if key.startswith("host-"):
                require(HOST in archives, "verified single-host archive is missing")
                verify_host(key, receipt, archives[HOST])
            elif key == "namespace":
                verify_namespace(receipt)
            else:
                require(KUBE in archives, "verified Kubernetes and native archive is missing")
                if key.startswith("native-"):
                    verify_native(key, receipt, archives[KUBE], revision)
                else:
                    verify_kube(key, receipt, archives[KUBE], revision)
            inputs[key] = source_inputs(receipt, required, checkout)
            claims[key] = {"sha256": digest, "verified_source_inputs": 0}
        except (KeyError, TypeError, ValueError, OSError, AttributeError) as error:
            failed.append(f"{key}: {error}")
    source_names = {path for group in inputs.values() for path in group}
    for name in archives:
        source_names.update(specs[name][0].values())
    observed = git_hashes(repo, revision, source_names)
    for key, bindings in inputs.items():
        changed = sorted(path for path, digest in bindings.items() if observed.get(path) != digest)
        if changed:
            failed.append(f"{key}: source fingerprint differs for {changed[0]}")
        else:
            claims[key]["verified_source_inputs"] = len(bindings)
    for name, archive in archives.items():
        files = specs[name][0]
        changed = sorted(member for member, path in files.items() if archive.files[member] != observed.get(path))
        if changed:
            failed.append(f"{name}: shipped configuration, SQL or documentation differs for {changed[0]}")
        else:
            result["archives"][name] = {"filename": archive.filename, "sha256": archive.sha256,
                                        "files_sha256": archive.files}
    if schema >= 2:

        try:
            root = receipts / ARTIFACT
            # A PR audit can retain a host-release job from an earlier attempt of
            # this run. The distribution receipt must still match its producer.
            distribution = read_receipt(root, version, revision, run_id, distribution_attempt or attempt,
                                        archives[HOST].sha256, schema, repo)
            if schema >= 6:
                from release_distribution import chart_package
                result["chart_sha256"] = distribution["files"][chart_package(version)]
                result["sdk_compatibility"] = {"clients": distribution["clients"],
                                               "baseline": distribution["previous_sdk_source"]}
            result["distribution_sha256"] = disk_sha(root / RECEIPT)
        except (KeyError, TypeError, ValueError, OSError) as error:
            failed.append(f"release distribution: {error}")
    if not failed:
        if schema >= 4:
            import release_installer as installer
            try:
                result["installer"] = installer.verify(receipts, receipts / installer.ARTIFACT, version, revision,
                                                      run_id, attempt, repo, desktop_attempt=desktop_attempt)
            except (OSError, KeyError, ValueError, TypeError, tarfile.TarError) as error:
                failed.append(f"installer: {error}")
    if not failed:
        result["result"] = "passed"
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--receipts", type=Path)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--artifact-pattern", action="store_true")
    args = parser.parse_args()
    if args.artifact_pattern:
        if args.receipts or args.output:
            parser.error("--artifact-pattern cannot be combined with verification")
        names = {artifact for artifact, _, _ in REPORTS.values()} | {HOST + "-candidate", KUBE + "-candidate"}
        from release_distribution import ARTIFACT

        names.add(ARTIFACT)
        print("pattern=@(" + "|".join(sorted(names)) + ")")
        return 0
    if not args.receipts or not args.output:
        parser.error("verification requires --receipts and --output")
    revision = os.environ.get("GITHUB_SHA")
    try:
        result = verify(Path.cwd().resolve(), revision, args.receipts.resolve(),
                        json.loads(os.environ["M6_JOB_RESULTS"]), os.environ["M6_DOWNLOAD_RESULT"],
                        os.environ["GITHUB_RUN_ID"], os.environ["GITHUB_RUN_ATTEMPT"])
    except (OSError, KeyError, TypeError, ValueError, subprocess.SubprocessError) as error:
        result = {"source_commit": revision, "result": "failed", "failures": [str(error)]}
    with args.output.open("x", encoding="utf-8", newline="\n") as file:
        json.dump(result, file, indent=2, sort_keys=True)
        file.write("\n")
    print(f'Release acceptance: {result["result"]}')
    for failure in result["failures"]:
        print(failure)
    return 0 if result["result"] == "passed" else 1


if __name__ == "__main__":
    raise SystemExit(main())
