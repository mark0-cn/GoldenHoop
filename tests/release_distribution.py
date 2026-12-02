"""Build and validate the exact downloadable client and agent package set."""
import argparse
from contextlib import ExitStack
from datetime import datetime, timezone
import gzip
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import socket
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib

from m4_stage_report import require
from m6_stage_report import disk_sha


ARTIFACT = "goldenhoop-distribution-candidate"
RECEIPT = "GOLDENHOOP-DISTRIBUTION.json"
IMAGE = "goldenhoop-agent-linux-amd64.tar.gz"
IMAGE_SBOM = "goldenhoop-agent.spdx.json"
BUILD_SBOM = "goldenhoop-build-inputs.spdx.json"
SDK_CRATES = ("goldenhoop-protocol", "goldenhoop-policy", "goldenhoop-credentials", "goldenhoop-client")
PREVIOUS = "9d2fcce12ef77815e62173f54e6a191328b18fa3"
CONTENT_ID = re.compile(r"sha256:[a-f0-9]{64}")
SHA = re.compile(r"[a-f0-9]{40}")


def run(*args, **kwargs):
    return subprocess.run(args, check=True, **kwargs)


def text(*args):
    return run(*args, capture_output=True, text=True, timeout=30).stdout.strip()


def python_version(version):
    if "-" not in version:
        return version
    core, qualifier = version.split("-", 1)
    name, number = qualifier.split(".", 1)
    return core + {"alpha": "a", "beta": "b", "rc": "rc"}[name] + number


def wheel(version):
    return f"goldenhoop-{python_version(version)}-py3-none-any.whl"


def files(version):
    return {IMAGE, IMAGE_SBOM, BUILD_SBOM, wheel(version), *(f"{p}-{version}.crate" for p in SDK_CRATES)}


def build_sbom(repo, revision):
    lock = tomllib.loads((repo / "Cargo.lock").read_text(encoding="utf-8"))
    packages = []
    for i, item in enumerate(lock["package"], 1):
        if not item.get("checksum"):
            continue
        packages.append({
            "SPDXID": f"SPDXRef-Cargo-{i}", "name": item["name"], "versionInfo": item["version"],
            "downloadLocation": "NOASSERTION", "filesAnalyzed": False,
            "checksums": [{"algorithm": "SHA256", "checksumValue": item["checksum"]}],
            "licenseConcluded": "NOASSERTION", "licenseDeclared": "NOASSERTION",
            "copyrightText": "NOASSERTION", "externalRefs": [
                {"referenceCategory": "PACKAGE-MANAGER", "referenceType": "purl",
                 "referenceLocator": f"pkg:cargo/{item['name']}@{item['version']}"},
            ],
        })
    return {
        "spdxVersion": "SPDX-2.3", "dataLicense": "CC0-1.0", "SPDXID": "SPDXRef-DOCUMENT",
        "name": "GoldenHoop locked Rust build inputs",
        "documentNamespace": f"https://github.com/mark0-cn/GoldenHoop/spdx/build-inputs/{revision}",
        "creationInfo": {"created": datetime.fromtimestamp(
            int(text("git", "-C", str(repo), "show", "-s", "--format=%ct", revision)), timezone.utc
        ).strftime("%Y-%m-%dT%H:%M:%SZ"),
                         "creators": ["Tool: GoldenHoop release distribution"]},
        "comment": "Registry inputs in the exact workspace lockfile; includes build, test and platform-specific crates.",
        "packages": packages,
        "relationships": [{"spdxElementId": "SPDXRef-DOCUMENT", "relationshipType": "DESCRIBES",
                           "relatedSpdxElement": row["SPDXID"]} for row in packages],
    }


def read_receipt(path, version, revision, run_id, attempt, host_sha):
    receipt = path / RECEIPT
    require(receipt.is_file() and not receipt.is_symlink() and 0 < receipt.stat().st_size <= 16 * 1024,
            "missing distribution receipt")
    data = json.loads(receipt.read_bytes())
    expected = {"format": 1, "source_commit": revision, "version": version, "run_id": str(run_id),
                "run_attempt": str(attempt), "host_archive_sha256": host_sha,
                "previous_sdk_source": PREVIOUS, "profile": "local-runc-dev", "cleanup": "complete",
                "clients": ["python_previous", "python_candidate", "rust_previous", "rust_candidate"]}
    require(all(data.get(k) == value for k, value in expected.items())
            and CONTENT_ID.fullmatch(data.get("image_id", "")), "distribution identity or cleanup differs")
    assets = files(version)
    require(set(data["files"]) == assets and {p.name for p in path.iterdir()} == assets | {RECEIPT},
            "unexpected distribution files")
    for name in assets:
        asset = path / name
        require(asset.is_file() and not asset.is_symlink() and 0 < asset.stat().st_size <= 512 * 1024**2
                and data["files"][name] == disk_sha(asset), f"distribution file changed: {name}")
    for name in (IMAGE_SBOM, BUILD_SBOM):
        sbom = json.loads((path / name).read_bytes())
        require(sbom["spdxVersion"] == "SPDX-2.3" and sbom["packages"], f"empty SPDX package inventory: {name}")
    return data


def prepare_sdks(repo, stage, out, version, revision):
    target = repo / "target"
    env = {**os.environ, "CARGO_TARGET_DIR": str(target),
           "SOURCE_DATE_EPOCH": text("git", "-C", str(repo), "show", "-s", "--format=%ct", revision),
           "PIP_DISABLE_PIP_VERSION_CHECK": "1", "PIP_NO_CACHE_DIR": "1"}
    old = stage / "previous"
    old.mkdir()
    run("git", "-C", str(repo), "fetch", "--no-tags", "--depth=1", "origin", PREVIOUS, timeout=120)
    with (stage / "previous.tar").open("xb") as archive:
        run("git", "-C", str(repo), "archive", PREVIOUS, stdout=archive, timeout=30)
    with tarfile.open(stage / "previous.tar", "r") as archive:
        archive.extractall(old, filter="data")
    require(tomllib.loads((old / "Cargo.toml").read_text())["workspace"]["package"]["version"] == "0.1.0-alpha.1",
            "unexpected previous SDK version")
    tokio = next(item["version"] for item in tomllib.loads((repo / "Cargo.lock").read_text())["package"]
                 if item["name"] == "tokio")

    run(sys.executable, "-m", "venv", str(stage / "python-build"), timeout=60)
    builder = stage / "python-build/bin/python"
    run(builder, "-m", "pip", "install", "build==1.3.0", "setuptools==80.9.0", "wheel==0.45.1",
        env=env, timeout=150)
    py = stage / "candidate-python"
    shutil.copytree(repo / "sdk/python", py, ignore=shutil.ignore_patterns("build", "*.egg-info", "__pycache__"))
    run(builder, "-m", "build", "--wheel", "--no-isolation", "--outdir", out, py, env=env, timeout=90)
    require((out / wheel(version)).is_file(), "unexpected Python wheel version")
    python = []
    for kind, spec, ver in (("previous", old / "sdk/python", "0.1.0a1"),
                            ("candidate", out / wheel(version), python_version(version))):
        prefix = stage / f"python-{kind}"
        run(sys.executable, "-m", "venv", prefix, timeout=60)
        interpreter = prefix / "bin/python"
        run(interpreter, "-m", "pip", "install", "httpx==0.28.1", spec, env=env, timeout=150)
        python.append([interpreter, repo / "tests/release_sdk_smoke.py", ver])

    args = [arg for package in SDK_CRATES for arg in ("-p", package)]
    run("cargo", "package", "--locked", *args, env=env, cwd=repo, timeout=900)
    local_packages = stage / "crates"
    local_packages.mkdir()
    for package in SDK_CRATES:
        name = f"{package}-{version}.crate"
        path = out / name
        shutil.copyfile(target / "package" / name, path)
        with tarfile.open(path, "r:gz") as blob:
            blob.extractall(local_packages, filter="data")
    rust = []
    for kind in ("previous", "candidate"):
        project = stage / f"rust-{kind}"
        (project / "src").mkdir(parents=True)
        shutil.copyfile(repo / "tests/release_sdk_smoke.rs", project / "src/main.rs")
        manifest = (f'[package]\nname = "release-sdk-{kind}"\nversion = "0.0.0"\nedition = "2024"\n'
                    f'[dependencies]\ntokio = {{ version = "={tokio}", features = ["macros", "rt"] }}\n')
        if kind == "previous":
            manifest += f'goldenhoop-client = {{ path = {json.dumps(str(old / "crates/client"))} }}\n'
            shutil.copyfile(old / "Cargo.lock", project / "Cargo.lock")
        else:
            manifest += f'goldenhoop-client = "={version}"\n[patch.crates-io]\n'
            manifest += "".join(f'{name} = {{ path = {json.dumps(str(local_packages / (name + "-" + version)))} }}\n'
                                for name in SDK_CRATES)
            shutil.copyfile(repo / "Cargo.lock", project / "Cargo.lock")
        (project / "Cargo.toml").write_text(manifest, encoding="utf-8")
        run("cargo", "build", "--manifest-path", project / "Cargo.toml", env=env, cwd=project, timeout=900)
        binary = stage / f"release-sdk-{kind}"
        shutil.copyfile(target / "debug" / binary.name, binary)
        binary.chmod(0o755)
        rust.append([binary])
    return python + rust


def reimport_image(out, tag, owner):
    image = text("docker", "image", "inspect", "--format", "{{.Id}}", tag)
    require(CONTENT_ID.fullmatch(image)
            and text("docker", "image", "inspect", "--format", '{{index .Config.Labels "dev.goldenhoop.fixture"}}', tag) == owner,
            "unowned candidate image")
    require(not text("docker", "ps", "-aq", "--filter", "ancestor=" + tag), "candidate still has users")
    with tempfile.TemporaryFile() as stream:
        run("docker", "image", "save", tag, stdout=stream, timeout=180)
        stream.seek(0)
        with (out / IMAGE).open("xb") as dest, gzip.GzipFile(filename="", mode="wb", fileobj=dest, mtime=0) as compress:
            shutil.copyfileobj(stream, compress)
    run("docker", "image", "rm", tag, timeout=60)
    with (out / IMAGE).open("rb") as stream:
        run("docker", "image", "load", stdin=stream, timeout=180)
    require(text("docker", "image", "inspect", "--format", "{{.Id}}", tag) == image,
            "loaded archive differs from tested agent image")
    return image


def stop(proc):
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=20)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=10)


def smoke(stage, bundle, image, clients):
    with socket.socket() as port:
        port.bind(("127.0.0.1", 0))
        bind = f"127.0.0.1:{port.getsockname()[1]}"
    worker_env = {k: os.environ[k] for k in ("PATH", "HOME") if k in os.environ}
    client_env = {**worker_env, "GOLDENHOOP_ENDPOINT": "http://" + bind,
                  "GOLDENHOOP_API_TOKEN": secrets.token_hex(32)}
    bin_dir = bundle / "bin"
    cli = bin_dir / "goldenhoop"
    database = stage / "cold.db"
    daemon = [bin_dir / "goldenhoopd", "--database", database]

    def api(*args):
        return json.loads(run(cli, *args, env=client_env, capture_output=True, timeout=25).stdout)

    def wait_for(callback):
        for _ in range(60):
            try:
                result = callback()
                if result:
                    return result
            except (subprocess.CalledProcessError, subprocess.TimeoutExpired):
                pass
            time.sleep(0.5)
        raise RuntimeError("packaged service did not become ready")

    with ExitStack() as cleanup:
        logs = cleanup.enter_context((stage / "services.log").open("xb"))
        api_proc = subprocess.Popen([*daemon, "api", "--bind", bind], env=client_env,
                                    stdout=logs, stderr=logs, cwd=stage)
        cleanup.callback(stop, api_proc)
        health = wait_for(lambda: api("doctor")["health"])
        installation = health["installation_id"]
        require(re.fullmatch(r"[a-f0-9-]{36}", installation), "invalid installation identity")
        label = "label=dev.goldenhoop.installation=" + installation

        def collect_volumes():
            for name in text("docker", "volume", "ls", "-q", "--filter", label).splitlines():
                owner = text("docker", "volume", "inspect", "--format",
                             '{{index .Labels "dev.goldenhoop.installation"}} {{index .Labels "dev.goldenhoop.role"}}', name)
                require(owner == installation + " agent-bundle", "unexpected retained volume")
                run("docker", "volume", "rm", name, timeout=20)
            for resource in ("volume", "network"):
                require(not text("docker", resource, "ls", "-q", "--filter", label), f"retained {resource}")
            require(not text("docker", "ps", "-aq", "--filter", label), "retained sandbox containers")
        cleanup.callback(collect_volumes)
        worker = subprocess.Popen([*daemon, "worker", "--agent-image", image, "--allow-runc-development",
                                   "--artifact-backend", "local", "--artifact-root", stage / "artifacts"],
                                  env=worker_env, stdout=logs, stderr=logs, cwd=stage)
        cleanup.callback(stop, worker)
        run("docker", "pull", "debian:bookworm-slim", timeout=180)
        wait_for(lambda: any(p["id"] == "local-runc-dev" and p["availability"] == "available"
                             for p in api("profiles")))
        try:
            for command in clients:
                run(*command, cwd=stage, env=client_env, timeout=180)
            sandbox_page = api("list")
            items = sandbox_page["items"]
            require(not sandbox_page["next_cursor"] and len(items) == 4
                    and all(row["state"] == "terminated" and row["cleanup"] == "complete"
                            for row in items), "SDK lifecycle or cleanup differs")
            doctor = api("doctor")
            require(doctor["health"]["worker_ready"] and not doctor["sandboxes"] and doctor["scanned"] == 4,
                    "packaged doctor did not observe the collected sandboxes")
        finally:
            # This fresh control database only contains sandboxes from this fixture.
            for item in api("list")["items"]:
                if item["cleanup"] != "complete":
                    run(cli, "delete", item["id"], env=client_env, timeout=75, stdout=subprocess.DEVNULL)


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    for name in ("bundle", "host-archive", "output", "scratch", "image-sbom"):
        ap.add_argument("--" + name, type=Path, required=True)
    for name in ("revision", "tag", "owner", "run-id", "run-attempt"):
        ap.add_argument("--" + name, required=True)
    args = ap.parse_args()
    require(SHA.fullmatch(args.revision) and text("git", "rev-parse", "HEAD") == args.revision,
            "distribution checkout does not match the candidate")
    repo = Path.cwd()
    version = tomllib.loads((repo / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]
    out = args.output.resolve()
    host_sha = disk_sha(args.host_archive)
    with tempfile.TemporaryDirectory(prefix="distribution-", dir=args.scratch) as work:
        stage = Path(work)
        payload = stage / "payload"
        payload.mkdir()
        shutil.copyfile(args.image_sbom, payload / IMAGE_SBOM)
        (payload / BUILD_SBOM).write_text(json.dumps(build_sbom(repo, args.revision), indent=2) + "\n",
                                           encoding="utf-8")
        clients = prepare_sdks(repo, stage, payload, version, args.revision)
        image = reimport_image(payload, args.tag, args.owner)
        smoke(stage, args.bundle.resolve(), image, clients)
        data = {"format": 1, "source_commit": args.revision, "version": version,
                "run_id": args.run_id, "run_attempt": args.run_attempt, "host_archive_sha256": host_sha,
                "previous_sdk_source": PREVIOUS, "profile": "local-runc-dev", "image_id": image,
                "cleanup": "complete",
                "clients": ["python_previous", "python_candidate", "rust_previous", "rust_candidate"],
                "files": {name: disk_sha(payload / name) for name in sorted(files(version))}}
        (payload / RECEIPT).write_text(json.dumps(data, indent=2, sort_keys=True) + "\n", encoding="utf-8")
        read_receipt(payload, version, args.revision, args.run_id, args.run_attempt, host_sha)
        require(not out.exists(), "candidate output already exists")
        payload.rename(out)


if __name__ == "__main__":
    main()
