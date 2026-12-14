"""Assemble and verify the installer from the actual outputs of its three producers."""
import argparse
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile
import tomllib

from uuid import UUID

from m4_stage_report import git_hashes, require
from m6_stage_report import HOST, HOST_BIN, HOST_FILES, KUBE, KUBE_BIN, KUBE_FILES, disk_sha, read_archive
from release_distribution import (
    ARTIFACT as DIST, COMPOSE, IMAGE, LAUNCHER, RECEIPT, SERVER_IMAGE, distribution_format, read_receipt,
)
import installer_dependency_release as offline_deps

ARTIFACT = "goldenhoop-installers-candidate"
DESKTOP_ARTIFACT = "goldenhoop-desktop-candidate"
INSTALL = "goldenhoop-install.sh"
PROOF = "installer-acceptance.json"
CLUSTER = "combined-gvisor-lifecycle.json"
COLD = "desktop-cold-install.json"
CLIENTS = "desktop-installed-clients.json"
TEMPLATE = "packaging/installer/goldenhoop-install.sh"
ENGLISH = b"@GOLDENHOOP_INSTALLER_ENGLISH@"
CATALOG = "packaging/installer/en.json"
BOOTSTRAP_SOURCES = {
    b"@GOLDENHOOP_INSTALLER_HTTPS_MENU@": "packaging/installer/https.sh",
    b"@GOLDENHOOP_INSTALLER_HTTPS_ACCESS@": "packaging/installer/https_access.py",
    b"@GOLDENHOOP_INSTALLER_WIZARD@": "packaging/installer/wizard.sh",
    b"@GOLDENHOOP_INSTALLER_MANAGEMENT@": "packaging/installer/management.sh",
    b"@GOLDENHOOP_INSTALLER_AGENT_TOOLS@": "packaging/installer/agent_tools.sh",
    b"@GOLDENHOOP_INSTALLER_CLUSTER_MENU@": "packaging/installer/cluster_menu.sh",
    b"@GOLDENHOOP_INSTALLER_DEPLOYMENT_PLAN@": "packaging/installer/deployment_plan.sh",
    b"@GOLDENHOOP_INSTALLER_OPERATIONS@": "packaging/installer/operations.sh",
    b"@GOLDENHOOP_INSTALLER_MANAGED_DATA@": "packaging/installer/managed_data.py",
    b"@GOLDENHOOP_INSTALLER_DOWNLOAD@": "packaging/installer/installer_download.py",
    b"@GOLDENHOOP_INSTALLER_BOOTSTRAP@": "packaging/installer/bootstrap.py",
    b"@GOLDENHOOP_INSTALLER_CLUSTER_BOOTSTRAP@": "packaging/installer/cluster_bootstrap.py",
    b"@GOLDENHOOP_INSTALLER_CLUSTER_RUNTIME@": "packaging/installer/cluster_runtime.py",
    b"@GOLDENHOOP_INSTALLER_CLUSTER_RECOVERY@": "packaging/installer/cluster_recovery.py",
    b"@GOLDENHOOP_INSTALLER_CLUSTER_STORAGE@": "packaging/installer/cluster_storage.py",
    b"@GOLDENHOOP_INSTALLER_OFFLINE_DEPS@": "packaging/installer/offline_deps.py",
}
OVERLAP_SOURCES = {"tests/installer_combined_menu.py", "tests/cluster_installer_gateway.py",
                   "crates/kubernetes/src/reservation/tests/node_route/exit.rs"}
MAX = 2**31 - 1  # Strictly below GitHub's 2 GiB limit for a single release asset.
VERSION = re.compile(r"(?:0|[1-9]\d*)(?:\.(?:0|[1-9]\d*)){2}(?:-(?:alpha|beta|rc)\.[1-9]\d*)?", re.ASCII)


NATIVE_ENTRY = "goldenhoop-install-linux-amd64"


def native_entry(root, build=False):
    """Bind the offline-capable executable to the exact rendered shell entry point."""
    path = root / NATIVE_ENTRY
    script = (root / INSTALL).read_bytes()
    footer = script + len(script).to_bytes(8, "little") + b"GHWIZ001"
    if build:
        subprocess.run(["rustc", "--edition=2024", "--target", "x86_64-unknown-linux-musl", "-D", "warnings",
                        "-C", "linker=rust-lld", "-C", "linker-flavor=ld.lld", "-C", "link-self-contained=yes",
                        "-C", "opt-level=s", "-C", "panic=abort", "-C", "strip=symbols",
                        "packaging/installer/main.rs", "-o", path], check=True, timeout=120)
        with path.open("ab") as stream:
            stream.write(footer)
        path.chmod(0o755)
        subprocess.run([path, "--check"], check=True, timeout=60)
        subprocess.run([path, "--menu-v4"], input=b"0\n", check=True, timeout=60)
        if b"--lang en" in script:
            help_text = subprocess.check_output([path, "--lang", "en", "--help"], timeout=30)
            require(b"--mirror" in help_text and b"--lang en" in help_text, "native installer option routing failed")
    data = regular(path, 16 * 1024**2).read_bytes()
    require(data.startswith(b"\x7fELF\x02\x01") and data[18:20] == b"\x3e\x00" and data.endswith(footer),
            "native launcher does not contain the accepted installer")
    return disk_sha(path)


def names(version):
    require(VERSION.fullmatch(version), "invalid installer version")
    return (f"goldenhoop-desktop-linux-amd64-{version}.tar.gz",
            f"goldenhoop-offline-linux-amd64-{version}.tar.gz")


def dependencies(root, version):
    return {**{name + ".tar.gz": root / (name + "-candidate") / (name + ".tar.gz") for name in (HOST, KUBE)},
            **{name: root / DIST / name for name in (COMPOSE, IMAGE, LAUNCHER, RECEIPT, SERVER_IMAGE)},
            names(version)[0]: root / DESKTOP_ARTIFACT / names(version)[0]}


def sums(digests):
    return "".join(f"{value}  {key}\n" for key, value in sorted(digests.items())).encode("ascii")


def english_backend(template, catalog):
    """Translate literal messages at build time, before any input from the host."""
    source = template.decode("utf-8").split("# BEGIN installer messages\n", 1)[1].split("# END installer messages\n", 1)[0]
    strings = re.compile(r"""'[^'\n]*'|["][^"\n]*["]""")
    substitutions = re.compile(r"\$(?:\([^)]*\)|\{[^}]*\}|[A-Za-z0-9_]+)|\{[^{}]+\}|%[-\d]*[sqd]|\\(?:033|r|n)")
    used = set()

    def expand(match):
        quote = match[0][0]
        key = match[0][1:-1]
        if key not in catalog:
            return match[0]
        value = catalog[key]
        used.add(key)
        require(value and not any(char in value for char in (quote, "\n", "\r", chr(96))),
                f"invalid translation for {key}")
        # Compare format arguments including shell expansions and Python fields.
        require(sorted(substitutions.findall(key)) == sorted(substitutions.findall(value)),
                f"translation changes parameters: {key}")
        return quote + value + quote

    lines = []
    for line in source.splitlines(keepends=True):
        if not line.rstrip().endswith("# persisted"):
            line = strings.sub(expand, line)
            require(not re.search("[一-鿿]", line), f"missing installer translation: {line.strip()}")
        lines.append(line)
    require(used == set(catalog), f"obsolete installer messages: {sorted(set(catalog) - used)}")
    return "".join(lines).encode("utf-8")


def render(template, version, digests, bootstrap=None):
    names(version)
    for token, value in [(b"@GOLDENHOOP_VERSION@", version.encode()),
                         (b"@GOLDENHOOP_INSTALLER_DIGESTS@", sums(digests).rstrip(b"\n"))]:
        require(template.count(token) == 1, f"expected exactly one {token!r} in the installer")
        template = template.replace(token, value)
    for marker, path in BOOTSTRAP_SOURCES.items():
        if marker in template:
            body = (bootstrap[marker] if bootstrap is not None else
                    (Path(__file__).resolve().parents[1] / path).read_bytes().replace(b"\r\n", b"\n"))
            require(template.count(marker) == 1 and not any(
                line in (b"GOLDENHOOP_BOOTSTRAP", b"GOLDENHOOP_CLUSTER_BOOTSTRAP", b"GOLDENHOOP_CLUSTER_RUNTIME",
                         b"GOLDENHOOP_CLUSTER_STORAGE", b"GOLDENHOOP_CLUSTER_RECOVERY",
                         b"GOLDENHOOP_OFFLINE_DEPS", b"GOLDENHOOP_MANAGED_DATA", b"GOLDENHOOP_INSTALLER_DOWNLOAD", b"GOLDENHOOP_HTTPS_ACCESS")
                for line in body.splitlines()), "invalid embedded installer dependency helper")
            template = template.replace(marker, body.rstrip(b"\n"))
    if ENGLISH in template:
        translations = bootstrap[ENGLISH] if bootstrap is not None else (Path(__file__).resolve().parents[1] / CATALOG).read_bytes()
        template = template.replace(ENGLISH, english_backend(template, json.loads(translations)))
    require(len(template) <= 1024**2, "installer exceeds the native launcher limit")
    return template


def render_revision(repo, revision, version, digests):
    def source(path):
        return subprocess.check_output(["git", "show", f"{revision}:{path}"], cwd=repo, timeout=30)
    template = source(TEMPLATE)
    bootstrap = {m: source(p) for m, p in BOOTSTRAP_SOURCES.items() if m in template}
    if ENGLISH in template:
        bootstrap[ENGLISH] = source(CATALOG)
    return render(template, version, digests, bootstrap)


def combined_menu_path(template):
    # Select the evidence contract from the verified revision, never the submitted receipt.
    markers = [line for line in template.splitlines() if line.startswith(b"# installer-menu-contract")]
    if not markers:  # First installer release format: advanced > combined.
        return [3, 5, 1, 1, 1]
    if markers == [b"# installer-menu-contract: 4"]:
        return [5, 3, 2, 1, 1, 1]  # custom, role, paired, Docker, gVisor, scope
    if markers == [b"# installer-menu-contract: 3"]:
        return [7, 1, 3, 1, 1]
    require(markers == [b"# installer-menu-contract: 2"], "unknown or ambiguous installer menu contract")
    return [7, 1, 1, 1]


def regular(path, limit=MAX):
    require(not path.is_symlink() and path.is_file() and 0 < path.stat().st_size <= limit, f"invalid file: {path.name}")
    return path


def create_offline(path, inputs, hashes):
    checksums = sums(hashes)
    with path.open("xb") as dest, gzip.GzipFile(filename="", mode="wb", fileobj=dest, mtime=0,
                                                compresslevel=1) as gz, tarfile.open(fileobj=gz, mode="w|") as archive:
        for name in sorted([*inputs, "SHA256SUMS"]):
            item = tarfile.TarInfo(name)
            item.mode = 0o755 if name.endswith(".sh") else 0o644
            item.size = len(checksums) if name == "SHA256SUMS" else regular(inputs[name]).stat().st_size
            with (io.BytesIO(checksums) if name == "SHA256SUMS" else inputs[name].open("rb")) as stream:
                archive.addfile(item, stream)
    regular(path)


def verify_offline(path, hashes):
    expected = {**hashes, "SHA256SUMS": hashlib.sha256(sums(hashes)).hexdigest()}
    with tarfile.open(regular(path), "r|gz") as archive:
        for entry in archive:
            require(entry.name in expected and entry.type == tarfile.REGTYPE and 0 < entry.size <= MAX
                    and entry.mode == (0o755 if entry.name.endswith(".sh") else 0o644),
                    f"unexpected, duplicate or unsafe offline member: {entry.name}")
            with archive.extractfile(entry) as source:
                require(hashlib.file_digest(source, "sha256").hexdigest() == expected.pop(entry.name),
                        f"offline member differs from accepted producer: {entry.name}")
    require(not expected, "missing offline archive members")


def identity(revision, run_id, attempt, version):
    require(re.fullmatch(r"[0-9a-f]{40}", revision) and all(re.fullmatch(r"[1-9]\d*", str(n))
            for n in (run_id, attempt)) and VERSION.fullmatch(version), "invalid installer identity")
    return dict(source_commit=revision, run_id=str(run_id), run_attempt=str(attempt), version=version)


def verify(root, output, version, revision, run_id, attempt, repo, expected=None, desktop_attempt=None):
    desktop, offline = names(version)
    # Promotion downloads the desktop as part of the final installer artifact. All other
    # upstream package bytes are checked again against their independently accepted artifacts.
    inputs = dependencies(root, version)
    inputs[desktop] = output / desktop
    bound = {name: disk_sha(regular(path)) for name, path in inputs.items()}
    proof = json.loads(regular(output / PROOF, 64 * 1024).read_bytes())
    current = identity(revision, run_id, attempt, version)
    require(all(proof.get(k) == v for k, v in current.items()) and proof["dependencies"] == bound,
            "installer evidence differs from this release")
    metadata = subprocess.check_output(["git", "show", f"{revision}:Cargo.toml"], cwd=repo, timeout=30)
    schema = distribution_format(tomllib.loads(metadata.decode())["workspace"])
    native = schema >= 6
    files = {INSTALL, desktop, offline, PROOF, CLUSTER}
    if native:
        files.add(NATIVE_ENTRY)
    storage = {}
    if schema >= 7:
        storage = {name: disk_sha(regular(output / name)) for name in offline_deps.STORAGE_ASSETS.values()}
        files.update(storage)
    require({p.name for p in output.iterdir()} == files, "unexpected installer artifact")
    template = subprocess.check_output(["git", "show", f"{revision}:{TEMPLATE}"], cwd=repo, timeout=30)
    dep_pins = {}
    if offline_deps.active(repo, revision):
        dep_pins = offline_deps.pins(offline_deps.validate_records(proof["offline_dependency_packs"], version, revision, run_id, schema))
    else:
        require("offline_dependency_packs" not in proof, "historical installer cannot claim extra offline packages")
    require(regular(output / INSTALL, 1024**2).read_bytes() == render_revision(repo, revision, version, {**bound, **dep_pins, **storage}),
            "rendered installer differs from its source and inputs")
    public = {name: disk_sha(regular(output / name)) for name in (INSTALL, desktop, offline)}
    if native:
        public[NATIVE_ENTRY] = native_entry(output)
    public.update(storage)
    require(proof["assets"] == public and (expected is None or proof == expected), "installer acceptance changed")
    want = {**identity(revision, run_id, desktop_attempt or attempt, version), "archive_sha256": bound[desktop],
            "result": "passed", "kernel": "kvm", "install": True, "doctor": True, "smoke": True, "uninstall": True}
    clients = proof["installed_clients"]
    browser, host = clients["browser"], clients["kvm_host"]
    platform = (browser["os"], browser["channel"])
    require(host["os"] == "Linux" and host["kernel"] and host["machine"] == "x86_64" and browser["version"]
            and platform in (("Windows","msedge"), ("Linux","chrome"), ("Linux","chromium"))
            and clients["windows_edge_against_kvm"] is (platform == ("Windows","msedge"))
            and clients["linux_chrome_against_kvm"] is (platform == ("Linux","chrome")),
            "incorrect browser identity or KVM host")
    require(clients["source_commit"] == revision and UUID(clients["installation_id"]).int
            and clients["result"] == "passed" and clients["completed_kvm_cycles"] == 2 and clients["browser_generations"] == 3
            and clients["same_process"] is True and clients["python_rust"] is True
            and clients["public_cleanup"] == clients["native_cleanup"] == "complete"
            and re.fullmatch("[a-f0-9]{64}", clients["sha256"]), "missing installed KVM client evidence")
    cold = proof["desktop_cold_install"]
    commands = cold.get("commands_only", {})
    install_id, sandbox = commands.get("installation_id"), commands.get("sandbox_id")
    require(isinstance(install_id, str) and UUID(install_id).int and install_id != clients["installation_id"]
            and isinstance(sandbox, str) and UUID(sandbox).int and commands == {
                "installation_id": install_id, "sandbox_id": sandbox, "profile":"local-firecracker", "command":True,
                "files":"verified", "cleanup":"complete", "anonymous_http_status":401, "desktop_http_status":404, "retired":install_id}
            and commands["command"] is True, "missing independent command-only KVM install, execution or collection")
    require(cold == {**want, "clients_sha256": clients["sha256"], "commands_only":commands},
            "missing exact desktop cold-install evidence")
    require(proof["offline_cold_install"] == {"network": "loopback-only", "initial_images": 0,
            "engine": "isolated", "runtime": "runsc", "command": "goldenhoop-offline-ok", "cleanup": "complete",
            "archive_sha256": public[offline]}, "missing exact Docker offline cold-install evidence")
    combined = proof["combined"]
    require(combined["local_smoke"] == "passed" and combined["cleanup"] == "complete" and combined["runtime"] == "runsc"
            and combined["command"] == "both-gvisor-ok" and UUID(combined["installation_id"]).int
            and UUID(combined["sandbox_id"]).int, "missing local dual-runtime installation proof")
    # This second run used the actual installer menu before the original public
    # gVisor workload; merely applying its administrative scope is insufficient.
    from m6_stage_report import verify_kube
    raw = regular(output / CLUSTER, 8 * 1024**2)
    observed = json.loads(raw.read_bytes())
    expected_sources = git_hashes(repo, revision, OVERLAP_SOURCES)
    require(all(observed.get("source_files_sha256", {}).get(path) == sha for path, sha in expected_sources.items()),
            "combined workload drivers differ from the verified checkout")
    simultaneous = proof["local_and_cluster"]
    require(disk_sha(raw) == simultaneous["report_sha256"] and observed["source_commit"] == revision
            and observed["result"] == "passed" and simultaneous["menu"] == combined_menu_path(template)
            and all(type(n) is int for n in simultaneous["menu"])
            and simultaneous["local_before"] == simultaneous["local_after"]
            and re.fullmatch("[0-9a-f]{64}", simultaneous["local_after"]["container_id"])
            and simultaneous["local_after"]["started_at"] and UUID(simultaneous["local_sandbox_id"]).int
            and simultaneous["local_command"] == "coexist-ok" and simultaneous["local_cleanup"] == "complete",
            "live local service and Kubernetes workload were not observed together")
    archive = read_archive(root, KUBE, revision, KUBE_FILES, KUBE_BIN)
    verify_kube("gvisor-lifecycle", observed, archive, revision)
    scope = observed["public"]["installed_bundle"]
    service = observed["public"].get("installer_service", {})
    require(service.get("installation_id") == scope["installation_id"] and service.get("namespace_uid") == scope["namespace_uid"]
            and service.get("daemon_sha256") == archive.files["bin/goldenhoopd"]
            and service.get("available_profile") == "kubernetes-gvisor" and service.get("command_output_exact") is True
            and service.get("sandbox_cleanup") == "complete" and isinstance(service.get("sandbox_id"), str)
            and UUID(service["sandbox_id"]).int, "missing bundled Kubernetes service workload or ownership proof")
    from installer_combined_menu import digest
    during = simultaneous.get("during", {})
    overlap = service.get("overlap", {})
    checkpoint = overlap.get("checkpoint", {})
    local = simultaneous["local_before"]
    nonce = checkpoint.get("nonce")
    require(isinstance(nonce, str) and str(UUID(nonce)) == nonce and UUID(nonce).version == 4
            and type(checkpoint.get("supervisor_pid")) is int and checkpoint["supervisor_pid"] > 1
            and checkpoint == {"nonce": nonce, "supervisor_pid": checkpoint["supervisor_pid"], "cluster_sandbox": service["sandbox_id"],
                               "cluster_installation": service["installation_id"], "namespace_uid": scope["namespace_uid"]}
            and service.get("supervisor_stopped") is True and UUID(local["installation_id"]).int
            and local["installation_id"] != service["installation_id"] and simultaneous["local_sandbox_id"] != service["sandbox_id"]
            and during == {"checkpoint": checkpoint, "local_instance": local, "sandbox_id": simultaneous["local_sandbox_id"],
                           "runtime": "runsc", "output": "coexist-ok " + nonce, "cleanup": "complete"}
            and overlap.get("local_receipt_sha256") == digest(during) and overlap.get("ready_after_local_cleanup") is True,
            "missing same-instance local workload while the packaged cluster service was live")
    require(scope["combined_menu"] is True and scope["scope_verified"] is True
            and UUID(scope["installation_id"]).int and UUID(scope["namespace_uid"]).int
            and simultaneous["cluster_installation"] == scope["installation_id"]
            and simultaneous["namespace_uid"] == scope["namespace_uid"]
            and simultaneous["plan_sha256"] == scope["plan_sha256"]
            and scope["wizard_sha256"] == archive.files["bin/goldenhoop-cluster.py"],
            "Kubernetes sandbox did not use the combined installation")
    verify_offline(output / offline, {**bound, INSTALL: public[INSTALL]})
    return proof


def build(root, output, version, revision, run_id, attempt, repo, scratch):
    desktop, offline = names(version)
    inputs = dependencies(root, version)
    bound = {n: disk_sha(regular(p)) for n, p in inputs.items()}
    current = identity(revision, run_id, attempt, version)
    for name, files, programs in ((HOST, HOST_FILES, HOST_BIN), (KUBE, KUBE_FILES, KUBE_BIN)):
        arc = read_archive(root, name, revision, files, programs)
        source = git_hashes(repo, revision, set(files.values()))
        require(all(arc.files[k] == source[v] for k, v in files.items()), "installer package differs from source")
    workspace = tomllib.loads(subprocess.check_output(
        ["git", "show", f"{revision}:Cargo.toml"], cwd=repo, timeout=30).decode())["workspace"]
    schema = distribution_format(workspace)
    host_attempt = json.loads(regular(root / DIST / RECEIPT, 16*1024).read_bytes())["run_attempt"]
    read_receipt(root / DIST, version, revision, run_id, host_attempt, bound[HOST + ".tar.gz"], schema, repo)
    offline_packages = {}
    if schema >= 5:
        offline_packages = offline_deps.records(scratch / "dependencies-index.json", version, revision, run_id)
    output.mkdir()
    try:
        os.link(inputs[desktop], output / desktop)
    except OSError:
        shutil.copyfile(inputs[desktop], output / desktop)
    storage = {}
    if schema >= 7:
        for name in offline_deps.STORAGE_ASSETS.values():
            regular(scratch / name).rename(output / name)
            storage[name] = disk_sha(output / name)
    entry = output / INSTALL
    entry.write_bytes(render_revision(repo, revision, version, {**bound, **offline_deps.pins(offline_packages), **storage}))
    entry.chmod(0o755)
    create_offline(output / offline, {**inputs, INSTALL: entry}, {**bound, INSTALL: disk_sha(entry)})
    record = regular(root / DESKTOP_ARTIFACT / CLIENTS, 2*1024**2)
    clients = json.loads(record.read_bytes())
    cold_install = json.loads(regular(root / DESKTOP_ARTIFACT / COLD, 8192).read_bytes())
    require(cold_install["archive_sha256"] == bound[desktop] and cold_install["source_commit"] == revision
            and cold_install["run_id"] == str(run_id) and cold_install["version"] == version
            and cold_install["result"] == "passed" and cold_install["clients_sha256"] == disk_sha(record)
            and clients["source_commit"] == revision and clients["result"] == "passed",
            "desktop producer supplied inconsistent archive or cold-install identity")
    with tempfile.TemporaryDirectory() as tmp:
        evidence = Path(tmp) / "cold.json"
        subprocess.run(["sudo", "-n", "unshare", "--net", "--mount", "--pid", "--fork", "--kill-child",
                        "--mount-proc", "--propagation", "private", "bash", str(repo / "tests/installer_offline_cold.sh"),
                        str(entry.resolve()), str((output / offline).resolve()), str(evidence)], check=True, timeout=900)
        cold = json.loads(evidence.read_bytes())
        from installer_combined import check
        combined = check(entry, output / offline, version)
    keys = ("source_commit", "installation_id", "result", "completed_kvm_cycles", "browser_generations",
            "same_process", "python_rust", "public_cleanup", "native_cleanup", "browser", "kvm_host",
            "windows_edge_against_kvm", "linux_chrome_against_kvm")
    proof = {**current, "dependencies": bound, "assets": {n: disk_sha(output / n) for n in (INSTALL, desktop, offline)},
             "installed_clients": {**{k: clients[k] for k in keys}, "sha256": disk_sha(record)},
             "desktop_cold_install": cold_install,
             "offline_cold_install": cold, "combined": combined}
    if schema >= 6:
        proof["assets"][NATIVE_ENTRY] = native_entry(output, build=True)
    proof["assets"].update(storage)
    if offline_packages:
        proof["offline_dependency_packs"] = offline_packages
    (scratch / "installer-build.json").write_text(json.dumps(proof), encoding="utf-8")


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("step", choices=("build", "finish"))
    ap.add_argument("receipts", type=Path)
    args = ap.parse_args()
    repo = Path.cwd()
    version = tomllib.loads((repo / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]
    root = args.receipts.resolve()
    desktop, _ = names(version)
    output = root / ARTIFACT
    if args.step == "build":
        build(root, output, version, os.environ["GITHUB_SHA"], os.environ["GITHUB_RUN_ID"],
              os.environ["GITHUB_RUN_ATTEMPT"], repo, root.parent)
    else:
        from installer_combined_menu import finish
        raw = Path("evidence/gvisor-lifecycle.json")
        observation = finish(root.parent / "installer-local.json")
        proof = json.loads((root.parent / "installer-build.json").read_bytes())
        proof["local_and_cluster"] = {**observation, "report_sha256": disk_sha(regular(raw, 8 * 1024**2))}
        shutil.copyfile(raw, output / CLUSTER)
        (output / PROOF).write_text(json.dumps(proof, indent=2, sort_keys=True) + "\n", encoding="utf-8")
