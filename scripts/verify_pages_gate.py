"""Verify the merged main PR's CI gate before deploying its Pages artifact."""

import json
import os
import subprocess
import sys
import time


class GateError(Exception):
    pass


class Pending(GateError):
    pass


def pages(endpoint):
    separator = "&" if "?" in endpoint else "?"
    # Jobs include every step. A full acceptance run can exceed GitHub's
    # response budget at 100 jobs per page, even after a successful run.
    jobs = endpoint.partition("?")[0].endswith("/jobs")
    size = 50 if jobs else 100
    output = subprocess.check_output(
        ["gh", "api", "--paginate", "--slurp", f"{endpoint}{separator}per_page={size}"],
        encoding="utf-8",
    )
    result = json.loads(output)
    if jobs:
        verify_job_pages(result)
    return result


def verify_job_pages(result):
    """Require complete, non-overlapping evidence for one workflow attempt."""
    if not isinstance(result, list) or not result:
        raise GateError("Missing workflow job pages")
    seen = set()
    expected = None
    for page in result:
        if not isinstance(page, dict) or not isinstance(page.get("jobs"), list):
            raise GateError("Invalid workflow job page")
        count = page.get("total_count")
        if type(count) is not int or count < 0 or (expected is not None and count != expected):
            raise GateError("Invalid or inconsistent workflow job count")
        expected = count
        for job in page["jobs"]:
            job_id = job.get("id") if isinstance(job, dict) else None
            if type(job_id) is not int or job_id <= 0 or job_id in seen:
                raise GateError("Invalid or duplicate workflow job ID")
            seen.add(job_id)
    if len(seen) != expected:
        raise GateError(f"Expected {expected} workflow jobs, received {len(seen)}")


def verify(repo, sha, get=pages):
    api = f"repos/{repo}"
    pulls = [
        pr for page in get(f"{api}/commits/{sha}/pulls") for pr in page
        if pr["merged_at"] and pr["merge_commit_sha"] == sha
        and pr["base"]["ref"] == "main"
        and pr["base"]["repo"]["full_name"].lower() == repo.lower()
    ]
    if len(pulls) != 1:
        raise GateError(f"{sha} must be the merge result of exactly one PR into main")
    pr, = pulls
    run_id, attempt = verify_pr_gate(repo, pr, get)
    return (f"Verified PR #{pr['number']} at {pr['head']['sha']}, CI run {run_id} "
            f"attempt {attempt}, for main commit {sha}.")


def verify_pr_gate(repo, pr, get=pages):
    """Return the latest passing ci.yml run and attempt for this PR head."""
    api = f"repos/{repo}"
    number, head = pr["number"], pr["head"]["sha"]
    runs_url = f"{api}/actions/workflows/ci.yml/runs?event=pull_request&head_sha={head}"
    runs = [
        run for page in get(runs_url)
        for run in page["workflow_runs"]
        if run["event"] == "pull_request" and run["head_sha"] == head
        and run["head_branch"] == pr["head"]["ref"]
        and (not run["pull_requests"] or any(link["number"] == number for link in run["pull_requests"]))
    ]
    if not runs:
        raise GateError(f"No ci.yml PR run for #{number} at {head}")

    # Never fall back to an older green run while its replacement is pending or red.
    run = max(runs, key=lambda item: item["run_number"])
    run_id, attempt = run["id"], run["run_attempt"]
    if run["status"] != "completed":
        raise Pending(f"PR #{number} run {run_id}, attempt {attempt}, is {run['status']}")
    if run["conclusion"] != "success":
        raise GateError(f"PR #{number} run {run_id}, attempt {attempt}, ended with {run['conclusion']}")
    jobs = [
        job for page in get(f"{api}/actions/runs/{run_id}/attempts/{attempt}/jobs")
        for job in page["jobs"] if job["name"] == "GoldenHoop PR gate"
    ]
    if (len(jobs) != 1 or jobs[0]["head_sha"] != head or
            (jobs[0]["status"], jobs[0]["conclusion"]) != ("completed", "success")):
        raise GateError(f"Run {run_id}, attempt {attempt}, has no successful GoldenHoop PR gate for {head}")

    # GitHub can clear pull_requests after branch deletion. The gate step records
    # the event's PR number, so another PR using the same commit cannot count.
    if not run["pull_requests"] and not any(
        step["name"] == f"Require every applicable check for PR #{number}"
        and step["conclusion"] == "success" for step in jobs[0]["steps"]
    ):
        raise GateError(f"Run {run_id} cannot be attributed to PR #{number}")
    return run_id, attempt


def main():
    # Auto-merge may land between the gate finishing and GitHub finalizing the run.
    for delay in (2, 4, 8, 16, 0):
        try:
            revision = sys.argv[1] if len(sys.argv) == 2 else os.environ["GITHUB_SHA"]
            print(verify(os.environ["GITHUB_REPOSITORY"], revision))
            return
        except Pending as error:
            if not delay:
                raise
            print(f"{error}; checking again in {delay}s", flush=True)
            time.sleep(delay)


if __name__ == "__main__":
    try:
        main()
    except (GateError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
