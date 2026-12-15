"""Build Ubuntu dependency archives from a signed snapshot or explicitly approved official archive."""

import argparse
import gzip
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile


INSTALLER = Path(__file__).resolve().parents[1] / "packaging/installer"
sys.path.insert(0, str(INSTALLER))
from offline_deps import AptFailure, ALLOWED, DEB, K3S_INPUTS, ROOT_NAMES, SNAPSHOT, apt, apt_environment, check_plan, need, sha256
from bootstrap import GVISOR_SHA512, GVISOR_URL, download
from cluster_bootstrap import K3S_DOWNLOAD, K3S_IMAGES_SHA256, K3S_SHA256
from cluster_storage import POSTGRES, S3


KEYRING = Path("/usr/share/keyrings/ubuntu-archive-keyring.gpg")
ARCHIVE = "https://archive.ubuntu.com/ubuntu/"


def signed_packages(work, status, suite, snapshot, mode, *, archive):
    apt_root = work / ("apt-archive" if archive else "apt-snapshot")
    apt_root.mkdir()
    need(KEYRING.is_file(), "Run on Ubuntu with the system ubuntu-archive-keyring installed.")
    base = ARCHIVE if archive else f"https://snapshot.ubuntu.com/ubuntu/{snapshot}/"
    suites = (suite, suite + "-updates", suite + "-security")
    source = "\n".join(f"deb [arch=amd64 signed-by={KEYRING}] {base} {s} main universe" for s in suites) + "\n"
    env = apt_environment(apt_root, source, status)
    apt(env, "update")
    # Only use a complete index set. APT can otherwise report success after
    # partial downloads, hiding the failed upstream behind a resolver error.
    receipts = {}
    for pocket in suites:
        indexes = list((apt_root / "lists").glob("*_dists_" + pocket + "_InRelease"))
        need(len(indexes) == 1 and indexes[0].is_file(), "Missing authenticated InRelease for " + pocket)
        receipts[pocket] = sha256(indexes[0])
    installed = set()
    for paragraph in status.read_text().split("\n\n"):
        fields = dict(line.split(": ", 1) for line in paragraph.splitlines() if re.match(r"^(Package|Status): ", line))
        if fields.get("Status") == "install ok installed":
            installed.add(fields["Package"])
    requirements = sorted(ROOT_NAMES[mode] - installed)
    need(requirements, "The target baseline already has all requested packages.")
    opts = ["--no-remove", "--no-install-recommends", "install", *requirements]
    check_plan(apt(env, "-s", *opts))
    apt(env, "-y", "--download-only", *opts)
    return apt_root / "cache", receipts


def packages(work, baseline, suite, snapshot, mode, *, allow_archive=False):
    # Resolve against the target baseline in both attempts. Never mix indexes
    # or partial .debs from a snapshot with those from another origin.
    status = work / "base.status"
    shutil.copyfile(baseline, status)
    try:
        cache, _ = signed_packages(work, status, suite, snapshot, mode, archive=False)
        source = {"format": 1, "apt_snapshot": snapshot}
    except AptFailure as error:
        if not allow_archive or not error.transient:
            raise
        print(error, file=sys.stderr)
        print(f"Retrying with a fresh signed Ubuntu archive index for {suite}.", file=sys.stderr)
        cache, hashes = signed_packages(work, status, suite, snapshot, mode, archive=True)
        source = {"format": 2, "apt_archive": {"base": ARCHIVE, "requested_snapshot": snapshot, "inrelease_sha256": hashes}}
    repo = work / "repo"
    repo.mkdir()
    rows = []
    for path in sorted(cache.glob("*.deb")):
        need(DEB.fullmatch(path.name) and path.stat().st_size > 0, "APT returned an unexpected archive.")
        field = subprocess.check_output(["dpkg-deb", "--field", path], text=True, timeout=20).strip()
        need(not re.search(r"(?im)^(Filename|Size|SHA256):", field), "Unexpected package location fields in .deb control.")
        rows.append(f"{field}\nFilename: ./{path.name}\nSize: {path.stat().st_size}\nSHA256: {sha256(path)}\n")
        path.rename(repo / path.name)
    need(rows, "No dependency packages were collected.")
    (repo / "Packages").write_text("\n".join(rows) + "\n", encoding="utf-8")
    return repo, source


def prepare(args, work):
    suite = {"22.04": "jammy", "24.04": "noble"}[args.ubuntu]
    repo, source = packages(work, args.base_status, suite, args.snapshot, args.mode,
                            allow_archive=args.allow_signed_archive)
    download(GVISOR_URL, repo / "gvisor.tar.bz2", GVISOR_SHA512, "sha512")
    if args.mode != "docker":
        need(shutil.which("skopeo"), "Install skopeo on the preparation machine for K3s image export.")
        for name, digest in (("k3s", K3S_SHA256), ("k3s-airgap-images-amd64.tar.zst", K3S_IMAGES_SHA256)):
            download(K3S_DOWNLOAD + name, repo / name, digest)
        for name, image in (("postgres", POSTGRES), ("s3", S3)):
            layout = work / name
            # Registry gateways can fail on one layer of the pinned image.
            # Let skopeo retry the transfer while still requiring the exact manifest.
            subprocess.run(["skopeo", "copy", "--retry-times", "4", "--all", "--preserve-digests", f"docker://{image}",
                            f"oci:{layout}:{name}"],
                           check=True, timeout=600)
            index = layout / "index.json"
            doc = json.loads(index.read_bytes())
            descriptor, = doc["manifests"]
            need(descriptor["digest"] == image.partition("@")[2], "Storage export changed the selected manifest.")
            descriptor["annotations"] = {"io.containerd.image.name": image, "org.opencontainers.image.ref.name": image}
            index.write_text(json.dumps(doc, sort_keys=True) + "\n", encoding="utf-8")
            with tarfile.open(repo / (name + ".oci.tar"), "x") as tar:
                for path in sorted(p for p in layout.rglob("*") if p.is_file()):
                    need(not path.is_symlink(), "Storage image export contains a symlink.")
                    tar.add(path, arcname=str(path.relative_to(layout)), recursive=False)
    members = [path for path in sorted(repo.iterdir()) if path.name in ALLOWED | K3S_INPUTS or DEB.fullmatch(path.name)]
    need(len(members) == len(list(repo.iterdir())), "Unexpected dependency file.")
    manifest = repo / "manifest.json"
    data = {**source, "release": args.release, "arch": "amd64", "mode": args.mode,
            "ubuntu": args.ubuntu, "base_status_sha256": sha256(args.base_status),
            "files": {path.name: {"size": path.stat().st_size, "sha256": sha256(path)} for path in members}}
    manifest.write_text(json.dumps(data, sort_keys=True) + "\n", encoding="utf-8")
    with args.output.open("xb") as stream:
        try:
            with gzip.GzipFile(filename="", mode="wb", fileobj=stream, mtime=0, compresslevel=1) as zipstream:
                with tarfile.open(fileobj=zipstream, mode="w|") as tar:
                    for path in [manifest, *members]:
                        info = tarfile.TarInfo(path.name)
                        info.mode, info.size = 0o600, path.stat().st_size
                        with path.open("rb") as file:
                            tar.addfile(info, file)
        except BaseException:
            args.output.unlink(missing_ok=True)
            raise
    print(f"{sha256(args.output)}  {args.output.name}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ubuntu", choices=["22.04", "24.04"], required=True)
    parser.add_argument("--mode", choices=ROOT_NAMES, required=True)
    parser.add_argument("--snapshot", required=True, help="Ubuntu archive UTC snapshot ID")
    parser.add_argument("--allow-signed-archive", action="store_true",
                        help="Only on temporary availability errors, retry against archive.ubuntu.com and record the verified index digests")
    parser.add_argument("--release", required=True, help="GoldenHoop version without leading v")
    parser.add_argument("--base-status", type=Path, required=True,
                        help="Dpkg status copied from the intended clean Ubuntu image")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    need(os.geteuid() == 0 and SNAPSHOT.fullmatch(args.snapshot) and
         re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-(?:alpha|beta|rc)\.[1-9][0-9]*)?", args.release) and
         args.base_status.is_file() and not os.path.lexists(args.output), "Invalid release, base, snapshot or output.")
    os.umask(0o077)
    with tempfile.TemporaryDirectory(prefix="gh-dependencies-") as temp:
        prepare(args, Path(temp))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError) as e:
        print(f"GoldenHoop dependencies: {type(e).__name__}: {e}", file=sys.stderr)
        sys.exit(1)
