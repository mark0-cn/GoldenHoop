"""Seal the release report after all installer jobs, including selective PR retries."""
import argparse
from datetime import datetime
import hashlib
import json
import os
from pathlib import Path
import sys
import tempfile
from uuid import UUID

from ci_download_receipts import download_archive, fetch_fixture, validate_artifact
from ci_evidence import github_json, list_run_pages, save

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tests"))
import installer_dependency_release as deps
from release_installer import INSTALL, names

ONLINE = (("22.04", "docker"), ("24.04", "docker"), ("24.04", "cluster"), ("22.04", "cluster"))
OFFLINE = (*deps.VARIANTS, ("24.04", "multinode"))
VARIANTS = [("online", *item) for item in ONLINE] + [("offline", *item) for item in OFFLINE]


def require(ok, message):
    if not ok:
        raise ValueError(message)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def verify_summary(summary, attempt, release=True, *, schema=7):
    expected = {f"{route}-{mode}-{ubuntu}" for route, ubuntu, mode in VARIANTS}
    if schema < 7:
        expected -= {"online-cluster-22.04", "offline-k3s-22.04", "offline-both-22.04"}
    require(set(summary) == expected, "missing or unexpected installer case")
    for field in ("job_id", "artifact_id"):
        require(len({row[field] for row in summary.values()}) == len(summary), "duplicate installer producer")
    for key, row in summary.items():
        require(all(type(row[k]) is int and row[k] > 0 for k in ("attempt", "artifact_id", "job_id"))
                and row["attempt"] <= attempt and (not release or row["attempt"] == attempt)
                and row["result"] == "passed" and row["cleanup"] == "complete"
                and deps.DIGEST.fullmatch(row["report_sha256"]) and deps.DIGEST.fullmatch(row["artifact_sha256"]),
                f"{key}: invalid installer receipt binding")


def verify_online(report, mode, ubuntu, stage):
    require(report["case"] == mode and report["distribution_sha256"] == stage["distribution_sha256"],
            "online installer did not use the accepted distribution")
    if mode == "docker":
        require(report["ubuntu"] == ubuntu and report["runtime"] == "runsc"
                and report["verified_backup_and_prewrite_rollback"] is True, "wrong Docker host or rollback result")
        cases = [report]
    else:
        require(report["ubuntu"] == ubuntu and report["hub_unavailable"] is True and report["storage_preloaded"] is True,
                "missing registry-independent storage installation")
        if ubuntu == "22.04":
            recovery = report["recovery"]
            require(recovery["from"] == "0.1.0-beta.4" and recovery["failure"] == "GLIBC_2.38"
                    and UUID(recovery["node_uid"]).int and recovery["namespace_uid"] == report["k3s"]["namespace_uid"]
                    and all(recovery[k] is True for k in ("owner_and_ports_preserved", "backup_verified", "cancel_preserved")),
                    "missing observed beta.4 recovery on Ubuntu 22.04")
        cases = [report[k] for k in ("k3s", "existing", "external")]
        require(report["same_live_cluster_independent_installations"] is True and
                len({row["installation"] for row in cases}) == 3 and
                all(row["runtime"] == "runsc-loopback" for row in cases) and
                report["cni"]["after"] == ["blocked", "blocked"], "missing independent K3s workloads")
        helm = report["helm"]
        require(helm["ready_replicas"] == 2 and helm["cleanup"] == "complete" and
                all(helm[k] is True for k in ("primary_changed", "atomic_rollback", "node_route_recovered",
                                              "original_pod_preserved", "namespace_removed"))
                and report["chart_sha256"] == stage["chart_sha256"] == helm["chart_sha256"],
                "incomplete chart recovery or cleanup")
    require(all(UUID(case["sandbox"]).int and case["workload"] == "passed" and case["cleanup"] == "complete"
                and case["installation_preserved"] is True for case in cases), "missing online workload or cleanup")


def verify_multinode(root, row, pack):
    from installer_multinode_vm import STAGES, verify_receipts
    require(row["mode"] == "multinode" and row["stage"] == "complete" and
            row["pack_artifact_id"] == str(pack["artifact_id"]) and row["pack_zip_sha256"] == pack["artifact_sha256"]
            and row["dependency_sha256"] == pack["sha256"] and row["image_sha256"] == pack["image_sha256"],
            "multinode guest used different inputs")
    require(not row["receipt_errors"] and all(row[k] is True for k in
            ("scratch_absent", "network_resources_absent", "runner_network_restored"))
            and set(row["guests"]) == {"target", "peer"} and
            all(g["reaped"] and g["clean_poweroff"] for g in row["guests"].values()) and
            all(row["agent_retirement"][key] is True for key in
                ("node_absent", "agent_stopped", "control_node_ready", "seed_installation_preserved")),
            "multinode cleanup incomplete")
    children = {key: (root / f"offline-vm.{key}.json").read_bytes() for key in STAGES}
    require({key: sha(data) for key, data in children.items()} == row["guest_sha256"], "guest receipts changed")
    identity = {key: row[key] for key in ("source_commit", "run_id", "run_attempt", "fixture_id", "image_sha256",
                "entry_sha256", "release_sha256", "dependency_sha256", "dependency_name", "assets_artifact_id",
                "pack_artifact_id", "assets_zip_sha256", "pack_zip_sha256")}
    # Reuse the same validation of node identity, placement, preservation and actual workload results.
    verify_receipts(identity, children)


def verify_receipt(root, stage, variant, attempt):
    route, ubuntu, mode = variant
    version = stage["release_version"]
    online = route == "online"
    name = "installer-bootstrap.json" if online else "offline-vm.json"
    files = {name}
    if mode == "multinode":
        files.update({"offline-vm.seed.json", "offline-vm.join.json", "offline-vm.contract.json"})
    require({p.name for p in root.iterdir()} == files, "unexpected installer report members")
    raw = (root / name).read_bytes()
    row = json.loads(raw)
    installer = stage["installer"]
    entry = installer["assets"][INSTALL]
    require(type(row["run_attempt"]) is int and row["source_commit"] == stage["source_commit"]
            and row["run_id"] == stage["run_id"]
            and row["run_attempt"] == attempt and row["result"] == "passed"
            and row["entry_sha256"] == entry, "installer receipt from another execution or installer")
    if online:
        verify_online(row, mode, ubuntu, stage)
    else:
        require(row["release_sha256"] == installer["assets"][names(version)[1]], "offline archive differs")
        pack_mode = "k3s" if mode == "multinode" else mode
        pack = installer["offline_dependency_packs"][deps.filename(version, ubuntu, pack_mode)]
        if mode == "multinode":
            verify_multinode(root, row, pack)
        else:
            deps.passes(pack, row, entry)
    return sha(raw)


def listing(endpoint, key, query, page_size):
    pages = list_run_pages(endpoint, key, query, page_size)
    items = [item for page in pages for item in page[key]]
    require(all(page["total_count"] == len(items) for page in pages) and
            len({item["id"] for item in items}) == len(items), f"incomplete {key} listing")
    return items


def finalize(root, repo, run, current, release):
    endpoint = f"repos/{repo}/actions/runs/{run}"
    meta = github_json(endpoint)
    require(meta["id"] == int(run) and meta["run_attempt"] == current and
            meta["repository"]["full_name"] == repo, "unexpected workflow identity")
    stage = json.loads((root / "release-acceptance-report.json").read_bytes())
    require(stage["result"] == "passed" and not stage["failures"] and stage["run_id"] == run
            and stage["source_commit"] == os.environ["GITHUB_SHA"] and
            (not release or stage["run_attempt"] == str(current)), "candidate verification failed or stale")
    starts = {}
    for attempt in range(1, current + 1):
        info = github_json(f"{endpoint}/attempts/{attempt}")
        require(info["head_sha"] == meta["head_sha"] and info["run_attempt"] == attempt, "attempt identity differs")
        starts[attempt] = datetime.fromisoformat(info["run_started_at"])
    jobs = listing(endpoint, "jobs", "filter=all&", 20)
    assets = listing(endpoint, "artifacts", "", 100)
    summary = {}
    for variant in VARIANTS:
        route, ubuntu, mode = variant
        key = f"{route}-{mode}-{ubuntu}"
        online = route == "online"
        system = f"ubuntu-{ubuntu}" if online else ubuntu
        title = f"{route.title()} installer / {mode} / {system}"
        job, start, end = deps.successful_execution(jobs, starts, int(run), meta["head_sha"], title)
        attempt = job["run_attempt"]
        prefix = "bootstrap" if online else "offline"
        name = f"installer-{prefix}-{mode}-{system}-receipt-{attempt}"
        matches = [item for item in assets if item["name"] == name and deps.during(item, start, end)]
        require(len(matches) == 1, f"{key}: missing or duplicate receipt")
        item = matches[0]
        validate_artifact(item, run)
        require(item["workflow_run"]["head_sha"] == meta["head_sha"] and item["size_in_bytes"] <= 4 * 1024**2,
                f"{key}: wrong receipt revision or size")
        directory = root / key
        download_archive(item, repo, root, directory)
        digest = verify_receipt(directory, stage, variant, attempt)
        summary[key] = {"job_id": job["id"], "attempt": attempt, "artifact_id": item["id"],
                        "artifact_sha256": item["digest"][7:], "report_sha256": digest,
                        "result": "passed", "cleanup": "complete"}
    verify_summary(summary, current, release)
    stage["installer_cases"] = summary
    return stage


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("artifact")
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    repo = os.environ["GITHUB_REPOSITORY"]
    run = os.environ["GITHUB_RUN_ID"]
    with tempfile.TemporaryDirectory(prefix="installer-receipts-") as directory:
        root = Path(directory)
        fetch_fixture(root, repo, run, args.artifact)
        report = finalize(root, repo, run, int(os.environ["GITHUB_RUN_ATTEMPT"]), os.environ["CI_PROFILE"] == "release")
        save(args.output, report)
        print("Verified installer cases:", ", ".join(sorted(report["installer_cases"])))
