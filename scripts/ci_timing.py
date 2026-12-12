"""Summarize comparable completed audits. Historical timings never select or skip tests."""
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
import json
import os
from pathlib import Path
from statistics import median
import subprocess


def sec(start, end):
    return max(0, int((datetime.fromisoformat(end) - datetime.fromisoformat(start)).total_seconds()))


def observations(run, jobs):
    rows = []
    for job in jobs:
        if job["conclusion"] not in {"success", "failure", "timed_out"}:
            continue
        duration = sec(job["started_at"], job["completed_at"])
        wait = sec(job["created_at"], job["started_at"]) if job.get("created_at") else None
        rows.append({"case": job["name"].split(" / ")[-1], "duration": duration, "wait": wait,
                     "failed": job["conclusion"] != "success"})
    starts = [row["wait"] for row in rows if row["wait"] is not None]
    return {"id": run["id"], "wall": sec(run["created_at"], run["updated_at"]),
            "runner": sum(row["duration"] for row in rows), "max_wait": max(starts, default=None),
            "failures": sum(row["failed"] for row in rows), "jobs": len(rows), "cases": rows}


def estimates(samples):
    values = defaultdict(list)
    for sample in samples:
        for row in sample["cases"]:
            if not row["failed"] and row["duration"] > 0:
                values[row["case"]].append(row["duration"])
    return {key: median(durations) for key, durations in values.items()}


def api(path):
    raw = subprocess.check_output(["gh", "api", f"repos/{os.environ['GITHUB_REPOSITORY']}/actions/{path}"],
                                  timeout=12, stderr=subprocess.DEVNULL)
    return json.loads(raw)


def measure(run):
    try:
        listing = api(f"runs/{run['id']}/jobs?filter=latest&per_page=100")
        if not listing["jobs"] or listing["total_count"] != len(listing["jobs"]):
            return None
        return observations(run, listing["jobs"])
    except (KeyError, ValueError, OSError, subprocess.SubprocessError):
        return None


def history():
    # Only the trusted default branch's daily full audits are a comparable
    # baseline. Partial PR runs and partial reruns would bias scheduling.
    path = "workflows/stage-acceptance.yml/runs?event=schedule&status=completed&branch=main&per_page=12"
    runs = [r for r in api(path)["workflow_runs"] if r["run_attempt"] == 1
            and r["conclusion"] in ("success", "failure")][:5]
    with ThreadPoolExecutor(max_workers=3) as pool:
        return [row for row in pool.map(measure, runs) if row]


def write_summary(samples, handle):
    print("### Daily full audits, most recent first\n", file=handle)
    print("| Run | Elapsed min | Runner min | Max start delay min | Failed jobs |", file=handle)
    print("|---|---:|---:|---:|---:|", file=handle)
    for row in samples:
        wait = "unknown" if row["max_wait"] is None else f"{row['max_wait']/60:.1f}"
        rate = row["failures"] / max(1, row["jobs"])
        link = f"https://github.com/{os.environ['GITHUB_REPOSITORY']}/actions/runs/{row['id']}"
        print(f"| [{row['id']}]({link}) | {row['wall']/60:.1f} | {row['runner']/60:.1f} | {wait} | "
              f"{row['failures']}/{row['jobs']} ({rate:.1%}) |", file=handle)
    print("\nStart delay includes waiting for prerequisites and available runners.", file=handle)


def cache_summary(receipts):
    counts = defaultdict(lambda: [0, 0])
    for file in receipts.glob("ci-verdict-*/cache-observations.txt"):
        for line in file.read_text(encoding="utf-8").splitlines():
            family, _, result = line.partition(" ")
            if family in ("cargo", "tools") and result in ("true", "false"):
                counts[family][0] += int(result == "true")
                counts[family][1] += 1
    if counts:
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as handle:
            print("### Matrix dependency cache hits\n", file=handle)
            for family, (hits, total) in sorted(counts.items()):
                print(f"- {family}: {hits}/{total} ({hits/total:.1%})", file=handle)
    return dict(counts)


if __name__ == "__main__":
    try:
        samples = history()
        if samples:
            with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as handle:
                write_summary(samples, handle)
            Path(os.environ["CI_TIMINGS"]).write_text(json.dumps(estimates(samples)), encoding="utf-8")
        else:
            print("No complete historical audits available. Using timeout order.")
    except (KeyError, ValueError, OSError, subprocess.SubprocessError):
        print("::warning::Timing history unavailable. Using timeout order.")
