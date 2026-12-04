"""Decide if a finished PR run can merge a weekly Dependabot update.

Only policy from main executes. The proposed Git objects are read as bytes.
"""

import json
import os
from pathlib import Path
import re
import subprocess
from urllib.parse import urlencode

from check import pages_changed
from dependency_diff import routine_change
from verify_pages_gate import GateError, pages, verify_pr_gate


BOT = "dependabot[bot]"
GROUP = "weekly-dependencies"
SHA = re.compile(r"[0-9a-f]{40}")
DIGEST_DEPENDENCIES = {"alpine", "debian", "rust", "ubuntu"}


class Review(ValueError):
    """A maintainer must decide; the normal PR checks remain in force."""


def require(condition, reason):
    if not condition:
        raise Review(reason)


def certified_updates(commits, base, head):
    """Read the flat scalar footer Dependabot emits; unknown formats need review."""
    parent = base
    action_updates = set()
    for entry in commits:
        commit = entry["commit"]
        require((entry.get("author") or {}).get("login") == BOT and
                (entry.get("committer") or {}).get("login") in {BOT, "web-flow"} and
                commit["verification"]["verified"] and commit["verification"]["reason"] == "valid",
                "Not every commit is a verified Dependabot commit")
        require([p["sha"] for p in entry["parents"]] == [parent],
                "The branch needs a Dependabot rebase onto current main")
        parent = entry["sha"]
        _, sep, tail = commit["message"].rpartition("\n---\nupdated-dependencies:\n")
        block, end, _ = tail.partition("\n...\n")
        require(sep and end, "Missing signed dependency metadata")
        items = []
        for line in block.splitlines():
            match = re.fullmatch(r"- dependency-name: ([A-Za-z0-9_./-]+)", line)
            if match:
                items.append({"name": match[1]})
                continue
            field = re.fullmatch(r"  (dependency-version|dependency-type|dependency-group|update-type): (.+)", line)
            require(items and field and field[1] not in items[-1], "Unknown dependency metadata format")
            items[-1][field[1]] = field[2]
        require(items, "No updated dependency identified")
        for item in items:
            name, kind = item["name"], item.get("update-type")
            require(item.get("dependency-group") == GROUP, "Not a scheduled weekly group update")
            if not kind and name in DIGEST_DEPENDENCIES:
                continue  # Digest-only bumps may have no semver; the FROM diff still has to pass.
            require(kind in {"version-update:semver-minor", "version-update:semver-patch"},
                    f"{name}: major or unclassified update")
            action_updates.add(name)
    require(bool(commits) and parent == head, "Incomplete commit list")
    return frozenset(action_updates)


def git(*args):
    return subprocess.check_output(["git", *args])


def inspect_tree(base, head, action_updates):
    require(SHA.fullmatch(base) and SHA.fullmatch(head), "Invalid commit ID")
    # The repository is public. Never check out the candidate, run its filters,
    # load its actions, or use its .gitattributes/textconv to generate a patch.
    git("fetch", "--no-tags", "--depth=1", "origin", base, head)
    diff = git("diff", "--raw", "--no-abbrev", "--no-renames", "--no-ext-diff", "-z", base, head, "--")
    records = diff.rstrip(b"\0").split(b"\0")
    require(diff and len(records) % 2 == 0, "No reviewable changes")
    paths = []
    for header, raw_path in zip(records[::2], records[1::2]):
        match = re.fullmatch(rb":100644 100644 ([0-9a-f]{40}) ([0-9a-f]{40}) M", header)
        require(match, "Files were added, removed, renamed or changed mode")
        path = raw_path.decode("utf-8")
        paths.append(path)
        contents = []
        for oid in match.groups():
            blob = oid.decode("ascii")
            require(int(git("cat-file", "-s", blob)) <= 2_000_000, "File exceeds the policy size limit")
            contents.append(git("cat-file", "blob", blob))
        require(routine_change(path, *contents, action_updates),
                f"Review required for changes in {ascii(path)}")
    return pages_changed(paths)


def api(path):
    return json.loads(subprocess.check_output(["gh", "api", path], encoding="utf-8"))


def decide(run, repo):
    branch, head = run["head_branch"], run["head_sha"]
    require(run["event"] == "pull_request" and run["conclusion"] == "success" and
            run["path"] == ".github/workflows/ci.yml" and run["head_repository"]["full_name"] == repo and
            branch.startswith("dependabot/") and SHA.fullmatch(head), "Not a successful dependency PR run")
    prefix = f"repos/{repo}/pulls"
    query = urlencode({"state": "open", "base": "main", "head": f"{repo.split('/')[0]}:{branch}"})
    pulls = api(f"{prefix}?{query}")
    require(len(pulls) == 1, "The PR is no longer open or uniquely identifiable")
    number = int(pulls[0]["number"])
    pr = api(f"{prefix}/{number}")
    require(pr["state"] == "open" and not pr["draft"] and pr["user"]["login"] == BOT and
            pr["base"]["ref"] == "main" and pr["base"]["repo"]["full_name"] == repo and
            pr["head"]["repo"]["full_name"] == repo and pr["head"]["ref"] == branch and
            pr["head"]["sha"] == head, "The PR is ineligible or the tested head has changed")
    require("maintainer changes" not in (pr.get("body") or "").lower(),
            "Dependabot reports a change of package maintainers")
    require(verify_pr_gate(repo, pr) == (run["id"], run["run_attempt"]),
            "A newer run or attempt superseded this result")
    commits = [c for page in pages(f"{prefix}/{number}/commits") for c in page]
    require(len(commits) == pr["commits"], "Cannot verify every PR commit")
    base = pr["base"]["sha"]
    deploy_pages = inspect_tree(base, head, certified_updates(commits, base, head))
    return number, head, deploy_pages


if __name__ == "__main__":
    run = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_bytes())["workflow_run"]
    try:
        number, head, deploy_pages = decide(run, os.environ["GITHUB_REPOSITORY"])
    except (Review, GateError) as error:
        print(f"No automatic merge: {error}")
    else:
        with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as output:
            print(f"number={number}\nhead={head}\npages={str(deploy_pages).lower()}", file=output)
        print(f"Routine dependency changes verified for #{number} at {head}.")
