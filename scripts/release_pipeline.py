"""Validate a release request and bind acceptance to its CI-created candidate."""
import argparse
import json
import os
import re
import subprocess
import sys
import time

from release_version import REPO, SHA, capture, parse, prepare, require, run, verify_candidate


PREFIX = "release-candidates/"
RUN = r"[1-9][0-9]{0,19}"
BRANCH = re.compile(rf"{PREFIX}v([^/]+)/({RUN})-({RUN})")
ACCEPTANCE = ".github/workflows/stage-acceptance.yml"
RELEASE = ".github/workflows/release-linux.yml"
BOT = "github-actions[bot]"


def api(path):
    return json.loads(capture("gh", "api", f"repos/{REPO}/{path}"))


def tag_revision(version):
    ref = f"refs/tags/v{version}"
    result = capture("git", "ls-remote", "--refs", "origin", ref)
    if not result:
        return None
    revision, name = result.split()
    require(name == ref and SHA.fullmatch(revision), "unexpected remote tag")
    return revision


def require_main(base):
    ref = api("git/ref/heads/main")
    require(ref["ref"] == "refs/heads/main" and ref["object"]["type"] == "commit"
            and ref["object"]["sha"] == base, "main advanced; start Release again from the current main")


def delete_candidate(branch, revision):
    match = BRANCH.fullmatch(branch)
    require(match and SHA.fullmatch(revision), "invalid release candidate ref")
    parse(match[1])
    ref = "refs/heads/" + branch
    actual = capture("git", "ls-remote", "--refs", "origin", ref)
    if actual:
        require(actual.split() == [revision, ref], "refusing to delete a changed candidate")
        run("git", "push", f"--force-with-lease={ref}:{revision}", "origin", ":" + ref)
        require(not capture("git", "ls-remote", "--refs", "origin", ref), "candidate branch still exists")


def start(version, dry_run):
    parse(version)
    require(tag_revision(version) is None, f"v{version} already has a Git tag")
    base = os.environ["GITHUB_SHA"]
    require(SHA.fullmatch(base) and capture("git", "rev-parse", "HEAD") == base, "release checkout changed")
    if not dry_run:
        require_main(base)
        require(not api(f"git/matching-refs/heads/{PREFIX}v{version}/"),
                "this version already has a candidate; inspect its acceptance or promotion run")
    files = prepare(version)
    if dry_run:
        summary(f"v{version}: valid version and synchronized metadata. No acceptance, tag or release created.")
        return
    branch = f"{PREFIX}v{version}/{os.environ['GITHUB_RUN_ID']}-{os.environ['GITHUB_RUN_ATTEMPT']}"
    require(BRANCH.fullmatch(branch), "invalid release run identity")
    run("git", "add", "--", *sorted(path.as_posix() for path in files))
    run("git", "-c", "user.name=Liang", "-c", "user.email=59284400+mark0-cn@users.noreply.github.com",
        "commit", "-m", f"Prepare GoldenHoop v{version}")
    revision = capture("git", "rev-parse", "HEAD")
    ref = "refs/heads/" + branch
    require_main(base)
    run("git", "push", f"--force-with-lease={ref}:", "origin", "HEAD:" + ref)
    try:
        dispatched = capture("gh", "workflow", "run", RELEASE.rsplit("/", 1)[1], "--repo", REPO,
                             "--ref", branch, "-f", f"version={version}")
    except (OSError, subprocess.SubprocessError):
        delete_candidate(branch, revision)
        raise
    if dispatched:
        print(dispatched)
    summary(f"v{version}: acceptance dispatched for commit `{revision}` "
            f"([candidate workflow runs](https://github.com/{REPO}/actions/workflows/"
            f"release-linux.yml?branch={branch})).")


def acceptance_identity(job, run_id):
    revision, branch = job["head_sha"], job["head_branch"]
    # Older candidates ran Acceptance directly; the Release wrapper now calls that same suite.
    require(str(job["id"]) == run_id and job["path"] in (RELEASE, ACCEPTANCE)
            and job["repository"]["full_name"] == REPO == job["head_repository"]["full_name"]
            and job["event"] == "workflow_dispatch" and job["actor"]["login"] == BOT
            and job["display_title"] == "Acceptance: release" and re.fullmatch(RUN, str(job["run_attempt"]))
            and SHA.fullmatch(revision or "") and (match := BRANCH.fullmatch(branch or "")),
            "expected the candidate Acceptance run started by Release")
    version, request_id, attempt = match.groups()
    return version, request_id, attempt, branch, revision, job["run_attempt"], job["path"]


def acceptance_run(run_id, requested, *, wait=False):
    parse(requested)
    require(re.fullmatch(RUN, run_id), "enter the numeric acceptance run ID")
    path = f"actions/runs/{run_id}"
    job = api(path)
    identity = acceptance_identity(job, run_id)
    version, request_id, attempt, branch, revision, _, _ = identity
    require(requested == version, "the requested version does not match this acceptance run")
    origin = api(f"actions/runs/{request_id}/attempts/{attempt}")
    require(str(origin["id"]) == request_id and str(origin["run_attempt"]) == attempt
            and origin["path"] == RELEASE and origin["repository"]["full_name"] == REPO
            and origin["head_repository"]["full_name"] == REPO and origin["event"] == "workflow_dispatch"
            and origin["head_branch"] == "main" and origin["display_title"] == f"Release v{version}"
            and origin["status"] == "completed" and origin["conclusion"] == "success"
            and SHA.fullmatch(origin["head_sha"]), "acceptance has no matching release request on main")
    # The callback is the final acceptance job: it can dispatch us before GitHub marks it complete.
    if wait:
        for _ in range(18):
            if job["status"] != "in_progress":
                break
            time.sleep(5)
            job = api(path)
            require(acceptance_identity(job, run_id) == identity, "acceptance identity or attempt changed while waiting")
    require(job["status"] == "completed" and job["conclusion"], "acceptance has not completed; resume it once complete")
    return version, branch, revision, origin["head_sha"], job["conclusion"] == "success"


def route(run_id, requested, signed):
    require(os.environ["GITHUB_EVENT_NAME"] == "workflow_dispatch", "expected an explicit Release dispatch")
    actor = os.environ["GITHUB_ACTOR"]
    require(actor, "missing Release dispatch actor")
    automatic = actor == BOT
    require(automatic or not actor.endswith("[bot]"), "only the GoldenHoop callback or a user can resume a release")
    hardware = parse(requested)[0][0] >= 1 and "-" not in requested
    require(not signed or (hardware and not automatic),
            "signed NVIDIA evidence is only accepted for a manual stable v1 or later release")
    version, branch, revision, base, passed = acceptance_run(run_id, requested, wait=automatic)
    if not automatic:
        require(passed, "only a successful acceptance run can be resumed manually")
        require(not hardware or signed, "stable v1 and later require signed NVIDIA hardware evidence")
    ready = passed and (not hardware or signed)
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as output:
        output.write(f"version={version}\nbranch={branch}\nrevision={revision}\nbase={base}\n"
                     f"ready={str(ready).lower()}\nfailed={str(not passed).lower()}\n")
    if not passed:
        summary("Release acceptance failed. No tag or package publication was started.")
    elif not ready:
        summary(f"v{version} passed automated acceptance. Submit signed NVIDIA hardware evidence "
                f"to Release with version `{version}` and Acceptance run ID `{run_id}`.")


def summary(message):
    print(message)
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as target:
        target.write(message + "\n")


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("command", choices=("start", "route", "verify", "cleanup"))
    args = cli.parse_args()
    try:
        require(os.environ["GITHUB_REPOSITORY"] == REPO, "not the GoldenHoop release repository")
        require(os.environ["GITHUB_REF"] == "refs/heads/main", "run Release on main")
        if args.command == "start":
            start(os.environ["RELEASE_VERSION"], os.environ["RELEASE_DRY_RUN"] == "true")
        elif args.command == "route":
            route(os.environ["RELEASE_STAGE_RUN"], os.environ.get("RELEASE_VERSION", ""),
                  os.environ.get("RELEASE_HAS_EVIDENCE") == "true")
        elif args.command == "verify":
            base = os.environ["RELEASE_BASE"]
            approval = os.environ["GITHUB_SHA"]
            require(SHA.fullmatch(base) and SHA.fullmatch(approval), "invalid release base or approval revision")
            run("git", "merge-base", "--is-ancestor", base, approval)
            run("git", "switch", "--detach", base)
            verify_candidate(os.environ["RELEASE_VERSION"], os.environ["RELEASE_REVISION"], base)
        else:
            version, revision = os.environ["RELEASE_VERSION"], os.environ["RELEASE_REVISION"]
            parse(version)
            tag = tag_revision(version)
            if os.environ["RELEASE_PUBLISHED"] == "true" or tag != revision:
                delete_candidate(os.environ["RELEASE_BRANCH"], revision)
            else:
                summary("The tag already points to this candidate. Keep the branch for retrying the original promotion run.")
    except (ValueError, KeyError, OSError, subprocess.SubprocessError) as error:
        cli.exit(1, f"Release refused: {error}\n")


if __name__ == "__main__":
    main()
