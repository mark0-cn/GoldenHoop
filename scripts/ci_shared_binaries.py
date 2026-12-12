"""Package the exact executable and data files consumed by the shared CI jobs."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
import zipfile


HARNESS = "target/release/goldenhoop-ci-gvisor-test"
IDENTITY = "build.json"


def files(family, source_tools):
    if family == "languages" and source_tools == "false":
        return {"target/ci-fixtures/languages-agent.tar": 0o644}
    if family == "network" and source_tools == "false":
        paths = ["target/debug/" + name for name in (
            "goldenhoopd", "goldenhoop", "examples/network_allocation", "examples/network_policy",
            "examples/quarantine_readback", "examples/credential_contract",
        )]
        return {**dict.fromkeys(paths, 0o755), "target/ci-fixtures/network-images.tar": 0o644}
    if family == "gvisor" and source_tools in ("true", "false"):
        paths = {HARNESS: 0o755}
        if source_tools == "true":
            paths.update({"target/release/" + name: 0o755 for name in (
                "goldenhoopd", "goldenhoop", "goldenhoop-kube-operator", "goldenhoop-kube-node-route",
                "goldenhoop-ci-gvisor-guard",
            )})
            paths["target/ci-fixtures/gvisor-agent.tar"] = 0o644
        return paths
    raise ValueError(f"invalid build selection: {family}/{source_tools}")


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def pack(root, bundle, scope, attempt):
    with zipfile.ZipFile(bundle, "x", zipfile.ZIP_DEFLATED, compresslevel=1) as archive:
        archive.writestr(IDENTITY, json.dumps({**scope, "attempt": attempt}))
        for name, mode in files(scope["family"], scope["source_tools"]).items():
            path = root / name
            info = path.stat()
            if (path != path.resolve() or not stat.S_ISREG(info.st_mode) or not info.st_size
                    or (os.name == "posix" and mode == 0o755 and not info.st_mode & stat.S_IXUSR)):
                raise ValueError(f"missing or invalid build output: {name}")
            archive.write(path, name)
    return digest(bundle)


def restore(root, bundle, scope, current_attempt, sha256):
    if bundle.is_symlink() or not bundle.is_file() or sha256 != digest(bundle):
        raise ValueError("invalid bundle SHA-256")
    paths = files(scope["family"], scope["source_tools"])
    with zipfile.ZipFile(bundle) as archive:
        names = archive.namelist()
        if len(names) != len(set(names)) or set(names) != {*paths, IDENTITY}:
            raise ValueError("unexpected bundle contents")
        if archive.getinfo(IDENTITY).file_size > 1024:
            raise ValueError("invalid build identity")
        owner = json.loads(archive.read(IDENTITY))
        attempt = owner.pop("attempt")
        # A consumer-only rerun uses the original producer output, never a future attempt.
        if owner != scope or type(attempt) is not int or not 1 <= attempt <= current_attempt:
            raise ValueError("bundle belongs to a different build")
        for name in paths:
            info = archive.getinfo(name)
            destination = root / name
            if (not stat.S_ISREG(info.external_attr >> 16) or not info.file_size
                    or destination.resolve() != destination or destination.exists()):
                raise ValueError(f"invalid bundle member or occupied destination: {name}")
        # Install only explicitly named files. Never apply permissions or paths from the ZIP.
        created = []
        try:
            for name, mode in paths.items():
                destination = root / name
                destination.parent.mkdir(parents=True, exist_ok=True)
                with archive.open(name) as source, destination.open("xb") as out:
                    created.append(destination)
                    shutil.copyfileobj(source, out, length=1024 * 1024)
                destination.chmod(mode)
        except BaseException:
            for path in created:
                path.unlink()
            raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("pack", "restore"))
    parser.add_argument("family", choices=("network", "gvisor", "languages"))
    parser.add_argument("source_tools", choices=("true", "false"))
    parser.add_argument("bundle", type=Path)
    parser.add_argument("sha256", nargs="?")
    args = parser.parse_args()
    scope = {"revision": os.environ["GITHUB_SHA"], "run": os.environ["GITHUB_RUN_ID"],
             "family": args.family, "source_tools": args.source_tools}
    attempt = int(os.environ["GITHUB_RUN_ATTEMPT"])
    if args.mode == "pack":
        print("sha256=" + pack(Path.cwd(), args.bundle, scope, attempt))
    else:
        restore(Path.cwd(), args.bundle, scope, attempt, args.sha256)


if __name__ == "__main__":
    main()
