"""Prepare pinned public beta.3 inputs and an unpublished, source-bound test build."""

import argparse
import hashlib
import importlib.util
import json
from pathlib import Path, PurePosixPath
import re
import shutil
import subprocess
import tarfile
import tempfile


REPO = Path(__file__).resolve().parents[1]
SLUG = "mark0-cn/GoldenHoop"
BASELINE = "0.1.0-beta.3"
BASELINE_SOURCE = "453acd95dff5c2257cbfd331fc83cafc59e86f2a"
APPROVAL = "a9774390e52c235cb2d37a6cb0288242cb548ab8"
RELEASE_ID = 476341962
MANIFEST = (859324553, 5096, "3102d2d7a7a135e37f12d5d62f3ede2d16cb15740a73abdc4c506f5063e354b8")
HOST = (859324655, 21830407, "5e318e13c093e48e0f9bc24a783c5eed6bf63965596cb8405b2ebe9354ab3cfc")
KUBERNETES = (859324698, 95441481, "b25b9fe36578df34c1967ad7233aec936521829a334ee94d7388824281b2803d")
ARCHIVES = {"host": HOST, "kubernetes": KUBERNETES}
AGENT_FILES = {
    "goldenhoop-agent-linux-amd64.tar.gz": (859324604, 45582834, "8c270ee48d1e5ec7c93387106e5369debcf4dc3fbbd4d97ffab4b41d17d581fc"),
    "GOLDENHOOP-DISTRIBUTION.json": (859324556, 2049, "b4584139b65b6d3b3ad985f83204d52bed7a34de95b48a52dd9c0ae14d27ac44"),
}
AGENT_IMAGE_ID = "sha256:c9947153eab48dceddf9fc7db17bfc82fe577ab55915e2a834e7c99c4a8e224f"
SIGNER = f"{SLUG}/.github/workflows/release-linux.yml"
PROJECTION = "0.1.0-beta.4"
VERSION_PATHS = {"Cargo.toml", "Cargo.lock", "sdk/python/pyproject.toml", "spec/domain.openapi.json",
                 "sdk/typescript/package.json", "sdk/typescript/package-lock.json"}
SHA = re.compile(r"[0-9a-f]{40}")
SHA256 = re.compile(r"[0-9a-f]{64}")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def checksum(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def write_json(path, content):
    with path.open("x", encoding="utf-8", newline="\n") as f:
        json.dump(content, f, indent=2, sort_keys=True)
        f.write("\n")


def unpack(archive, destination, *, max_size, max_files):
    """Read regular members once and refuse aliases, links and archive path escapes."""
    require(destination.is_dir() and not destination.is_symlink() and not any(destination.iterdir()),
            "archive destination must be a fresh directory")
    seen, total = set(), 0
    with tarfile.open(archive, "r|*") as contents:
        for member in contents:
            name = member.name.removeprefix("./")
            if member.isdir() and name in ("", "."):
                continue
            portable = PurePosixPath(name)
            require(name and str(portable) == name and not portable.is_absolute()
                    and ".." not in portable.parts and not re.search(r"[:\\\x00-\x1f]", name)
                    and name not in seen, "ambiguous archive member")
            seen.add(name)
            require(len(seen) <= max_files, "too many archive members")
            path = destination.joinpath(*portable.parts)
            if member.isdir():
                path.mkdir(parents=True, exist_ok=True)
                continue
            total += member.size
            require(member.isfile() and total <= max_size, "unexpected archive entry or size")
            path.parent.mkdir(parents=True, exist_ok=True)
            with contents.extractfile(member) as source, path.open("xb") as output:
                shutil.copyfileobj(source, output, 1024 * 1024)
                require(output.tell() == member.size, "truncated archive entry")
            path.chmod(0o755 if member.mode & 0o111 else 0o644)


def bundle_files(bundle, source):
    require((bundle / "SOURCE_REVISION").read_text(encoding="ascii").strip() == source, "bundle source differs")
    files = {}
    for line in (bundle / "SHA256SUMS").read_text(encoding="ascii").splitlines():
        match = re.fullmatch(r"([0-9a-f]{64}) [ *]([a-zA-Z0-9_.\-/]+)", line)
        require(match and match[2] not in files, "invalid or duplicate bundle checksum")
        files[match[2]] = match[1]
    actual = {}
    for path in bundle.rglob("*"):
        require(not path.is_symlink(), "bundle contains a symlink")
        if path.is_file() and path != bundle / "SHA256SUMS":
            name = path.relative_to(bundle).as_posix()
            require(name in files, "unlisted bundle member")
            actual[name] = checksum(path)
    require(actual == files and "bin/goldenhoopd" in actual and "bin/goldenhoop" in actual,
            "incomplete or changed bundle")
    return actual


def fetch_asset(spec, output):
    asset, size, digest = spec
    with output.open("xb") as f:
        subprocess.run(["gh", "api", "-H", "Accept: application/octet-stream",
                        f"repos/{SLUG}/releases/assets/{asset}"], stdout=f, check=True, timeout=240)
    require(output.stat().st_size == size and checksum(output) == digest, f"asset {asset} differs from the pin")


def fetch(role, directory, *, check_attestation=False):
    directory.mkdir(mode=0o700)
    bundle = directory / "bundle"
    bundle.mkdir()
    with tempfile.TemporaryDirectory(prefix="download-", dir=directory) as download:
        root = Path(download)
        manifest_path = root / "GOLDENHOOP-RELEASE.json"
        fetch_asset(MANIFEST, manifest_path)
        if check_attestation:
            subprocess.run(["gh", "attestation", "verify", str(manifest_path), "--repo", SLUG,
                            "--signer-workflow", SIGNER, "--source-ref", "refs/heads/main",
                            "--signer-digest", APPROVAL, "--source-digest", APPROVAL], check=True, timeout=120)
        manifest = json.loads(manifest_path.read_bytes())
        name = f"goldenhoop-{role}-linux-amd64.tar.gz"
        spec = ARCHIVES[role]
        require((manifest["repository"], manifest["tag"], manifest["version"], manifest["source_commit"],
                 manifest["approval_commit"], manifest["stage_run_id"], manifest["stage_run_attempt"])
                == (SLUG, f"v{BASELINE}", BASELINE, BASELINE_SOURCE, APPROVAL, "48493067803", 1),
                "unexpected public baseline manifest")
        require(manifest["files"][name] == {"bytes": spec[1], "sha256": spec[2]},
                "published bundle does not match its signed pin")
        archive = root / name
        fetch_asset(spec, archive)
        unpack(archive, bundle, max_size=650 * 1024**2, max_files=128)
        if role == "kubernetes":
            media = directory / "runtime"
            media.mkdir()
            for name, item in AGENT_FILES.items():
                require(manifest["files"][name] == {"bytes": item[1], "sha256": item[2]},
                        f"published runtime input {name} differs from the signed pin")
                fetch_asset(item, media / name)
    proof = {"version": BASELINE, "source_commit": BASELINE_SOURCE, "release_id": RELEASE_ID, "role": role,
             "asset_id": spec[0], "asset_bytes": spec[1], "asset_sha256": spec[2],
             "manifest_asset_id": MANIFEST[0], "manifest_sha256": MANIFEST[2], "approval_commit": APPROVAL,
             "stage_run_id": 48493067803, "stage_run_attempt": 1, "signer_workflow": SIGNER,
             "manifest_verification": "pinned-sha256", "attestation_checked_in_this_download": check_attestation,
             "files": bundle_files(bundle, BASELINE_SOURCE)}
    if role == "kubernetes":
        proof["runtime"] = read_agent(directory / "runtime")
    write_json(directory / "published.json", proof)


def read_agent(directory):
    files = {}
    for name, (asset, size, expected) in AGENT_FILES.items():
        path = directory / name
        require(path.stat().st_size == size and checksum(path) == expected, "published gVisor workload input changed")
        files[name] = {"asset_id": asset, "bytes": size, "sha256": expected}
    catalog = json.loads((directory / "GOLDENHOOP-DISTRIBUTION.json").read_bytes())
    require((catalog["version"], catalog["source_commit"], catalog["image_id"]) == (BASELINE, BASELINE_SOURCE, AGENT_IMAGE_ID),
            "published agent provenance differs")
    return {"image_id": AGENT_IMAGE_ID, "files": files}


def read_published(directory, role):
    proof = json.loads((directory / "published.json").read_bytes())
    spec = ARCHIVES[role]
    require((proof["role"], proof["source_commit"], proof["version"], proof["release_id"], proof["asset_id"],
             proof["asset_bytes"], proof["asset_sha256"], proof["manifest_sha256"], proof["approval_commit"])
            == (role, BASELINE_SOURCE, BASELINE, RELEASE_ID, *spec, MANIFEST[2], APPROVAL),
            "unrecognized pinned release receipt")
    require(bundle_files(directory / "bundle", BASELINE_SOURCE) == proof["files"], "prepared baseline was modified")
    if role == "kubernetes":
        require(read_agent(directory / "runtime") == proof["runtime"], "prepared baseline agent was modified")
    return proof


def git(*args):
    return subprocess.check_output(["git", "-c", f"safe.directory={REPO}", "-C", str(REPO), *args],
                                   text=True, encoding="utf-8", timeout=45).strip()


def release_module(source):
    spec = importlib.util.spec_from_file_location("upgrade_release_version", source / "scripts/release_version.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def project(source, directory):
    require(SHA.fullmatch(source) and git("rev-parse", "HEAD") == source, "exact checked out source required")
    require(not directory.resolve().is_relative_to(REPO), "build projection belongs outside the checkout")
    directory.mkdir(mode=0o700)
    snapshot = directory / "source"
    snapshot.mkdir()
    with tempfile.TemporaryDirectory(prefix="git-", dir=directory) as temp:
        archive = Path(temp) / "snapshot.tar"
        subprocess.run(["git", "-C", str(REPO), "archive", "--format=tar", f"--output={archive}", source],
                       check=True, timeout=45)
        unpack(archive, snapshot, max_size=200 * 1024**2, max_files=9000)
    release = release_module(snapshot)
    current, names, _ = release.check()
    version = current if release.parse(current)[0] > release.parse(BASELINE)[0] else PROJECTION
    edits = {} if current == version else release.version_edits(current, version, names)
    require({path.as_posix() for path in edits} == (VERSION_PATHS if current != version else set()),
            "candidate changes more than the version metadata")
    files = {}
    for path, content in sorted(edits.items()):
        prior = checksum(snapshot / path)
        release.write(path, content)
        files[path.as_posix()] = {"source_sha256": prior, "test_sha256": checksum(snapshot / path)}
    require(release.check()[0] == version and release.parse(version)[0] > release.parse(BASELINE)[0],
            "test build must be strictly newer than the public baseline")
    proof = {"source_commit": source, "source_tree": git("rev-parse", f"{source}^{{tree}}"),
             "workspace_version": current, "test_version": version, "version_only_projection": bool(edits),
             "unpublished": True, "files": files}
    write_json(directory / "projection.json", proof)
    print(json.dumps(proof, sort_keys=True))


def read_projection(directory, source):
    proof = json.loads((directory / "projection.json").read_bytes())
    require(git("rev-parse", "HEAD") == proof["source_commit"] == source
            and git("rev-parse", f"{source}^{{tree}}") == proof["source_tree"] and proof["unpublished"] is True,
            "candidate projection contradicts the checked-out revision")
    release = release_module(directory / "source")
    require(release.check()[0] == proof["test_version"]
            and release.parse(proof["test_version"])[0] > release.parse(BASELINE)[0],
            "candidate projection is not an upward version transition")
    for path, item in proof["files"].items():
        require(path in VERSION_PATHS and checksum(directory / "source" / path) == item["test_sha256"],
                "candidate version metadata changed after projection")
    return proof


def binary_version(binary, name, version):
    observed = subprocess.check_output([str(binary), "--version"], text=True, timeout=20).strip()
    require(observed == f"{name} {version}", f"unexpected {name} version")
    return version


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest="mode", required=True)
    p = modes.add_parser("fetch")
    p.add_argument("role", choices=ARCHIVES)
    p.add_argument("directory", type=Path)
    p.add_argument("--check-attestation", action="store_true")
    p = modes.add_parser("project")
    p.add_argument("source")
    p.add_argument("directory", type=Path)
    args = parser.parse_args()
    if args.mode == "fetch":
        fetch(args.role, args.directory, check_attestation=args.check_attestation)
    else:
        project(args.source, args.directory)


if __name__ == "__main__":
    main()
