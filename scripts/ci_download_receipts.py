"""Fetch the exact artifact IDs selected for a partial Actions rerun."""

from concurrent.futures import ThreadPoolExecutor
import hashlib
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import tempfile
import zipfile

from ci_evidence import read_pages


MAX_BYTES = 1024**3  # The largest receipts are compressed distribution packages.
COMPONENT = re.compile(r"[a-zA-Z0-9_.+@-]+")


def valid_component(name):
    return (bool(COMPONENT.fullmatch(name)) and not name.endswith(".")
            and not re.fullmatch(r"CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9]", name.partition(".")[0], re.I))


def selected_artifacts(metadata, ids, run_id):
    if not re.fullmatch(r"[1-9][0-9]*(,[1-9][0-9]*)*", ids):
        raise ValueError("expected a nonempty, comma-separated list of positive artifact IDs")
    selected = [int(i) for i in ids.split(",")]
    by_id = {a["id"]: a for a in read_pages(metadata, "artifacts")}
    if len(set(selected)) != len(selected) or not set(selected) <= by_id.keys():
        raise ValueError("duplicate or unknown selected artifact ID")
    items = [by_id[i] for i in selected]
    names = set()
    for item in items:
        name = item["name"]
        if (not valid_component(name) or name.casefold() in names or item["expired"] is not False
                or item["workflow_run"]["id"] != int(run_id)
                or not re.fullmatch(r"sha256:[0-9a-f]{64}", item["digest"] or "")
                or not 0 < item["size_in_bytes"] <= MAX_BYTES):
            raise ValueError(f"invalid metadata for selected artifact {item['id']}")
        names.add(name.casefold())
    return items


def extract(archive, target):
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
        if unpacked > MAX_BYTES or len(seen) > 4096:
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


def fetch(scratch, repo, run_id, ids):
    items = selected_artifacts(scratch / "artifacts.json", ids, run_id)
    receipts = scratch / "receipts"
    if receipts.exists() or receipts.is_symlink():
        raise ValueError("receipt destination already exists")
    with tempfile.TemporaryDirectory(dir=scratch) as tmp:
        stage = Path(tmp) / "receipts"
        stage.mkdir()

        def download(item):
            with tempfile.TemporaryFile(dir=tmp) as blob:
                subprocess.run(["gh", "api", f"repos/{repo}/actions/artifacts/{item['id']}/zip"],
                               check=True, stdout=blob, timeout=240)
                if blob.tell() != item["size_in_bytes"]:
                    raise ValueError(f"{item['name']}: ZIP size differs")
                blob.seek(0)
                if "sha256:" + hashlib.file_digest(blob, "sha256").hexdigest() != item["digest"]:
                    raise ValueError(f"{item['name']}: ZIP digest differs")
                with zipfile.ZipFile(blob) as archive:
                    extract(archive, stage / item["name"])

        with ThreadPoolExecutor(max_workers=4) as pool:
            list(pool.map(download, items))
        stage.rename(receipts)


if __name__ == "__main__":
    fetch(Path(os.environ["CI_EVIDENCE_DIR"]), os.environ["GITHUB_REPOSITORY"],
          os.environ["GITHUB_RUN_ID"], os.environ["CI_ARTIFACT_IDS"])
