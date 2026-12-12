"""Bind the consolidated matrix to the existing acceptance report schemas."""

import argparse
from datetime import datetime
import json
import os
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys
import time

from ci_plan import BATCHES, output, select

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tests"))
import m4_stage_report as runtime
import m5_stage_report as cluster
import m6_stage_report as release
from release_distribution import ARTIFACT as DISTRIBUTION
import release_installer as installers


def save(path, data):
    with path.open("x", encoding="utf-8", newline="\n") as file:
        json.dump(data, file, indent=2, sort_keys=True)
        file.write("\n")


def run_identity():
    return dict(source_commit=os.environ["GITHUB_SHA"], run_id=os.environ["GITHUB_RUN_ID"],
                run_attempt=os.environ["GITHUB_RUN_ATTEMPT"])


def verdict(path, case, result):
    save(path, {**run_identity(), "profile": os.environ["CI_PROFILE"], "case": case, "result": result})


def verdict_name(attempt, case):
    return f"ci-verdict-{attempt}-{case}"


def report_names(profile):
    names = {receipt.artifact for items in runtime.REPORTS.values() for receipt in items}
    names.update(artifact for artifact, _, _ in cluster.RECEIPTS.values())
    names.update({"network-packets-runc", "network-packets-runsc"})
    if profile in {"audit", "release"}:
        generated = {"runtime-acceptance-report", "cluster-acceptance-report"}
        names.update({artifact for artifact, _, _ in release.REPORTS.values()} - generated)
        names.update({f"{release.HOST}-candidate", f"{release.KUBE}-candidate", DISTRIBUTION})
        names.add(installers.DESKTOP_ARTIFACT)
    return names


def expected_pattern(profile, rows, attempt):
    names = report_names(profile) | {verdict_name(attempt, row["id"]) for row in rows}
    return "@(" + "|".join(sorted(names)) + ")"


def report_owners(profile, rows):
    """Attribute every report to the matrix case that uploads it (some groups span several jobs)."""
    split_runtime = {
        "agent-runc": "agent-runc", "agent-runsc": "agent-runsc",
        "network-host": "network-prerequisites", "network-runc": "network-ipv4-runc",
        "network-runsc": "network-ipv4-runsc", "artifacts-s3": "artifact-s3", "artifacts-api": "api-s3",
        "network-packets-runc": "network-packets-runc", "network-packets-runsc": "network-packets-runsc",
    }
    split_release = {
        "installed-foundation": "foundation", "installed-kata": "kata",
        "installed-gvisor-lifecycle": "gvisor-lifecycle", "installed-gvisor-volumes": "gvisor-volumes",
        "installed-firecracker": "firecracker-node", "native-install": "native-install",
        "native-upgrade": "native-upgrade", "namespace": "namespace",
    }
    owners = {}
    for row in rows:
        case, phase, group = row["id"], row.get("phase"), row.get("report")
        if case in split_runtime:
            names = {split_runtime[case]}
        elif phase == "runtime" and group in runtime.REPORTS:
            names = {rule.artifact for rule in runtime.REPORTS[group]}
        elif phase == "cluster":
            key = {"kubernetes-firecracker": "firecracker-node", "kubernetes-firecracker-public": "firecracker-public",
                   "kubernetes-kata-public": "kata"}.get(case, case.removeprefix("kubernetes-"))
            names = {cluster.RECEIPTS[key][0]}
        elif case in split_release:
            names = {release.REPORTS[split_release[case]][0]}
        elif case == "host-release":
            names = {artifact for key, (artifact, _, _) in release.REPORTS.items() if key.startswith("host-")}
            names.update({f"{release.HOST}-candidate", DISTRIBUTION})
        elif case == "kubernetes-package":
            names = {f"{release.KUBE}-candidate"}
        elif case == "desktop-continuation" and profile in {"audit", "release"}:
            names = {installers.DESKTOP_ARTIFACT}
        else:
            continue
        if names & owners.keys():
            raise ValueError(f"{case}: report has more than one producer: {names & owners.keys()}")
        owners.update(dict.fromkeys(names, case))
    if set(owners) != report_names(profile):
        raise ValueError(f"report producer mapping differs: {sorted(set(owners) ^ report_names(profile))}")
    return owners


def read_pages(path, key):
    pages = json.loads(path.read_text(encoding="utf-8-sig"))
    items = [item for page in pages for item in page[key]]
    if (not pages or any(page["total_count"] != len(items) for page in pages)
            or len({item["id"] for item in items}) != len(items)):
        raise ValueError(f"incomplete or duplicate GitHub {key} listing")
    return items


def github_json(endpoint):
    """Retry only transient read errors, without keeping a partial response."""
    for delay in (1, 3, None):
        try:
            raw = subprocess.run(["gh", "api", endpoint], capture_output=True, timeout=60)
        except subprocess.TimeoutExpired:
            if delay is None:
                raise
        else:
            if raw.returncode == 0:
                return json.loads(raw.stdout)
            error = raw.stderr.decode("utf-8", errors="replace").strip()
            if delay is None or not re.search(r"\bHTTP (?:500|502|503|504)\b", error):
                raise RuntimeError(f"GET {endpoint}: {error}")
        print(f"Retrying GET {endpoint} after {delay}s", file=sys.stderr, flush=True)
        time.sleep(delay)


def list_run_pages(run, key, query, page_size):
    # GitHub includes every step in the jobs response. Large pages can time out at its gateway.
    endpoint = f"{run}/{key}?{query}per_page={page_size}&page="
    first = github_json(endpoint + "1")
    total = first["total_count"]
    pages = [first]
    for number in range(2, (total + page_size - 1) // page_size + 1):
        pages.append(github_json(endpoint + str(number)))
    return pages  # read_pages checks the total and unique IDs before selection.


def collect_metadata(scratch, repo, run_id, attempt):
    run = f"repos/{repo}/actions/runs/{run_id}"
    jobs = list_run_pages(run, "jobs", "filter=all&", 10)
    artifacts = list_run_pages(run, "artifacts", "", 100)
    attempts = [github_json(f"{run}/attempts/{n}") for n in range(1, attempt + 1)]
    save(scratch / "jobs.json", jobs)
    save(scratch / "artifacts.json", artifacts)
    save(scratch / "attempts.json", [{k: a[k] for k in ("id", "run_attempt", "run_started_at", "head_sha")}
                                     for a in attempts])


def retry_artifacts(profile, rows, ident, scratch):
    """Use the jobs that actually ran and their uploads; a failed or missing rerun must never fall back."""
    attempt, run_id = int(ident["run_attempt"]), int(ident["run_id"])
    if profile not in {"audit", "weekly"} or attempt <= 1:
        raise ValueError("retained evidence is allowed only for audit or weekly reruns")
    attempts = json.loads((scratch / "attempts.json").read_text(encoding="utf-8-sig"))
    if ([a["run_attempt"] for a in attempts] != list(range(1, attempt + 1))
            or any(a["id"] != run_id for a in attempts) or len({a["head_sha"] for a in attempts}) != 1):
        raise ValueError("attempts do not describe this complete workflow run")
    head = attempts[0]["head_sha"]  # PR runs report the head SHA here, not the tested merge SHA.
    starts = {a["run_attempt"]: datetime.fromisoformat(a["run_started_at"]) for a in attempts}
    if not runtime.GIT_SHA.fullmatch(head) or any(starts[n] <= starts[n - 1] for n in range(2, attempt + 1)):
        raise ValueError("workflow head or attempt start times are invalid")
    # Scheduled audits use bare IDs. Reusable PR workflows prefix each case
    # with the caller's job title. Reject duplicates across either spelling.
    names = {row["id"]: row["id"] for row in rows}
    if profile == "audit":
        names.update({"Affected checks / " + row["id"]: row["id"] for row in rows})
    actual = {row["id"]: {} for row in rows}
    mirrors = []
    for job in read_pages(scratch / "jobs.json", "jobs"):
        if job["name"] not in names:
            continue
        case, n = names[job["name"]], job["run_attempt"]
        if job["run_id"] != run_id or job["head_sha"] != head or n not in starts:
            raise ValueError(f"{case}: job belongs to a different run, attempt or revision")
        times = tuple(datetime.fromisoformat(job[key]) if job[key] else None for key in ("started_at", "completed_at"))
        record = (*times, job["status"], job["conclusion"])
        # GitHub gives retained jobs new IDs and a new run_attempt but copies the old execution times.
        if times[0] is not None and times[0] < starts[n]:
            mirrors.append((case, n, record))
            continue
        if n in actual[case] or (n < attempt and times[1] is not None and times[1] > starts[n + 1]):
            raise ValueError(f"{case}: ambiguous execution in attempt {n}")
        actual[case][n] = record
    for case, n, record in mirrors:
        if not any(previous < n and observed == record for previous, observed in actual[case].items()):
            raise ValueError(f"{case}: retained job has no matching original execution")

    producers = report_owners(profile, rows)
    latest = {}
    for case, jobs in actual.items():
        if not jobs:
            raise ValueError(f"{case}: missing job")
        n = max(jobs)
        start, end, status, conclusion = jobs[n]
        if status != "completed" or conclusion != "success" or start is None or end is None or start > end:
            raise ValueError(f"{case}: latest execution (attempt {n}) was not successful")
        latest[case] = str(n)
        producers[verdict_name(n, case)] = case

    ids = {}
    for item in read_pages(scratch / "artifacts.json", "artifacts"):
        name = item["name"]
        if name not in producers:
            continue
        case = producers[name]
        if item["workflow_run"]["id"] != run_id or item["workflow_run"]["head_sha"] != head:
            raise ValueError(f"{name}: artifact belongs to a different run or revision")
        start, end, _, _ = actual[case][int(latest[case])]
        created = datetime.fromisoformat(item["created_at"]).replace(microsecond=0)
        if start <= created <= end:
            if any(n != int(latest[case]) and since is not None and until is not None and since <= created <= until
                   for n, (since, until, _, _) in actual[case].items()):
                raise ValueError(f"{name}: artifact creation falls within two executions of {case}")
            if name in ids or item["expired"] is not False or type(item["id"]) != int or item["id"] <= 0:
                raise ValueError(f"{name}: expired, duplicate or invalid artifact for {case} attempt {latest[case]}")
            ids[name] = item["id"]
    if missing := producers.keys() - ids.keys():
        raise ValueError(f"missing artifacts from their latest producer executions: {sorted(missing)}")
    return latest, ids


def case_results(rows, receipts, identity, profile, attempts=None):
    results = {}
    for row in rows:
        case = row["id"]
        try:
            attempt = attempts[case] if attempts is not None else identity["run_attempt"]
            data, _ = cluster.loaded(receipts, verdict_name(attempt, case), "verdict.json")
            if data != {**identity, "run_attempt": attempt, "profile": profile, "case": case, "result": "success"}:
                raise ValueError("wrong run, revision, profile or attempt, or case did not succeed")
        except (OSError, KeyError, ValueError, TypeError, AttributeError) as error:
            results[case] = "failure"
            print(f"{case}: {error}")
        else:
            results[case] = "success"
    return results


def report_jobs(rows, results, phase):
    jobs = {}
    for row in rows:
        if row.get("phase") != phase or "report" not in row:
            continue
        job = row["report"]
        result = results.get(row["id"], "missing")
        if job not in jobs or jobs[job]["result"] == "success":
            jobs[job] = {"result": result}
    return jobs


def required_batches(rows, needs):
    expected = {row["batch"] for row in rows}
    consumers = {
        "guest_assets": {"guest"},
        "maven_seed": {"languages"},
        "network_build": {"network"},
        "gvisor_build": {"gvisor", "installed_gvisor"},
    }
    expected.update(producer for producer, batches in consumers.items() if batches & expected)
    matrix = (*BATCHES, *consumers)
    return {batch: f"expected {status}, got {needs.get(batch, {}).get('result', 'missing')}"
            for batch in matrix
            if needs.get(batch, {}).get("result") != (status := "success" if batch in expected else "skipped")}


def assemble_network(receipts):
    """Keep the historical runtime report schema while checking both independent producers."""
    packets = {"network-ipv4", "egress", "ethernet", "ipv6", "source", "destination"}
    for driver in ("runc", "runsc"):
        source = receipts / f"network-packets-{driver}"
        dest = receipts / f"network-ipv4-{driver}"
        expected = {f"{case}-{driver}.json" for case in packets}
        if driver == "runc":
            expected.add("egress-embedded-runc.json")
        if not source.is_dir() or {p.name for p in source.iterdir()} != expected:
            raise ValueError(f"{driver}: incomplete network packet receipt set")
        for name in expected:
            if (dest / name).exists() or not (source / name).is_file() or (source / name).is_symlink():
                raise ValueError(f"unexpected or duplicate packet evidence: {name}")
            (source / name).rename(dest / name)


def verify(profile, rows, receipts, reports, download, needs, case_attempts=None):
    errors = required_batches(rows, needs)
    for batch, error in errors.items():
        print(f"{batch}: {error}")
    if profile == "pr":
        return not errors
    ident = run_identity()
    revision, run_id, attempt = (ident[key] for key in ("source_commit", "run_id", "run_attempt"))
    cases = case_results(rows, receipts, ident, profile, case_attempts)
    repo = Path(os.environ["GITHUB_WORKSPACE"])

    def stage(name, check):
        artifact = name + "-acceptance-report"
        try:
            report = check()
        except (OSError, subprocess.SubprocessError, ValueError, KeyError, TypeError, AttributeError) as error:
            report = {**ident, "result": "failed", "failures": [str(error)]}
        if case_attempts is not None:
            report["case_attempts"] = case_attempts
        save(reports / (artifact + ".json"), report)
        directory = receipts / artifact
        directory.mkdir()
        save(directory / (artifact + ".json"), report)
        for failure in report["failures"]:
            print(f"{name}: {failure}")
        return report["result"] == "passed"

    def verify_runtime():
        assemble_network(receipts)
        verified = runtime.verify(repo, revision, PurePosixPath(repo.as_posix()), receipts,
                                  report_jobs(rows, cases, "runtime"), download)
        return {**verified, **ident}

    if os.getenv("GITHUB_STEP_SUMMARY"):
        from ci_timing import cache_summary
        cache_summary(receipts)
    passed_runtime = stage("runtime", verify_runtime)
    cluster_jobs = {"m4_evidence": {"result": "success" if passed_runtime else "failure"},
                    **report_jobs(rows, cases, "cluster")}
    passed_cluster = stage("cluster", lambda: cluster.verify(repo, revision, receipts, cluster_jobs,
                                                             download, run_id, attempt))
    passed_release = True
    if profile in {"audit", "release"}:
        release_jobs = {"m5_evidence": {"result": "success" if passed_cluster else "failure"},
                        **report_jobs(rows, cases, "release")}
        host_attempt = case_attempts["host-release"] if case_attempts is not None else attempt
        passed_release = stage("release", lambda: release.verify(repo, revision, receipts, release_jobs, download,
                                                                 run_id, attempt, distribution_attempt=host_attempt,
                                                                 desktop_attempt=case_attempts["desktop-continuation"]
                                                                 if case_attempts else attempt))
    return (not errors and all(status == "success" for status in cases.values())
            and passed_runtime and passed_cluster and passed_release)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=["verdict", "metadata", "pattern", "verify"])
    args = parser.parse_args()
    if args.mode == "metadata":
        collect_metadata(Path(os.environ["CI_EVIDENCE_DIR"]), os.environ["GITHUB_REPOSITORY"],
                         os.environ["GITHUB_RUN_ID"], int(os.environ["GITHUB_RUN_ATTEMPT"]))
        return
    if args.mode == "verdict":
        verdict(Path(os.environ["CI_VERDICT_PATH"]), os.environ["CI_CASE"], os.environ["CI_CASE_RESULT"])
        return
    profile = os.environ["CI_PROFILE"]
    rows = select(profile, json.loads(os.environ["CI_CASES"]), os.environ["CI_SOFTWARE"])
    ident = run_identity()
    case_attempts = None
    if profile in {"weekly", "audit"} and int(ident["run_attempt"]) > 1:
        try:
            case_attempts, ids = retry_artifacts(profile, rows, ident, Path(os.environ["CI_EVIDENCE_DIR"]))
        except (ValueError, OSError, KeyError, TypeError) as error:
            sys.exit(f"Cannot verify the rerun's evidence: {error}")
        if args.mode == "pattern":
            print("Selected case attempts:", json.dumps(case_attempts, sort_keys=True))
            output("artifact-ids", ",".join(str(ids[name]) for name in sorted(ids)))
            return
    if args.mode == "pattern":
        output("pattern", expected_pattern(profile, rows, ident["run_attempt"]))
        return
    scratch = Path(os.environ["CI_EVIDENCE_DIR"])
    receipts, reports = scratch / "receipts", scratch / "reports"
    receipts.mkdir(exist_ok=True)
    reports.mkdir()
    if not verify(profile, rows, receipts, reports, os.environ.get("CI_DOWNLOAD_RESULT", "skipped"),
                  json.loads(os.environ["CI_JOB_RESULTS"]), case_attempts):
        sys.exit("Required CI cases or acceptance receipts did not pass")


if __name__ == "__main__":
    main()
