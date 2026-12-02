"""Build and validate the exact downloadable client and agent package set."""
import argparse
from contextlib import ExitStack
from datetime import datetime, timezone
import gzip
import hashlib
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
CONTENT_ID = re.compile(r"sha256:[a-f0-9]{64}")
SHA = re.compile(r"[a-f0-9]{40}")
REPOSITORY = Path(__file__).resolve().parents[1]


def release_order(version):
    match = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)(?:-(alpha|beta|rc)\.([1-9][0-9]*))?", version)
    require(match, "invalid compatibility release version")
    return (*map(int, match.group(1, 2, 3)), {"alpha": 0, "beta": 1, "rc": 2, None: 3}[match[4]],
            int(match[5] or 0))


def compatibility_baseline(version, repo=REPOSITORY):
    catalog = json.loads((repo / "packaging/releases.json").read_bytes())
    published, retired = catalog["published"], catalog.get("retired", [])
    candidate = release_order(version)
    entries = sorted(published + retired, key=lambda entry: release_order(entry["version"]))
    require(len({entry["version"] for entry in entries}) == len(entries), "release versions must be unique")
    for entry in published:
        require(SHA.fullmatch(entry["source_commit"])
                and re.fullmatch(r"[a-f0-9]{64}", entry.get("manifest_sha256", "")),
                "invalid published release identity")
    for entry in retired:
        require(set(entry) == {"source_commit", "version"} and SHA.fullmatch(entry["source_commit"]),
                "invalid retired source baseline")
    older = [entry for entry in entries if release_order(entry["version"]) < candidate]
    require(older, "no earlier SDK compatibility baseline")
    return older[-1]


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
                "previous_sdk_source": compatibility_baseline(version)["source_commit"],
                "profile": "local-runc-dev", "cleanup": "complete",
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


def extract_crates(directory, version, packages):
    directory.mkdir()
    for package in SDK_CRATES:
        path = packages / f"{package}-{version}.crate"
        with tarfile.open(path, "r:gz") as blob:
            blob.extractall(directory, filter="data")


def download_previous(baseline, destination):
    version = baseline["version"]
    origin = f"https://github.com/mark0-cn/GoldenHoop/releases/download/v{version}"

    def download(name, expected, limit):
        file = destination / name
        run("curl", "--fail", "--location", "--proto", "=https", "--proto-redir", "=https",
            "--silent", "--show-error", "--retry", "2", "--max-time", "50", "--max-filesize",
            str(limit), "--output", file, f"{origin}/{name}", timeout=160)
        require(0 < file.stat().st_size <= limit and disk_sha(file) == expected,
                f"previous SDK package digest changed: {name}")
        return file

    release = json.loads(download("GOLDENHOOP-RELEASE.json", baseline["manifest_sha256"], 64 * 1024).read_bytes())
    require(release["format"] == 2 and release["version"] == version
            and release["source_commit"] == baseline["source_commit"]
            and release["repository"] == "mark0-cn/GoldenHoop", "previous release identity differs")
    for name in (wheel(version), *(f"{package}-{version}.crate" for package in SDK_CRATES)):
        download(name, release["files"][name]["sha256"], 8 * 1024**2)


def prepare_sdks(repo, stage, out, version, revision):
    target = repo / "target"
    env = {**os.environ, "CARGO_TARGET_DIR": str(target),
           "SOURCE_DATE_EPOCH": text("git", "-C", str(repo), "show", "-s", "--format=%ct", revision),
           "PIP_DISABLE_PIP_VERSION_CHECK": "1", "PIP_NO_CACHE_DIR": "1"}
    old = stage / "previous"
    old.mkdir()
    baseline = compatibility_baseline(version, repo)
    previous = baseline["source_commit"]
    previous_version = baseline["version"]
    run("git", "-C", str(repo), "fetch", "--no-tags", "--depth=1", "origin", previous, timeout=120)
    previous_lock = old / "Cargo.lock"
    if "manifest_sha256" in baseline:
        download_previous(baseline, old)
        extract_crates(old / "crates", previous_version, old)
        with previous_lock.open("xb") as lock:
            run("git", "-C", str(repo), "show", f"{previous}:Cargo.lock", stdout=lock, timeout=30)
        previous_python = old / wheel(previous_version)
    else:
        # Withdrawn releases are tested from their exact source, without downloading packages.
        with (stage / "previous.tar").open("xb") as archive:
            run("git", "-C", str(repo), "archive", previous, stdout=archive, timeout=30)
        with tarfile.open(stage / "previous.tar", "r") as archive:
            archive.extractall(old, filter="data")
        require(tomllib.loads((old / "Cargo.toml").read_text())["workspace"]["package"]["version"] == previous_version,
                "unexpected previous SDK version")
        previous_python = old / "sdk/python"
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
    for kind, spec, ver in (("previous", previous_python, python_version(previous_version)),
                            ("candidate", out / wheel(version), python_version(version))):
        prefix = stage / f"python-{kind}"
        run(sys.executable, "-m", "venv", prefix, timeout=60)
        interpreter = prefix / "bin/python"
        run(interpreter, "-m", "pip", "install", "httpx==0.28.1", spec, env=env, timeout=150)
        python.append([interpreter, repo / "tests/release_sdk_smoke.py", ver])

    args = [arg for package in SDK_CRATES for arg in ("-p", package)]
    run("cargo", "package", "--locked", *args, env=env, cwd=repo, timeout=900)
    local_packages = stage / "crates"
    for package in SDK_CRATES:
        name = f"{package}-{version}.crate"
        path = out / name
        shutil.copyfile(target / "package" / name, path)
    extract_crates(local_packages, version, out)
    rust = []
    for kind in ("previous", "candidate"):
        project = stage / f"rust-{kind}"
        (project / "src").mkdir(parents=True)
        shutil.copyfile(repo / "tests/release_sdk_smoke.rs", project / "src/main.rs")
        manifest = (f'[package]\nname = "release-sdk-{kind}"\nversion = "0.0.0"\nedition = "2024"\n'
                    f'[dependencies]\ntokio = {{ version = "={tokio}", features = ["macros", "rt"] }}\n')
        if kind == "previous" and "manifest_sha256" not in baseline:
            manifest += f'goldenhoop-client = {{ path = {json.dumps(str(old / "crates/client"))} }}\n'
        else:
            selected, packages = (previous_version, old / "crates") if kind == "previous" else (version, local_packages)
            manifest += f'goldenhoop-client = "={selected}"\n[patch.crates-io]\n'
            manifest += "".join(f'{name} = {{ path = {json.dumps(str(packages / (name + "-" + selected)))} }}\n'
                                for name in SDK_CRATES)
        shutil.copyfile(previous_lock if kind == "previous" else repo / "Cargo.lock", project / "Cargo.lock")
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
        config = agent_config(stream, tag)
        stream.seek(0)
        with (out / IMAGE).open("xb") as dest, gzip.GzipFile(filename="", mode="wb", fileobj=dest, mtime=0) as compress:
            shutil.copyfileobj(stream, compress)
    run("docker", "image", "rm", tag, timeout=60)
    with (out / IMAGE).open("rb") as stream:
        run("docker", "image", "load", stdin=stream, timeout=180)
    loaded = text("docker", "image", "inspect", "--format", "{{.Id}}", tag)
    require(CONTENT_ID.fullmatch(loaded), "loaded image has no local identity")
    if loaded != image:
        # The classic store exposes the config digest; containerd exposes its
        # stored descriptor. Compare OCI config content across storage formats.
        with tempfile.TemporaryFile() as stream:
            run("docker", "image", "save", tag, stdout=stream, timeout=180)
            stream.seek(0)
            require(agent_config(stream, tag) == config, "loaded archive differs from tested agent image")
    return loaded, config


def agent_config(stream, tag):
    with tarfile.open(fileobj=stream, mode="r:*") as archive:
        images = json.load(archive.extractfile("manifest.json"))
        require(len(images) == 1 and images[0]["RepoTags"] == [tag], "expected the one tagged agent image")
        member = archive.getmember(images[0]["Config"])
        require(member.isfile() and 0 < member.size <= 128 * 1024, "unexpected agent config size")
        config = archive.extractfile(member).read()
        image = json.loads(config)
        require(image["os"] == "linux" and image["architecture"] == "amd64", "unexpected agent platform")
        return "sha256:" + hashlib.sha256(config).hexdigest()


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
        image, config = reimport_image(payload, args.tag, args.owner)
        smoke(stage, args.bundle.resolve(), image, clients)
        data = {"format": 1, "source_commit": args.revision, "version": version,
                "run_id": args.run_id, "run_attempt": args.run_attempt, "host_archive_sha256": host_sha,
                "previous_sdk_source": compatibility_baseline(version, repo)["source_commit"],
                "profile": "local-runc-dev", "image_id": config,
                "cleanup": "complete",
                "clients": ["python_previous", "python_candidate", "rust_previous", "rust_candidate"],
                "files": {name: disk_sha(payload / name) for name in sorted(files(version))}}
        (payload / RECEIPT).write_text(json.dumps(data, indent=2, sort_keys=True) + "\n", encoding="utf-8")
        read_receipt(payload, version, args.revision, args.run_id, args.run_attempt, host_sha)
        require(not out.exists(), "candidate output already exists")
        payload.rename(out)


if __name__ == "__main__":
    main()
