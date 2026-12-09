"""Install the pinned noVNC modules and licenses as one offline API asset bundle."""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import tarfile
import tempfile
import urllib.request

VERSION = "1.7.0"
ARCHIVE_URL = "https://codeload.github.com/novnc/noVNC/tar.gz/refs/tags/v" + VERSION
ARCHIVE_SHA256 = "b1003a11b6e6e8d8f7f5e5586daae7f8ca651d8aee0aa155ff9ac841c48f52c6"


def bundle(data):
    if hashlib.sha256(data).hexdigest() != ARCHIVE_SHA256:
        raise ValueError("the archive does not match the pinned noVNC v1.7.0 release")
    files = {}
    prefix = f"noVNC-{VERSION}/"
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as source:
        for member in source:
            if not member.isfile() or not member.name.startswith(prefix):
                continue
            name = member.name[len(prefix):]
            if (name.startswith(("core/", "vendor/")) and name.endswith(".js")
                    or name == "LICENSE.txt" or name.startswith("docs/LICENSE.")
                    or name == "vendor/pako/LICENSE"):
                files[name] = source.extractfile(member).read().decode("utf-8")
    return json.dumps(files, sort_keys=True, ensure_ascii=True, separators=(",", ":")).encode("ascii")


def install(destination, archive=None):
    with archive.open("rb") if archive else urllib.request.urlopen(ARCHIVE_URL, timeout=45) as stream:
        data = bundle(stream.read(2 * 1024 * 1024))
    destination.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=destination.parent, delete=False) as tmp:
        path = Path(tmp.name)
    try:
        path.write_bytes(data)
        path.chmod(0o644)
        try:
            os.link(path, destination)
        except FileExistsError:
            if not destination.is_file() or destination.read_bytes() != data:
                raise ValueError(f"{destination} already exists and differs; choose a new file") from None
    finally:
        path.unlink(missing_ok=True)
    return hashlib.sha256(data).hexdigest()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("destination", type=Path, help="output file for goldenhoopd --desktop-assets")
    parser.add_argument("--archive", type=Path, help="install from an already downloaded noVNC archive")
    args = parser.parse_args()
    print(f"{install(args.destination, args.archive)}  {args.destination}")
