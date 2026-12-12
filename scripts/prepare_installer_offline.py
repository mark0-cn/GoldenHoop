"""Build Ubuntu dependency archives using only an authenticated archive snapshot."""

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
from offline_deps import ALLOWED, DEB, K3S_INPUTS, ROOT_NAMES, SNAPSHOT, apt, apt_environment, check_plan, need, sha256
from bootstrap import GVISOR_SHA512, GVISOR_URL, download
from cluster_bootstrap import K3S_DOWNLOAD, K3S_IMAGES_SHA256, K3S_SHA256
from cluster_storage import POSTGRES, S3


def packages(work, baseline, suite, snapshot, mode):
    apt_root = work / "apt"
    apt_root.mkdir()
    key = "/usr/share/keyrings/ubuntu-archive-keyring.gpg"
    need(Path(key).is_file(), "Run on Ubuntu with the system ubuntu-archive-keyring installed.")
    source = "\n".join(f"deb [arch=amd64 signed-by={key}] "
                       f"https://snapshot.ubuntu.com/ubuntu/{snapshot}/ {s} main universe"
                       for s in (suite, suite + "-updates", suite + "-security")) + "\n"
    # APT reads the actual target's clean package state, independent of the
    # tools already installed on the preparation machine.
    quoted_status = work / "base.status"
    shutil.copyfile(baseline, quoted_status)
    env = apt_environment(apt_root, source, quoted_status)
    apt(env, "update")
    installed = set()
    for paragraph in quoted_status.read_text().split("\n\n"):
        fields = dict(line.split(": ", 1) for line in paragraph.splitlines() if re.match(r"^(Package|Status): ", line))
        if fields.get("Status") == "install ok installed":
            installed.add(fields["Package"])
    requirements = sorted(ROOT_NAMES[mode] - installed)
    need(requirements, "The target baseline already has all requested packages.")
    opts = ["--no-remove", "--no-install-recommends", "install", *requirements]
    check_plan(apt(env, "-s", *opts))
    apt(env, "-y", "--download-only", *opts)
    repo = work / "repo"
    repo.mkdir()
    rows = []
    for path in sorted((apt_root / "cache").glob("*.deb")):
        need(DEB.fullmatch(path.name) and path.stat().st_size > 0, "APT returned an unexpected archive.")
        field = subprocess.check_output(["dpkg-deb", "--field", path], text=True, timeout=20).strip()
        need(not re.search(r"(?im)^(Filename|Size|SHA256):", field), "Unexpected package location fields in .deb control.")
        rows.append(f"{field}\nFilename: ./{path.name}\nSize: {path.stat().st_size}\nSHA256: {sha256(path)}\n")
        path.rename(repo / path.name)
    need(rows, "No dependency packages were collected.")
    (repo / "Packages").write_text("\n".join(rows) + "\n", encoding="utf-8")
    return repo


def prepare(args, work):
    suite = {"22.04": "jammy", "24.04": "noble"}[args.ubuntu]
    repo = packages(work, args.base_status, suite, args.snapshot, args.mode)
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
    data = {"format": 1, "release": args.release, "arch": "amd64", "mode": args.mode, "apt_snapshot": args.snapshot,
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
