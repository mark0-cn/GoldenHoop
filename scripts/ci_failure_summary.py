"""Write a redacted failure summary without changing any case or gate outcome."""
import argparse
from html import escape
import json
import os
from pathlib import Path
import re
import subprocess


def label(value):
    # Report identifiers only. Guest errors, paths and credentials stay out of Markdown.
    return value if isinstance(value, str) and re.fullmatch(r"[A-Za-z0-9_.-]{1,90}", value) else "unknown"


def receipt_summary(path):
    if path.is_symlink() or not path.is_file() or path.stat().st_size > 8 * 1024 * 1024:
        return None
    try:
        data = json.loads(path.read_bytes())
    except (ValueError, OSError, RecursionError):
        return None
    if not isinstance(data, dict) or data.get("result") in ("success", "passed"):
        return None
    public = data.get("public")
    if not isinstance(public, dict):
        public = {}
    site = public.get("failure_site")
    stage = label(data.get("stage", data.get("failed_step")))
    if stage == "clients":
        receipt = data
        for key in ("installations", "desktop", "clients", "receipt"):
            child = receipt.get(key)
            receipt = child if isinstance(child, dict) else {}
        browser = receipt.get("browser_failure")
        if isinstance(browser, dict) and browser:
            return (f"| `{label(path.name)}` | clients / {label(browser.get('stage'))} | "
                    f"{label(browser.get('reason'))} | public {label(receipt.get('public_cleanup'))}, "
                    f"native {label(receipt.get('native_cleanup'))} |")
    if isinstance(site, list) and site and isinstance(site[-1], dict):
        location = site[-1]
        stage = f"{label(location.get('file'))} / {label(location.get('function'))}"
    exception = public.get("error") or data.get("error")
    kind = label(data.get("failure_type"))
    if kind == "unknown" and isinstance(exception, str):
        kind = label(exception.partition(":")[0])
    cleanup = label(data.get("cleanup", public.get("cleanup")))
    return f"| `{label(path.name)}` | {stage} | {kind} | {cleanup} |"


def summarize_receipts(paths):
    rows = []
    for path in paths:
        row = receipt_summary(path)
        if row:
            rows.append(row)
    if not rows:
        return "No readable failure receipt. Cleanup is unverified."
    return "\n".join(["| Receipt | Stage | Exception | Cleanup |", "|---|---|---|---|", *rows])


def failed_jobs():
    repo, run, attempt = (os.environ[name] for name in
                          ("GITHUB_REPOSITORY", "GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT"))
    url = f"repos/{repo}/actions/runs/{run}/attempts/{attempt}/jobs?per_page=100"
    pages = json.loads(subprocess.check_output(["gh", "api", "--paginate", "--slurp", url], timeout=45))
    lines = [f"### Failed checks for attempt {attempt}", ""]
    for page in pages:
        for job in page["jobs"]:
            if job["conclusion"] not in ("failure", "timed_out", "cancelled"):
                continue
            steps = [step["name"] for step in job["steps"] if step["conclusion"] == "failure"]
            title = escape(job["name"]).replace("|", " ")
            link = f"https://github.com/{repo}/actions/runs/{run}/job/{int(job['id'])}"
            detail = escape(", ".join(steps) or job["conclusion"])
            lines.append(f"- [{title}]({link}) · {detail}")
    lines.extend(["", "Review the job receipts for observed cleanup. Skipped dependants have no result."])
    return "\n".join(lines)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--jobs", action="store_true")
    parser.add_argument("paths", nargs="*", type=Path)
    args = parser.parse_args()
    summary = failed_jobs() if args.jobs else summarize_receipts(args.paths)
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as stream:
        print(summary, file=stream)
