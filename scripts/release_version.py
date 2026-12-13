"""Verify release metadata or prepare it from one version number."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tempfile
import tomllib


ROOT = Path(__file__).resolve().parents[1]
REPO = "mark0-cn/GoldenHoop"
VERSION = re.compile(r"(0|[1-9][0-9]{0,19})\.(0|[1-9][0-9]{0,19})\.(0|[1-9][0-9]{0,19})(?:-(alpha|beta|rc)\.([1-9][0-9]{0,19}))?")
QUALIFIERS = {"alpha": (0, "a"), "beta": (1, "b"), "rc": (2, "rc"), None: (3, "")}
CATALOG = Path("packaging/releases.json")
SHA = re.compile(r"[a-f0-9]{40}")
SIGNER = f"{REPO}/.github/workflows/release-linux.yml"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def parse(version):
    match = VERSION.fullmatch(version)
    require(match, "enter X.Y.Z or X.Y.Z-alpha.N, -beta.N or -rc.N without v, spaces or leading zeros (N >= 1)")
    major, minor, patch, label, number = match.groups()
    sequence, qualifier = QUALIFIERS[label]
    parts = tuple(map(int, (major, minor, patch, number or "0")))
    require(all(part < 2**64 for part in parts), "version components must fit an unsigned 64-bit integer")
    return (*parts[:3], sequence, parts[3]), (
        f"{major}.{minor}.{patch}{qualifier}{number or ''}"
    )


def read(path):
    return (ROOT / path).read_text(encoding="utf-8")


def write(path, content):
    destination = ROOT / path
    destination.parent.mkdir(parents=True, exist_ok=True)
    destination.write_text(content, encoding="utf-8", newline="\n")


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
    if (ROOT / "sdk/typescript/package.json").is_file():
        node_lock = json.loads(read("sdk/typescript/package-lock.json"))
        require(json.loads(read("sdk/typescript/package.json"))["version"] == version
                and node_lock["version"] == version and node_lock["packages"][""]["version"] == version,
                "TypeScript and workspace versions differ")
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
    if eligible:
        require(all(order > previous for previous in known), "candidate version has already been published or retired")
        require((ROOT / "docs/releases" / f"{version}.md").is_file(), "missing release notes")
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
    with tempfile.TemporaryDirectory(prefix="goldenhoop-release-catalog-") as scratch:
        manifest = Path(scratch) / "GOLDENHOOP-RELEASE.json"
        run("gh", "release", "download", tag, "--repo", REPO, "--pattern", manifest.name, "--output", str(manifest))
        raw = manifest.read_bytes()
        identity = json.loads(raw)
        require(identity["format"] in (2, 3, 4, 5, 6, 7)
                and (identity["repository"], identity["version"], identity["tag"], identity["source_commit"])
                == (REPO, version, tag, revision), "SDK baseline identity differs")
        base = identity.get("base_commit", revision)
        approval = identity.get("approval_commit", base)
        require(SHA.fullmatch(base) and SHA.fullmatch(approval), "invalid SDK baseline base or approval revision")
        run("gh", "attestation", "verify", str(manifest), "--repo", REPO,
            "--signer-workflow", SIGNER, "--signer-digest", approval,
            "--source-ref", "refs/heads/main", "--source-digest", approval)
        if "base_commit" in identity:
            require(capture("git", "rev-list", "--parents", "-n1", revision).split() == [revision, base],
                    "SDK baseline is not a direct release commit")
            run("git", "merge-base", "--is-ancestor", base, approval)
        run("git", "merge-base", "--is-ancestor", base, "HEAD")
        record = {"version": version, "source_commit": revision, "manifest_sha256": hashlib.sha256(raw).hexdigest()}
        if identity["format"] >= 6:
            require(f"goldenhoop-client-{version}.tgz" in identity["files"], "missing prior Node package")
            record["typescript"] = True
    existing = [row for row in catalog["published"] if row["version"] == version]
    require(not existing or existing == [record], "published SDK baseline changed")
    if not existing:
        catalog["published"].append(record)
        catalog["published"].sort(key=lambda row: parse(row["version"])[0])


def replace_once(content, before, after):
    require(content.count(before) == 1, f"expected one {before!r} field")
    return content.replace(before, after, 1)


def release_notes(version, since):
    from sync_docs import DOWNLOAD, parse as parse_snippets

    # Keep the downloadable command identical to the one exercised by the
    # documentation tests. Only the release tag changes during promotion.
    guide = Path(__file__).resolve().parents[1] / DOWNLOAD
    _, snippets = parse_snippets(DOWNLOAD, guide.read_text(encoding="utf-8"))
    install, count = re.subn(r"^release_tag=v[0-9][a-z0-9.-]*$", f"release_tag=v{version}",
                             snippets["install-release"].fenced, flags=re.MULTILINE)
    require(count == 1, "the download guide must pin exactly one installer release")
    # First-parent history has one entry per merge and excludes the feature branch's commits.
    history = capture("git", "log", "--first-parent", "-z",
                      "--format=%P%n%s%n%b", f"{since}..HEAD")
    changes = []
    for record in history.split("\0"):
        if not record:
            continue
        parents, subject, body = record.split("\n", 2)
        pull = re.fullmatch(r"Merge pull request #(\d+) from .+", subject)
        if pull and len(parents.split()) > 1 and body.strip():
            title = body.strip().splitlines()[0]
            reference = f"(#{pull[1]})"
            subject = title if title.endswith(reference) else f"{title} {reference}"
        changes.append("- " + subject.replace("<", "&lt;").replace(">", "&gt;"))
    docs = f"https://github.com/{REPO}/blob/v{version}/docs"
    download = f"https://github.com/{REPO}/releases/download/v{version}"
    comparison = f"https://github.com/{REPO}/compare/{since}...v{version}"
    # Bound the rendered notes without silently truncating the history.
    if sum(len(line.encode("utf-8")) + 1 for line in changes) > 55_000:
        changes = changes[:25] + [f"- [Full change log]({comparison})"]
    return (f"# GoldenHoop {version}\n\n"
            f"[Quickstart]({docs}/quickstart.md) · [Tested configurations]({docs}/runtime-capabilities.md)\n"
            f"\n## Install on Linux x86-64\n\n"
            f"[Downloads]({docs}/download.md#assets) · "
            f"[Installation guide]({docs}/interactive-installation.md) · "
            f"[中文安装手册]({docs}/interactive-installation.zh-CN.md) · "
            f"[Files and checksums](https://github.com/{REPO}/releases/download/v{version}/SHA256SUMS)\n\n"
            f"{install}\n"
            f"## Docker Compose\n\nOn a Linux x86-64 Docker host, "
            f"register gVisor (`runsc`) with Docker and run this in a new empty directory. "
            f"For the trusted local demo with plain Docker, append `--trusted-local` to the last command.\n\n"
            f"```bash\nexport GOLDENHOOP_VERSION=v{version}\n"
            f"curl -fsSL --retry 3 https://github.com/{REPO}/releases/download/v{version}/goldenhoop-docker.sh -o goldenhoop-docker.sh &&\n"
            f"  bash ./goldenhoop-docker.sh up \"$GOLDENHOOP_VERSION\"\n```\n\n"
            f"[Setup and verification]({docs}/quickstart.md#docker-compose) · "
            f"[Compose file](https://github.com/{REPO}/releases/download/v{version}/goldenhoop-compose.yaml). "
            f"The service image tag is `server-v{version}`; `v{version}` is the sandbox agent.\n\n"
            f"Already have a service? Install its SDK with `python -m pip install goldenhoop=={parse(version)[1]}` "
            f"or `cargo add goldenhoop-client@={version}`.\n\n"
            f"[TypeScript SDK]({download}/goldenhoop-client-{version}.tgz) · "
            f"[Helm chart]({download}/goldenhoop-{version}.tgz) · "
            f"[Compare all merged changes]({comparison})\n"
            + ("\n## Changes\n\n" + "\n".join(changes) + "\n" if changes else ""))


def guide_edits(version):
    """Pin the user-facing examples in the release tree, including both translations."""
    source = ROOT / "docs/quickstart-rust.md"
    if not source.exists():
        return {}
    match = re.search(r'^goldenhoop-client = "=([^"]+)"$', read(source), re.MULTILINE)
    require(match, "the Rust quickstart must pin a release")
    previous = match[1]
    old_python, new_python = parse(previous)[1], parse(version)[1]
    updates = {}
    guides = ["README", "docs/quickstart", "docs/quickstart-rust", "docs/clients", "docs/kubernetes-installation"]
    if (ROOT / "docs/download.md").is_file():
        guides.append("docs/download")
    for stem in guides:
        for language in ("", ".zh-CN"):
            path = Path(f"{stem}{language}.md")
            original = read(path)
            require(previous in original or old_python in original, f"{path} uses a different SDK baseline")
            # Tagged trees predate the explicit marker for historical comparisons.
            historical = ("<!-- historical-release -->", "predates the server image", "尚未提供服务镜像")
            updates[path] = "".join(
                line if any(phrase in line for phrase in historical) else
                re.sub(rf"(?<!\d)({re.escape(previous)}|{re.escape(old_python)})(?![0-9.]*\d)",
                       lambda m: version if m[1] == previous else new_python, line)
                for line in original.splitlines(keepends=True)
            )
    return updates


def version_edits(current, version, names):
    """Render version metadata independently of release records and notes."""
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
    }
    # Historical source trees predate the Node package. When present, its
    # manifest and both root lock entries must advance together.
    if (ROOT / "sdk/typescript/package.json").is_file():
        for filename in ("package.json", "package-lock.json"):
            path = Path("sdk/typescript") / filename
            original = read(path)
            updated = original.replace(f'"version": "{current}"', f'"version": "{version}"',
                                       2 if filename == "package-lock.json" else 1)
            expected = json.loads(original)
            expected["version"] = version
            if filename == "package-lock.json":
                expected["packages"][""]["version"] = version
            require(json.loads(updated) == expected, "unexpected TypeScript version edit")
            updates[path] = updated
    return updates


def edits(current, version, names, catalog):
    updates = version_edits(current, version, names) | guide_edits(version) | {CATALOG: json.dumps(catalog, indent=2) + "\n"}
    notes = Path("docs/releases") / f"{version}.md"
    if not (ROOT / notes).exists():
        prior = max(catalog["published"] + catalog["retired"], key=lambda row: parse(row["version"])[0])
        updates[notes] = release_notes(version, prior["source_commit"])
    return {path: update for path, update in updates.items() if not (ROOT / path).exists() or read(path) != update}


def planned_edits(version):
    order, _ = parse(version)
    current, names, catalog = check()
    require(order > max(parse(v)[0] for v in [current] + [
        entry["version"] for section in ("retired", "published") for entry in catalog[section]
    ]), "new version must be greater than the workspace and catalog versions")
    record_latest_release(catalog, version)
    return edits(current, version, names, catalog)


def prepare(version):
    parse(version)
    require(not capture("git", "status", "--porcelain"), "prepare the release in a clean checkout")
    updates = planned_edits(version)
    for path, update in updates.items():
        write(path, update)
    check(eligible=True)
    run("git", "diff", "--check")
    print(f"Prepared v{version}: " + ", ".join(str(path) for path in updates))
    return updates


def verify_candidate(version, revision, base):
    require(SHA.fullmatch(revision) and SHA.fullmatch(base) and capture("git", "rev-parse", "HEAD") == base,
            "verify the candidate from its protected main base")
    require(capture("git", "rev-list", "--parents", "-n1", revision).split() == [revision, base],
            "candidate must be one commit directly on top of main")
    updates = planned_edits(version)
    expected = {path.as_posix(): content.encode("utf-8") for path, content in updates.items()}
    paths = capture("git", "diff", "--name-only", "--no-renames", "-z", base, revision).split("\0")
    require(set(paths[:-1]) == expected.keys(), "candidate changes files outside the version update")
    for path, content in expected.items():
        entry = capture("git", "ls-tree", revision, "--", path)
        require(entry.startswith("100644 blob "), f"invalid candidate file mode: {path}")
        actual = subprocess.check_output(["git", "show", f"{revision}:{path}"], cwd=ROOT, timeout=15)
        require(actual == content, f"candidate version update differs: {path}")


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    modes = cli.add_subparsers(dest="mode", required=True)
    verify = modes.add_parser("check")
    verify.add_argument("--eligible", action="store_true")
    bump = modes.add_parser("prepare")
    bump.add_argument("version")
    args = cli.parse_args()
    try:
        if args.mode == "check":
            version, _, _ = check(args.eligible)
            print(version)
        else:
            prepare(args.version)
    except (ValueError, OSError, KeyError, subprocess.SubprocessError) as error:
        cli.exit(1, f"Release version refused: {error}\n")


if __name__ == "__main__":
    main()
