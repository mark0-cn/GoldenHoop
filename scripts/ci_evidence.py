"""Bind the consolidated matrix to the existing acceptance report schemas."""

import argparse
import json
import os
from pathlib import Path, PurePosixPath
import subprocess
import sys

from ci_plan import BATCHES, output, select

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tests"))
import m4_stage_report as runtime
import m5_stage_report as cluster
import m6_stage_report as release
from release_distribution import ARTIFACT as DISTRIBUTION


def save(path, data):
    with path.open("x", encoding="utf-8", newline="\n") as file:
        json.dump(data, file, indent=2, sort_keys=True)
        file.write("\n")


def run_identity():
    return dict(source_commit=os.environ["GITHUB_SHA"], run_id=os.environ["GITHUB_RUN_ID"],
                run_attempt=os.environ["GITHUB_RUN_ATTEMPT"])


def verdict(path, case, result):
    save(path, {**run_identity(), "case": case, "result": result})


def verdict_name(attempt, case):
    return f"ci-verdict-{attempt}-{case}"


def expected_pattern(profile, rows, attempt):
    names = {receipt.artifact for items in runtime.REPORTS.values() for receipt in items}
    names.update(artifact for artifact, _, _ in cluster.RECEIPTS.values())
    if profile in {"audit", "release"}:
        generated = {"runtime-acceptance-report", "cluster-acceptance-report"}
        names.update({artifact for artifact, _, _ in release.REPORTS.values()} - generated)
        names.update({f"{release.HOST}-candidate", f"{release.KUBE}-candidate", DISTRIBUTION})
    names.update(verdict_name(attempt, row["id"]) for row in rows)
    return "@(" + "|".join(sorted(names)) + ")"


def case_results(rows, receipts, identity):
    results = {}
    for row in rows:
        case = row["id"]
        try:
            data, _ = cluster.loaded(receipts, verdict_name(identity["run_attempt"], case), "verdict.json")
            if data != {**identity, "case": case, "result": "success"}:
                raise ValueError("wrong revision/attempt or case did not succeed")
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
    if "guest" in expected:
        expected.add("guest_assets")
    matrix = (*BATCHES, "guest_assets")
    return {batch: f"expected {status}, got {needs.get(batch, {}).get('result', 'missing')}"
            for batch in matrix
            if needs.get(batch, {}).get("result") != (status := "success" if batch in expected else "skipped")}


def verify(profile, rows, receipts, reports, download, needs):
    errors = required_batches(rows, needs)
    for batch, error in errors.items():
        print(f"{batch}: {error}")
    if profile == "pr":
        return not errors
    ident = run_identity()
    revision, run_id, attempt = (ident[key] for key in ("source_commit", "run_id", "run_attempt"))
    cases = case_results(rows, receipts, ident)
    repo = Path(os.environ["GITHUB_WORKSPACE"])

    def stage(name, check):
        artifact = name + "-acceptance-report"
        try:
            report = check()
        except (OSError, subprocess.SubprocessError, ValueError, KeyError, TypeError, AttributeError) as error:
            report = {**ident, "result": "failed", "failures": [str(error)]}
        save(reports / (artifact + ".json"), report)
        directory = receipts / artifact
        directory.mkdir()
        save(directory / (artifact + ".json"), report)
        for failure in report["failures"]:
            print(f"{name}: {failure}")
        return report["result"] == "passed"

    passed_runtime = stage("runtime", lambda: {
        **runtime.verify(repo, revision, PurePosixPath(repo.as_posix()), receipts,
                         report_jobs(rows, cases, "runtime"), download), **ident})
    cluster_jobs = {"m4_evidence": {"result": "success" if passed_runtime else "failure"},
                    **report_jobs(rows, cases, "cluster")}
    passed_cluster = stage("cluster", lambda: cluster.verify(repo, revision, receipts, cluster_jobs,
                                                             download, run_id, attempt))
    passed_release = True
    if profile in {"audit", "release"}:
        release_jobs = {"m5_evidence": {"result": "success" if passed_cluster else "failure"},
                        **report_jobs(rows, cases, "release")}
        passed_release = stage("release", lambda: release.verify(repo, revision, receipts, release_jobs,
                                                                 download, run_id, attempt))
    return (not errors and all(status == "success" for status in cases.values())
            and passed_runtime and passed_cluster and passed_release)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=["verdict", "pattern", "verify"])
    args = parser.parse_args()
    if args.mode == "verdict":
        verdict(Path(os.environ["CI_VERDICT_PATH"]), os.environ["CI_CASE"], os.environ["CI_CASE_RESULT"])
        return
    profile = os.environ["CI_PROFILE"]
    rows = select(profile, json.loads(os.environ["CI_CASES"]), os.environ["CI_SOFTWARE"])
    if args.mode == "pattern":
        output("pattern", expected_pattern(profile, rows, os.environ["GITHUB_RUN_ATTEMPT"]))
        return
    scratch = Path(os.environ["CI_EVIDENCE_DIR"])
    receipts, reports = scratch / "receipts", scratch / "reports"
    receipts.mkdir(exist_ok=True)
    reports.mkdir()
    if not verify(profile, rows, receipts, reports, os.environ.get("CI_DOWNLOAD_RESULT", "skipped"),
                  json.loads(os.environ["CI_JOB_RESULTS"])):
        sys.exit("Required CI cases or acceptance receipts did not pass")


if __name__ == "__main__":
    main()
