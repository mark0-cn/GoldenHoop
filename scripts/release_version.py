"""Verify release metadata or prepare it from one version number."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import tomllib


ROOT = Path(__file__).resolve().parents[1]
REPO = "mark0-cn/GoldenHoop"
VERSION = re.compile(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:-(alpha|beta|rc)\.([1-9][0-9]*))?")
QUALIFIERS = {"alpha": (0, "a"), "beta": (1, "b"), "rc": (2, "rc"), None: (3, "")}
CATALOG = Path("packaging/releases.json")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def parse(version):
    match = VERSION.fullmatch(version)
    require(match, f"unsupported version: {version}")
    major, minor, patch, label, number = match.groups()
    sequence, qualifier = QUALIFIERS[label]
    return (int(major), int(minor), int(patch), sequence, int(number or 0)), (
        f"{major}.{minor}.{patch}{qualifier}{number or ''}"
    )


def read(path):
    return (ROOT / path).read_text(encoding="utf-8")


def write(path, content):
    (ROOT / path).write_text(content, encoding="utf-8", newline="\n")


def run(*args, capture=False, **kwargs):
    return subprocess.run(args, cwd=ROOT, check=True, text=True, encoding="utf-8",
                          stdout=subprocess.PIPE if capture else None, timeout=120, **kwargs)


def capture(*args):
    return run(*args, capture=True).stdout.strip()


def assert_record(record, source_only):
    require(re.fullmatch(r"[a-f0-9]{40}", record["source_commit"]), "invalid baseline source revision")
    if source_only:
        require(set(record) == {"version", "source_commit"}, "retired baselines must contain only source metadata")
    else:
        require(re.fullmatch(r"[a-f0-9]{64}", record["manifest_sha256"]),
                "invalid published manifest checksum")
    return parse(record["version"])[0]


def check(eligible=False):
    workspace = tomllib.loads(read("Cargo.toml"))["workspace"]
    version = workspace["package"]["version"]
    order, python_version = parse(version)
    require(tomllib.loads(read("sdk/python/pyproject.toml"))["project"]["version"] == python_version,
            "Python and workspace versions differ")
    require(json.loads(read("spec/domain.openapi.json"))["info"]["version"] == version,
            "OpenAPI and workspace versions differ")
    require(all(dep["version"] == "=" + version for dep in workspace["dependencies"].values()
                if isinstance(dep, dict) and "path" in dep and "version" in dep),
            "an internal dependency does not pin the workspace version")
    packages = [tomllib.loads(read(Path(member) / "Cargo.toml"))["package"] for member in workspace["members"]]
    inherited = {package["name"] for package in packages if package["version"] == {"workspace": True}}
    # The image builder has a persistent on-disk tool version of its own.
    locked_versions = {package["name"]: version if package["name"] in inherited else package["version"]
                       for package in packages}
    lock = tomllib.loads(read("Cargo.lock"))["package"]
    owned = [item for item in lock if item["name"] in locked_versions and "source" not in item]
    require(len(owned) == len(locked_versions)
            and {item["name"]: item["version"] for item in owned} == locked_versions,
            "workspace package entries in Cargo.lock do not match Cargo.toml")
    catalog = json.loads(read(CATALOG))
    known = [assert_record(record, source_only) for section, source_only in (("retired", True), ("published", False))
             for record in catalog[section]]
    require(len(known) == len(set(known)), "duplicate release catalog version")
    require((ROOT / "docs/releases" / f"{version}.md").is_file(), "missing release notes")
    if eligible:
        require(all(order > previous for previous in known), "candidate version has already been published or retired")
    return version, inherited, catalog


def record_latest_release(catalog, target):
    """Record the latest public SDK baseline without trusting an unverified download."""
    pages = json.loads(capture("gh", "api", "--paginate", "--slurp", f"repos/{REPO}/releases?per_page=100"))
    releases = [item["tag_name"][1:] for page in pages for item in page if not item["draft"]
                and item["tag_name"].startswith("v") and VERSION.fullmatch(item["tag_name"][1:])]
    if not releases:
        return
    version = max(releases, key=lambda item: parse(item)[0])
    require(parse(target)[0] > parse(version)[0], "new version must be greater than the latest GitHub release")
    require(version not in {entry["version"] for entry in catalog["retired"]}, "a withdrawn tag was recreated")
    tag = "v" + version
    ref = json.loads(capture("gh", "api", f"repos/{REPO}/git/ref/tags/{tag}"))
    revision = ref["object"]["sha"]
    require(ref["ref"] == "refs/tags/" + tag and ref["object"]["type"] == "commit"
            and re.fullmatch(r"[a-f0-9]{40}", revision), "unexpected SDK baseline tag")
    run("git", "merge-base", "--is-ancestor", revision, "HEAD")
    with tempfile.TemporaryDirectory(prefix="goldenhoop-release-catalog-") as scratch:
        manifest = Path(scratch) / "GOLDENHOOP-RELEASE.json"
        run("gh", "release", "download", tag, "--repo", REPO, "--pattern", manifest.name, "--output", str(manifest))
        run("gh", "attestation", "verify", str(manifest), "--repo", REPO,
            "--signer-workflow", f"{REPO}/.github/workflows/release-linux.yml",
            "--source-ref", "refs/heads/main", "--source-digest", revision)
        raw = manifest.read_bytes()
        identity = json.loads(raw)
        require((identity["format"], identity["repository"], identity["version"], identity["tag"],
                 identity["source_commit"]) == (2, REPO, version, tag, revision), "SDK baseline identity differs")
        record = {"version": version, "source_commit": revision, "manifest_sha256": hashlib.sha256(raw).hexdigest()}
    existing = [row for row in catalog["published"] if row["version"] == version]
    require(not existing or existing == [record], "published SDK baseline changed")
    if not existing:
        catalog["published"].append(record)
        catalog["published"].sort(key=lambda row: parse(row["version"])[0])


def replace_once(content, before, after):
    require(content.count(before) == 1, f"expected one {before!r} field")
    return content.replace(before, after, 1)


def edits(current, version, names, catalog):
    rust = read("Cargo.toml")
    new_rust = replace_once(rust, f'\nversion = "{current}"\n', f'\nversion = "{version}"\n')
    new_rust = new_rust.replace(f'version = "={current}", path = "crates/', f'version = "={version}", path = "crates/')
    lock = read("Cargo.lock").split("\n[[package]]\n")
    for index, section in enumerate(lock[1:], 1):
        package = tomllib.loads(section)
        if package["name"] in names and "source" not in package:
            lock[index] = replace_once(section, f'\nversion = "{current}"\n', f'\nversion = "{version}"\n')
    python = read("sdk/python/pyproject.toml")
    spec = read("spec/domain.openapi.json")
    updates = {
        Path("Cargo.toml"): new_rust,
        Path("Cargo.lock"): "\n[[package]]\n".join(lock),
        Path("sdk/python/pyproject.toml"): replace_once(
            python, f'\nversion = "{parse(current)[1]}"\n', f'\nversion = "{parse(version)[1]}"\n'
        ),
        Path("spec/domain.openapi.json"): replace_once(spec, f'"version": "{current}"', f'"version": "{version}"'),
        CATALOG: json.dumps(catalog, indent=2) + "\n",
    }
    notes = Path("docs/releases") / f"{version}.md"
    if not (ROOT / notes).exists():
        prior = max(catalog["published"] + catalog["retired"], key=lambda row: parse(row["version"])[0])
        commits = capture("git", "log", "--first-parent", "--no-merges", "-n", "25",
                          "--format=%s", f"{prior['source_commit']}..HEAD").splitlines()
        summary = "\n".join("- " + message.replace("<", "&lt;").replace(">", "&gt;") for message in commits)
        updates[notes] = (f"# GoldenHoop {version}\n\n"
                          "[Quickstart](../quickstart.md) · [Tested configurations](../runtime-capabilities.md)\n"
                          + (f"\n## Changes\n\n{summary}\n" if summary else ""))
    return {path: update for path, update in updates.items() if not (ROOT / path).exists() or read(path) != update}


def prepare(version, pr):
    current, names, catalog = check()
    require(parse(version)[0] > max(parse(v)[0] for v in [current] + [
        entry["version"] for section in ("retired", "published") for entry in catalog[section]
    ]), "new version must be greater than the workspace and catalog versions")
    require(not capture("git", "status", "--porcelain"), "prepare the release in a clean checkout")
    if pr:
        require(capture("git", "branch", "--show-current") == "main", "prepare the release PR from main")
        official = {f"https://github.com/{REPO.lower()}", f"git@github.com:{REPO.lower()}",
                    f"ssh://git@github.com/{REPO.lower()}"}
        require(capture("git", "remote", "get-url", "origin").lower().removesuffix(".git") in official,
                "origin must be the GoldenHoop GitHub repository")
        run("git", "fetch", "--no-tags", "origin", "main")
        require(capture("git", "rev-parse", "HEAD") == capture("git", "rev-parse", "FETCH_HEAD"),
                "local main differs from the GitHub branch")
    record_latest_release(catalog, version)
    updates = edits(current, version, names, catalog)
    branch = f"release/v{version}"
    if pr:
        require(not capture("git", "ls-remote", "--heads", "origin", "refs/heads/" + branch),
                "a release branch for this version already exists")
        run("git", "switch", "-c", branch)
    for path, update in updates.items():
        write(path, update)
    check(eligible=True)
    run("git", "diff", "--check")
    print(f"Prepared v{version}: " + ", ".join(str(path) for path in updates))
    if pr:
        run("git", "add", "--", *map(str, updates))
        title = f"Prepare GoldenHoop v{version}"
        run("git", "commit", "-m", title)
        run("git", "push", "-u", "origin", branch)
        run("gh", "pr", "create", "--repo", REPO, "--base", "main", "--head", branch, "--title", title,
            "--body-file", "-", input="Synchronizes the Rust workspace, SDK, API version and release notes.\n"
                                     "Merge after the PR gate passes; publication is a separate CI dispatch.\n")


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    modes = cli.add_subparsers(dest="mode", required=True)
    verify = modes.add_parser("check")
    verify.add_argument("--eligible", action="store_true")
    bump = modes.add_parser("prepare")
    bump.add_argument("version")
    bump.add_argument("--pr", action="store_true", help="also open a release preparation pull request")
    args = cli.parse_args()
    try:
        if args.mode == "check":
            version, _, _ = check(args.eligible)
            print(version)
        else:
            prepare(args.version, args.pr)
    except (ValueError, OSError, KeyError, subprocess.SubprocessError) as error:
        cli.exit(1, f"Release version refused: {error}\n")


if __name__ == "__main__":
    main()
