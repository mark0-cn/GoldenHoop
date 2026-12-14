"""Identify, verify and carry the offline dependency packs used by acceptance."""

import argparse
from datetime import datetime
import hashlib
import io
import json
import os
from pathlib import Path
import re
import sys
import shutil
import tarfile
import tempfile
import tomllib
import subprocess
import zipfile
from uuid import UUID


REPO = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(REPO / "scripts"))
sys.path.insert(0, str(REPO / "packaging/installer"))
from offline_deps import MAX_ARCHIVE, filename, sha256


LEGACY_VARIANTS = (("22.04", "docker"), ("24.04", "docker"), ("24.04", "k3s"), ("24.04", "both"))
VARIANTS = (*LEGACY_VARIANTS, ("22.04", "k3s"), ("22.04", "both"))
STORAGE_ASSETS = {"postgres.oci.tar": "goldenhoop-postgres-linux-amd64.oci.tar",
                  "s3.oci.tar": "goldenhoop-rustfs-linux-amd64.oci.tar"}
DIGEST = re.compile(r"[0-9a-f]{64}")
RELEASE_JOB = "Prepare offline dependency pack"
ACCEPT_JOB = "Offline installer"


def require(value, message):
    if not value:
        raise ValueError(message)


def label(ubuntu, mode):
    return f"{mode}-{ubuntu}"


def pack_artifact(ubuntu, mode):
    return "goldenhoop-offline-deps-" + label(ubuntu, mode)


def variants(schema):
    return VARIANTS if schema >= 7 else LEGACY_VARIANTS


def pack_assets(version, schema=7):
    return {filename(version, ubuntu, mode) for ubuntu, mode in variants(schema)}


def active(repo, source):
    cargo = subprocess.check_output(["git", "show", f"{source}:Cargo.toml"], cwd=repo, timeout=30)
    return tomllib.loads(cargo.decode())["workspace"].get("metadata", {}).get("goldenhoop", {}).get("distribution", 1) >= 5


def validate_records(data, version, source, run_id, schema=7):
    require(isinstance(data, dict) and set(data) == pack_assets(version, schema), "missing offline dependency variants")
    for ubuntu, mode in variants(schema):
        name = filename(version, ubuntu, mode)
        row = data[name]
        expected = {"release": version, "filename": name, "ubuntu": ubuntu, "mode": mode, "arch": "amd64",
                    "source_commit": source, "run_id": str(run_id)}
        require(all(row.get(k) == v for k, v in expected.items()), "offline dependency package identity differs")
        require(type(row["size"]) is int and 0 < row["size"] <= MAX_ARCHIVE and
                DIGEST.fullmatch(row["sha256"]) and DIGEST.fullmatch(row["image_sha256"]) and
                DIGEST.fullmatch(row["base_status_sha256"]) and DIGEST.fullmatch(row["artifact_sha256"]) and
                type(row["attempt"]) is int and row["attempt"] > 0 and
                type(row["artifact_id"]) is int and row["artifact_id"] > 0,
                "invalid offline dependency evidence")
    return data


def records(path, version, source, run_id):
    return validate_records(json.loads(path.read_bytes()), version, source, run_id)


def verify_pack(root, item):
    path = root / item["filename"]
    require(path.is_file() and not path.is_symlink() and path.stat().st_size == item["size"]
            and sha256(path) == item["sha256"], "dependency package differs from the approved input")
    return path


def export_storage(pack, target):
    """Publish the exact OCI archives exercised by the isolated K3s guest."""
    pending = STORAGE_ASSETS.copy()
    with tarfile.open(pack, "r|gz") as archive:
        for member in archive:
            if member.name not in STORAGE_ASSETS:
                continue
            require(member.name in pending and member.isfile() and 0 < member.size < MAX_ARCHIVE,
                    "duplicate or invalid storage archive")
            with archive.extractfile(member) as source, (target / pending.pop(member.name)).open("xb") as dest:
                shutil.copyfileobj(source, dest, 1024**2)
    require(not pending, "missing storage archive")


def pins(data):
    return {name: info["sha256"] for name, info in data.items()}


def passes(item, verdict, entry_sha):
    require(verdict.get("mode") == item["mode"] and verdict.get("result") == "passed" and
            verdict.get("automatic_dependency_selection") is True and verdict.get("cold_and_offline") is True and
            verdict.get("archive_sha256") == item["sha256"] and verdict.get("vm_image_sha256") == item["image_sha256"]
            and verdict.get("entry_sha256") == entry_sha and verdict.get("network") == "qemu-user-restrict-ipv4",
            "offline guest did not test the selected pack, installer and VM")
    if item["mode"] == "docker":
        cases = [verdict]
        require(verdict["runtime"] == "runsc" and verdict["write_read_execute"] is True
                and verdict["installation_preserved"] is True, "missing cold Docker execution and resume")
    elif item["mode"] == "k3s":
        cases = [verdict["new_k3s"], verdict["existing_cluster"]]
        require(all(case["runtime"] == "runsc-loopback" and case["workload"] == "passed" and
                    all(case[k] is True for k in ("guest_marker", "loopback_only", "scoped_accounts",
                                                  "default_deny", "installation_preserved")) for case in cases),
                "missing cold K3s and existing-cluster runtime evidence")
        net = verdict["network_policy"]
        require(cases[0]["installation"] != cases[1]["installation"] and
                net["before"] == ["connected", "connected"] and net["after"] == ["blocked", "blocked"]
                and net["same_pods_listening"] is True, "missing independent cluster installations and CNI proof")
    else:
        local, cluster = verdict["local"], verdict["cluster"]
        cases = [local, cluster]
        require(verdict["verified_overlap"] is True and verdict["local_installation"] != verdict["cluster_installation"]
                and local["runtime"] == "local-gvisor" and cluster["runtime"] == "kubernetes-gvisor"
                and all(case["workload"] == "passed" and
                        type(case["start_ns"]) is type(case["end_ns"]) is int for case in cases)
                and max(case["start_ns"] for case in cases) < min(case["end_ns"] for case in cases),
                "missing observed local and cluster coexistence")
    require(all(UUID(case["sandbox"]).int and case["cleanup"] == "complete" for case in cases), "missing offline runtime cleanup")


def successful_execution(jobs, starts, run_id, head, title):
    actual, retained = {}, []
    for job in jobs:
        if job["name"] != title and not job["name"].endswith(" / " + title):
            continue
        attempt = job["run_attempt"]
        require(job["run_id"] == run_id and job["head_sha"] == head and attempt in starts, "job identifies another run")
        dates = tuple(datetime.fromisoformat(job[k]) if job[k] else None for k in ("started_at", "completed_at"))
        observation = (*dates, job["status"], job["conclusion"])
        # GitHub mirrors previously completed jobs in a selective retry.
        if dates[0] and dates[0] < starts[attempt]:
            retained.append((attempt, observation))
            continue
        require(attempt not in actual, f"multiple actual jobs for {title} attempt {attempt}")
        actual[attempt] = (observation, job)
    for attempt, observation in retained:
        require(any(n < attempt and known[0] == observation for n, known in actual.items()),
                f"{title} has no matching execution for its retained result")
    require(actual, f"missing {title}")
    (start, end, status, conclusion), job = actual[max(actual)]
    require(status == "completed" and conclusion == "success" and start and end and start <= end,
            f"{title} has no successful latest execution")
    return job, start, end


def during(artifact, start, end):
    return start <= datetime.fromisoformat(artifact["created_at"]).replace(microsecond=0) <= end


def release_bindings(api, run, source, report, artifacts, schema=7):
    proof = report["installer"]
    version = report["release_version"]
    pack_index = validate_records(proof["offline_dependency_packs"], version, source, run["id"], schema)
    endpoint = f"actions/runs/{run['id']}/jobs?filter=all&per_page=50"
    pages = api.request(endpoint, pages=True)
    jobs = [j for page in pages for j in page["jobs"]]
    require(all(page["total_count"] == len(jobs) for page in pages) and len({j["id"] for j in jobs}) == len(jobs),
            "the acceptance job listing is incomplete")
    starts = {}
    for n in range(1, run["run_attempt"] + 1):
        attempt_info = api.request(f"actions/runs/{run['id']}/attempts/{n}")
        require(attempt_info["head_sha"] == source and attempt_info["run_attempt"] == n, "invalid offline attempt metadata")
        starts[n] = datetime.fromisoformat(attempt_info["run_started_at"])
    tested, bindings = {}, {}
    for ubuntu, mode in variants(schema):
        case = label(ubuntu, mode)
        item = pack_index[filename(version, ubuntu, mode)]
        job_name = f"{ACCEPT_JOB} / {mode} / {ubuntu}"
        job, start, end = successful_execution(jobs, starts, run["id"], source, job_name)
        attempt = job["run_attempt"]
        name = pack_artifact(ubuntu, mode)
        receipt_name = f"installer-offline-{case}-receipt-{attempt}"
        match_pack = [a for a in artifacts if a["name"] == name and not a["expired"]]
        match_report = [a for a in artifacts if a["name"] == receipt_name and not a["expired"]]
        require(len(match_pack) == len(match_report) == 1, "offline dependency evidence is missing or ambiguous")
        pack, receipt = match_pack[0], match_report[0]
        for a in (pack, receipt):
            task = a["workflow_run"]
            require(task["id"] == run["id"] and task["head_sha"] == source and
                    task["repository_id"] == task["head_repository_id"] == run["repository"]["id"],
                    "offline acceptance artifact refers to another run")
        require(pack["id"] == item["artifact_id"] and pack["digest"] == "sha256:" + item["artifact_sha256"]
                and during(receipt, start, end)
                and 0 < receipt["size_in_bytes"] <= 1024**2 and receipt["digest"].startswith("sha256:"),
                "the uploaded package or receipt differs from acceptance")
        raw = api.report_zip(receipt["id"])
        require(len(raw) == receipt["size_in_bytes"] and "sha256:" + hashlib.sha256(raw).hexdigest() == receipt["digest"],
                "offline receipt changed during download")
        with zipfile.ZipFile(io.BytesIO(raw)) as archive:
            entry, = archive.infolist()
            require(entry.filename == "offline-vm.json" and 0 < entry.file_size <= 64 * 1024,
                    "invalid offline VM report upload")
            report_bytes = archive.read(entry)
        result = json.loads(report_bytes)
        require(result["source_commit"] == source and result["run_id"] == str(run["id"]) and result["run_attempt"] == attempt,
                "offline VM report is from another attempt")
        passes(item, result, proof["assets"]["goldenhoop-install.sh"])
        bindings[name] = {"id": pack["id"], "sha256": item["artifact_sha256"]}
        tested[case] = {"job_id": job["id"], "attempt": attempt, "artifact_id": receipt["id"],
                        "report_sha256": hashlib.sha256(report_bytes).hexdigest(), "pack_sha256": item["sha256"]}
    return bindings, tested


def github_index(repo, run, source, version, output):
    from ci_download_receipts import fetch_fixture
    from ci_evidence import github_json, list_run_pages

    route = f"repos/{repo}/actions/runs/{run}"
    meta = github_json(route)
    head = meta["head_sha"]
    raw = list_run_pages(route, "jobs", "filter=all&", 30)
    jobs = [job for page in raw for job in page["jobs"]]
    require(all(page["total_count"] == len(jobs) for page in raw) and len({j["id"] for j in jobs}) == len(jobs),
            "the producer job listing is incomplete")
    starts = {}
    for n in range(1, meta["run_attempt"] + 1):
        attempt = github_json(f"{route}/attempts/{n}")
        require(attempt["head_sha"] == head and attempt["run_attempt"] == n, "invalid offline producer attempt")
        starts[n] = datetime.fromisoformat(attempt["run_started_at"])
    assets = [a for page in list_run_pages(route, "artifacts", "", 100) for a in page["artifacts"]]
    data = {}
    shelf = output.parent
    for ubuntu, mode in VARIANTS:
        wanted = f"{RELEASE_JOB} / {mode} / {ubuntu}"
        job, start, end = successful_execution(jobs, starts, int(run), head, wanted)
        attempt = job["run_attempt"]
        artifact = pack_artifact(ubuntu, mode)
        items = {}
        for name in (artifact, artifact + "-catalog"):
            matches = [a for a in assets if a["name"] == name and not a["expired"] and
                       a["workflow_run"]["id"] == int(run) and a["workflow_run"]["head_sha"] == head
                       and during(a, start, end)]
            require(len(matches) == 1 and matches[0]["digest"].startswith("sha256:"),
                    f"cannot identify {name}")
            items[name] = matches[0]
        with tempfile.TemporaryDirectory(dir=shelf, prefix=".pack-catalog-") as tmp:
            fetch_fixture(Path(tmp), repo, run, str(items[artifact + "-catalog"]["id"]))
            meta = json.loads((Path(tmp) / "offline-deps-catalog.json").read_bytes())
        approved = items[artifact]
        require(meta["attempt"] == attempt and meta["artifact_id"] == approved["id"] and
                meta["artifact_sha256"] == approved["digest"].removeprefix("sha256:"),
                "catalog and the actual dependency producer differ")
        data[meta["filename"]] = meta
    with output.open("x", encoding="utf-8") as file:
        json.dump(data, file, sort_keys=True)
    catalog = records(output, version, source, run)
    # Reuse a digest-checked producer rather than pulling and repacking the images.
    pack = catalog[filename(version, "22.04", "k3s")]
    with tempfile.TemporaryDirectory(dir=shelf, prefix=".storage-") as tmp:
        fetch_fixture(Path(tmp), repo, run, str(pack["artifact_id"]))
        export_storage(verify_pack(Path(tmp), pack), shelf)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("version")
    p.add_argument("index", type=Path)
    p.add_argument("--prepare", action="store_true")
    args = p.parse_args()
    repo, run, source = (os.environ[key] for key in ("GITHUB_REPOSITORY", "GITHUB_RUN_ID", "GITHUB_SHA"))
    if args.prepare:
        github_index(repo, run, source, args.version, args.index)
    else:
        print(json.dumps(records(args.index, args.version, source, run)))


if __name__ == "__main__":
    main()
