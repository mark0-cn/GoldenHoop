"""Download verified Actions receipts and build fixtures by immutable ID."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import tempfile
import zipfile

MAX_BYTES = 1024**3  # The largest receipts are compressed distribution packages.
INSTALLER_LIMITS = {"goldenhoop-desktop-candidate": 2**31 + 1024**2,
                    "goldenhoop-installers-candidate": 2**32 + 1024**2}
COMPONENT = re.compile(r"[a-zA-Z0-9_.+@-]+")
OFFLINE_DEPENDENCY = re.compile(r"goldenhoop-offline-deps-(?:docker|k3s|both)-(?:22\.04|24\.04)")


def byte_limit(name):
    if OFFLINE_DEPENDENCY.fullmatch(name):
        return 2**31 + 1024**2
    return INSTALLER_LIMITS.get(name, MAX_BYTES)


def valid_component(name):
    return (bool(COMPONENT.fullmatch(name)) and not name.endswith(".")
            and not re.fullmatch(r"CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9]", name.partition(".")[0], re.I))


def validate_artifact(item, run_id):
    if (not valid_component(item["name"]) or item["expired"] is not False
            or item["workflow_run"]["id"] != int(run_id)
            or not re.fullmatch(r"sha256:[0-9a-f]{64}", item["digest"] or "")
            or not 0 < item["size_in_bytes"] <= byte_limit(item["name"])):
        raise ValueError(f"invalid metadata for selected artifact {item['id']}")


def selected_artifacts(metadata, ids, run_id):
    from ci_evidence import read_pages

    if not re.fullmatch(r"[1-9][0-9]*(,[1-9][0-9]*)*", ids):
        raise ValueError("expected a nonempty, comma-separated list of positive artifact IDs")
    selected = [int(i) for i in ids.split(",")]
    by_id = {a["id"]: a for a in read_pages(metadata, "artifacts")}
    if len(set(selected)) != len(selected) or not set(selected) <= by_id.keys():
        raise ValueError("duplicate or unknown selected artifact ID")
    items = [by_id[i] for i in selected]
    names = set()
    for item in items:
        validate_artifact(item, run_id)
        name = item["name"].casefold()
        if name in names:
            raise ValueError(f"duplicate artifact name: {name}")
        names.add(name)
    return items


def extract(archive, target, *, max_bytes=MAX_BYTES):
    seen, unpacked = set(), 0
    for member in archive.infolist():
        name = member.orig_filename.removesuffix("/")
        parts = name.split("/")
        mode = stat.S_IFMT(member.external_attr >> 16)
        if (not all(map(valid_component, parts)) or name.casefold() in seen or member.is_dir() and member.file_size
                or mode not in (0, stat.S_IFDIR if member.is_dir() else stat.S_IFREG)):
            raise ValueError(f"unsafe or duplicate ZIP entry: {name!r}")
        seen.add(name.casefold())
        unpacked += member.file_size
        if unpacked > max_bytes or len(seen) > 4096:
            raise ValueError("artifact contents exceed receipt limits")
        dest = target.joinpath(*parts)
        if member.is_dir():
            dest.mkdir(parents=True, exist_ok=True)
        else:
            dest.parent.mkdir(parents=True, exist_ok=True)
            with archive.open(member) as source, dest.open("xb") as output:
                shutil.copyfileobj(source, output)
    if not unpacked:
        raise ValueError("empty artifact contents")


def download_archive(item, repo, tmp, target, timeout=240):
    with tempfile.TemporaryFile(dir=tmp) as blob:
        subprocess.run(["gh", "api", f"repos/{repo}/actions/artifacts/{item['id']}/zip"],
                       check=True, stdout=blob, timeout=max(timeout, 1200) if byte_limit(item["name"]) > MAX_BYTES else timeout)
        if blob.tell() != item["size_in_bytes"]:
            raise ValueError(f"{item['name']}: ZIP size differs")
        blob.seek(0)
        if "sha256:" + hashlib.file_digest(blob, "sha256").hexdigest() != item["digest"]:
            raise ValueError(f"{item['name']}: ZIP digest differs")
        with zipfile.ZipFile(blob) as archive:
            extract(archive, target, max_bytes=byte_limit(item["name"]))


def fetch_fixture(target, repo, run_id, artifact_id):
    if not re.fullmatch(r"[1-9][0-9]*", artifact_id):
        raise ValueError("expected a positive fixture artifact ID")
    if target.is_symlink() or not target.is_dir() or any(target.iterdir()):
        raise ValueError("fixture destination must be an empty directory")
    # A partial rerun can reuse an earlier producer, even after 100 newer uploads.
    item = json.loads(subprocess.check_output(
        ["gh", "api", f"repos/{repo}/actions/artifacts/{artifact_id}"], timeout=60))
    if item["id"] != int(artifact_id):
        raise ValueError("fixture artifact ID differs from producer output")
    validate_artifact(item, run_id)
    with tempfile.TemporaryDirectory(dir=target) as tmp:
        stage = Path(tmp) / "payload"
        download_archive(item, repo, tmp, stage, timeout=600)
        for entry in stage.iterdir():
            entry.rename(target / entry.name)


def fetch(scratch, repo, run_id, ids):
    items = selected_artifacts(scratch / "artifacts.json", ids, run_id)
    receipts = scratch / "receipts"
    if receipts.exists() or receipts.is_symlink():
        raise ValueError("receipt destination already exists")
    with tempfile.TemporaryDirectory(dir=scratch) as tmp:
        stage = Path(tmp) / "receipts"
        stage.mkdir()

        def download(item):
            download_archive(item, repo, tmp, stage / item["name"])

        with ThreadPoolExecutor(max_workers=4) as pool:
            list(pool.map(download, items))
        stage.rename(receipts)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--fixture", nargs=2, metavar=("ARTIFACT_ID", "DIRECTORY"),
                        help="restore one producer's artifact into an empty directory")
    fixture = parser.parse_args().fixture
    repo, run_id = os.environ["GITHUB_REPOSITORY"], os.environ["GITHUB_RUN_ID"]
    if fixture:
        fetch_fixture(Path(fixture[1]), repo, run_id, fixture[0])
    else:
        fetch(Path(os.environ["CI_EVIDENCE_DIR"]), repo, run_id, os.environ["CI_ARTIFACT_IDS"])
