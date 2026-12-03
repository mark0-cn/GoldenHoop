"""Build the Pages input from manual main runs, not from branch or release artifacts."""

import hashlib
import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time
from datetime import datetime, timedelta, timezone
from itertools import chain
from zipfile import ZipFile


LIMIT = 12
MAX_BYTES = 48 * 1024 * 1024
NAMES = {"report.json", "api.svg", "worker.svg"}
RUN_TITLE = re.compile(r"Sandbox benchmark / baseline / (?:off|burst|steady|agent)")


def api(path, *, binary=False):
    for delay in (1, 3, 7, 0):
        result = subprocess.run(["gh", "api", path], capture_output=True, timeout=120)
        if result.returncode == 0:
            return result.stdout if binary else json.loads(result.stdout)
        message = result.stderr.decode(errors="replace").strip()
        if not delay or not re.search(r"HTTP (?:429|50[0234])|timed out|connection reset|unexpected EOF", message, re.I):
            raise RuntimeError(message)
        time.sleep(delay)


def items(path, key, get):
    sep = "&" if "?" in path else "?"
    for page in range(1, 1001):
        rows = get(f"{path}{sep}per_page=50&page={page}")[key]
        yield from rows
        if len(rows) < 50:
            return
    raise ValueError("Actions pagination did not terminate")


def eligible(run, repo):
    return (run["path"] == ".github/workflows/ci.yml" and run["event"] == "workflow_dispatch"
            and run["head_branch"] == "main" and run["head_repository"]["full_name"].lower() == repo.lower()
            and RUN_TITLE.fullmatch(run["display_title"]) and run["status"] in {"completed", "in_progress"}
            and (run["status"] != "completed" or run["conclusion"] == "success"))


def read_archive(blob, artifact, repo, run, attempt):
    from benchmark_report import validate_published

    if (len(blob) > MAX_BYTES or len(blob) != artifact["size_in_bytes"]
            or artifact.get("digest") != "sha256:" + hashlib.sha256(blob).hexdigest()):
        raise ValueError(f"Invalid size or digest for artifact {artifact['id']}")
    with ZipFile(io.BytesIO(blob)) as archive:
        names = archive.namelist()
        if (len(names) != len(set(names)) or not set(names) <= NAMES or "report.json" not in names
                or sum(entry.file_size for entry in archive.infolist()) > MAX_BYTES):
            raise ValueError("Unexpected benchmark archive contents")
        files = {name: archive.read(name) for name in names}
    report = json.loads(files["report.json"])
    validate_published(report, run["id"], attempt, run["head_sha"])
    if (report["repository"].lower() != repo.lower() or report["event"] != "workflow_dispatch"
            or report["ref"] != "refs/heads/main"
            or report["profiling"]["scenario"] != run["display_title"].rsplit(" / ", 1)[-1]):
        raise ValueError("Report does not match its GitHub workflow")
    return files


def fetch(repo, destination, *, current=None, get=api, now=None):
    destination.mkdir(exist_ok=False, parents=True)
    since = (now or datetime.now(timezone.utc)) - timedelta(days=90)
    base = f"repos/{repo}/actions"
    # GitHub can rerun a job up to 30 days after the original run was created.
    # Age and order by the *measurement*, not the dispatch (a long baseline can finish later).
    created = (since - timedelta(days=31)).date()
    query = f"{base}/workflows/ci.yml/runs?event=workflow_dispatch&branch=main&created=%3E%3D{created}"
    runs = items(query, "workflow_runs", get)
    if current:
        this = get(f"{base}/runs/{current[0]}")
        if not eligible(this, repo) or (this["id"], this["run_attempt"], this["head_sha"]) != current:
            raise ValueError("Unexpected provenance for the requesting baseline")
        runs = chain([this], runs)
    seen, candidates = set(), []
    for run in runs:
        rid = run["id"]
        if rid in seen or not eligible(run, repo):
            continue
        seen.add(rid)
        required = current is not None and current[0] == rid
        # A rerun of only the publishing job retains the successful measurement
        # from its original attempt. A failed rerun of the measurement never borrows it.
        jobs = [job for job in items(f"{base}/runs/{rid}/jobs?filter=latest", "jobs", get)
                if job["name"] == "Measure the sandbox"]
        if len(jobs) != 1 or jobs[0]["status"] != "completed" or jobs[0]["conclusion"] != "success":
            if required:
                raise ValueError(f"No successful measurement in run {rid}")
            continue
        job = jobs[0]
        attempt = job["run_attempt"]
        if job["head_sha"] != run["head_sha"] or not 1 <= attempt <= run["run_attempt"]:
            raise ValueError(f"Unexpected measurement identity for run {rid}")
        finished = datetime.fromisoformat(job["completed_at"].replace("Z", "+00:00"))
        if finished >= since:
            candidates.append((finished, rid, attempt, required, run))
    saved = 0
    for _, rid, attempt, required, run in sorted(candidates, reverse=True):
        name = f"benchmark-baseline-{rid}-{attempt}"
        matches = [a for a in items(f"{base}/runs/{rid}/artifacts", "artifacts", get)
                   if a["name"] == name and not a["expired"]]
        if not matches and not required:
            continue  # Retention may be shorter under an organization policy.
        if len(matches) != 1 or not 0 < matches[0]["size_in_bytes"] <= MAX_BYTES:
            raise ValueError(f"Missing or invalid artifact: {name}")
        artifact, = matches
        blob = get(f"{base}/artifacts/{artifact['id']}/zip", binary=True)
        files = read_archive(blob, artifact, repo, run, attempt)
        target = destination / f"{rid}-{attempt}"
        target.mkdir()
        for filename, content in files.items():
            (target / filename).write_bytes(content)
        saved += 1
        if saved == LIMIT:
            break
    return saved


if __name__ == "__main__":
    env = os.environ
    current = ((int(env["GITHUB_RUN_ID"]), int(env["GITHUB_RUN_ATTEMPT"]), env["GITHUB_SHA"])
               if env["GITHUB_EVENT_NAME"] == "workflow_dispatch" else None)
    print(f"Read {fetch(env['GITHUB_REPOSITORY'], Path(sys.argv[1]), current=current)} trusted baseline(s).")
