"""Route GitHub Actions to a single catalog of test cases."""

import argparse
import json
import os
from pathlib import Path
import subprocess

from check import ROOT, changed_paths, check_scope, pages_changed
from sync_docs import SOURCES, source_blocks_from_text


CATALOG_PATH = Path(__file__).with_name("ci_cases.json")
BATCHES = ("checks", "languages", "network", "gvisor", "guest", "package", "installed", "installed_gvisor")
PHASES = {
    "weekly": {"runtime", "cluster", "weekly"},
    "release": {"runtime", "cluster", "release"},
    "audit": {"runtime", "cluster", "release", "weekly", "installer-upgrade"},
}
# This group is fed by the same uploaded Kubernetes package build.
PACKAGED_CLUSTER = {
    "installed-foundation", "installed-gvisor", "installed-kata", "installed-firecracker",
}
ROUTING_INPUTS = {
    ".github/workflows/stage-acceptance.yml", "scripts/ci_cases.json",
    "scripts/ci_plan.py", "scripts/ci_evidence.py", "scripts/ci_download_receipts.py", "scripts/ci_guest_assets.sh",
    "scripts/ci_shared_binaries.py", "scripts/ci_fixture_images.sh",
    ".github/actions/setup-runsc/action.yml",
}


def catalog():
    rows = json.loads(CATALOG_PATH.read_text(encoding="utf-8"))
    ids = {row["id"] for row in rows}
    routes = {
        "checks": {"software", "runtime", "firecracker", "images", "volumes", "cluster", "installation"},
        "languages": {"runtime"},
        "network": {"runtime"},
        "gvisor": {"cluster"},
        "guest": {"guest", "firecracker", "images"},
        "package": {"installation"},
        "installed": {"cluster", "installation", "volumes"},
        "installed_gvisor": {"cluster"},
    }
    if len(ids) != len(rows) or any(row["action"] not in routes.get(row["batch"], ()) for row in rows):
        raise ValueError("CI case IDs must be unique and use a known action and runner group")
    return rows


def quickstart_changed(base, head, repo):
    def git(*args):
        return subprocess.run(["git", *args], cwd=repo, check=True, capture_output=True,
                              encoding="utf-8").stdout

    def blocks(revision):
        return source_blocks_from_text({path: git("show", f"{revision}:{path}") for path in SOURCES})

    try:
        # Match the three-dot path diff: edits on main since the branch forked
        # must not turn an unrelated prose change into a runtime check.
        return blocks(git("merge-base", base, head).strip()) != blocks(head)
    except (subprocess.CalledProcessError, ValueError) as error:
        # A deleted source, older unmarked guide or invalid marker is not proof
        # that the runnable examples are unchanged. The docs job diagnoses HEAD.
        print(f"Selecting host-quickstart: cannot compare quickstart sources: {error}")
        return True


def pull_request(paths, base=None, head=None, *, repo=ROOT):
    # The scope job checks TypeScript directly, including for mixed SDK changes.
    other = [p for p in paths if not p.startswith("sdk/typescript/")]
    if paths and not other:
        return "typescript", False, "pr", set()
    # Menu-only edits exercise the rendered entry, prompts and status routing in
    # the Python suite. Shared bootstrap / archive / CI changes still run audit.
    menu_files = {"packaging/installer/" + name for name in (
        "agent_tools.sh", "management.sh", "operations.sh", "wizard.sh")}
    menu_changed = not menu_files.isdisjoint(other)
    other = [p for p in other if p not in menu_files]
    if menu_changed and (not other or check_scope(other)[0] == "docs") and SOURCES.keys().isdisjoint(other):
        return "python", False, "pr", {"python"}
    software, lint = check_scope(other)
    if menu_changed and software != "all":
        software = "all" if software == "rust" else "python"
    chosen = set()
    if not SOURCES.keys().isdisjoint(paths) and (
            not base or not head or quickstart_changed(base, head, repo)):
        chosen.add("host-quickstart")
    if software in {"all", "rust"}:
        chosen.add("rust")
    if software in {"all", "python"}:
        chosen.add("python")
    if software == "docs":
        return software, lint, "pr", chosen

    desktop_shared = {"images/agent/Dockerfile", "tests/firecracker_guest_contract.py",
                      "tests/firecracker_public_contract.py", "scripts/install_desktop_viewer.py",
                      ".github/actions/ci-firecracker/action.yml"}
    if any(p in desktop_shared or p == "crates/control/src/api/recorder.js" or (
            p.startswith(("crates/", "sdk/python/", "tests/", "images/microvm/"))
            and "desktop" in p) for p in paths):
        chosen.add("desktop-continuation")
    # Accumulate path-specific requirements even for full audits. A broader
    # change must never suppress a PR-only test like the source quickstart.
    paths = [p for p in paths if p not in menu_files]
    audit = not ROUTING_INPUTS.isdisjoint(paths)
    if any(p.startswith(("packaging/installer/", "packaging/desktop/", "packaging/helm/", "tests/helm_",
                         "tests/installer_", "tests/release_installer", "scripts/release_",
                         "tests/m6_release.py", "tests/m6_stage_report.py", ".github/workflows/release-linux.yml",
                         "tests/test_release_installer", "scripts/build_desktop_bundle")) for p in paths):
        audit = True

    for path in paths:
        if path in {"crates/guest-init/src/linux.rs", "crates/firecracker/src/control.rs",
                    "crates/firecracker/src/machine.rs", "images/microvm/upstream.json"} or path.startswith(
                        "crates/firecracker/src/machine/"):
            chosen.add("desktop-continuation")
        if path in {"tests/api_contract.py", "crates/agent/src/service/preview.rs", "crates/cli/src/preview.rs"}:
            chosen.add("agent")
        if path.startswith("crates/cli/src/backup") or path == "tests/backup_contract.py":
            chosen.add("storage-recovery")
        if path.startswith("tests/release_sdk_smoke."):
            chosen.add("host-release")
        if path.startswith(("scripts/ci_", "tests/installer_ci_parent", "tests/test_installer_ci_parent")):
            audit = True
        fixture = path.removeprefix("tests/")
        specific = {
            "firecracker_agent_task_contract.py": "kvm-agent",
            "firecracker_template_catalog_contract.py": "template-catalog",
            "firecracker_template_pins_contract.py": "template-pins",
            "firecracker_template_allocation_contract.py": "template-allocation",
            "firecracker_template_startup_contract.py": "template-startup",
            "firecracker_rootfs_producer_contract.py": "rootfs-producer",
            "firecracker_rootfs_inspector_parent_contract.py": "rootfs-inspector",
            "firecracker_rootfs_coldboot_contract.py": "rootfs-coldboot",
            "firecracker_rootfs_barrier_contract.py": "rootfs-barrier",
            "firecracker_rootfs_prepared_contract.py": "rootfs-prepared",
            "firecracker_rootfs_public_contract.py": "rootfs-public",
            "firecracker_memory_prepared_contract.py": "memory-prepared",
            "firecracker_memory_public_contract.py": "memory-public",
            "firecracker_desktop_contract.py": "desktop-continuation",
            "firecracker_managed_restore_contract.py": "memory-restore",
            "firecracker_restore_cut_contract.py": "memory-cut",
            "firecracker_native_volume_contract.py": "volume-kvm",
            "firecracker_install_mount_namespace.py": "namespace",
            "firecracker_installed_upgrade_contract.py": "native-upgrade",
            "single_host_install_contract.py": "host-install",
            "single_host_version_upgrade_contract.py": "host-upgrade",
            "release_distribution.py": "host-release",
            "server_image_contract.py": "host-release",
            "test_server_launcher.py": "host-release",
            "native_volume_contract.py": "volume-backing",
            "image_prepare_contract.py": "image-prepare",
            "image_recovery_contract.py": "image-recovery",
            "image_prepared_guest_contract.py": "image-boot",
            "public_network_create_contract.py": "network-creation",
            "firecracker_public_volume_contract.py": "volume-public",
        }
        if path.startswith("tests/") and fixture in specific:
            chosen.add(specific[fixture])
        elif path.startswith("images/microvm/desktop/"):
            chosen.add("desktop-continuation")
        elif path.startswith("crates/firecracker/") or fixture.startswith("firecracker_"):
            chosen.update({"kvm-prerequisites", "kvm-core"})
            if any(word in path for word in ("template", "rootfs", "prepared")):
                chosen.update({"rootfs-prepared", "template-startup"})
            if any(word in path for word in ("volume", "storage")):
                chosen.add("volume-kvm")
            if any(word in path for word in ("snapshot", "restore", "checkpoint")):
                chosen.add("memory-restore")
        elif path.startswith(("crates/credentials/", "tests/credential_", "tests/fixtures/credential_")):
            chosen.add("network-credentials")
        elif path.startswith(("crates/egress/", "crates/policy/", "tests/network_", "tests/fixtures/network.")):
            chosen.add("network")
        elif path.startswith(("crates/agent/", "crates/jupyter/", "images/kernel/", "tests/kernel_")):
            chosen.add("agent-kernel")
        elif path.startswith(("crates/docker/", "images/languages/", "tests/agent_", "tests/language_")):
            chosen.add("agent")
        elif path.startswith(("crates/images/", "crates/image-builder/", "tests/rootfs_", "tests/image_")):
            chosen.update({"image-prepare", "rootfs-inspection"})
        elif path.startswith("images/agent/"):
            chosen.update({"agent-kernel", "network-creation", "image-boot"})
        elif path.startswith(("images/microvm/", "crates/guest-init/")):
            chosen.update({"kvm-core", "rootfs-coldboot"})
            if "/barrier" in path:
                chosen.add("rootfs-barrier")
            if "volume" in path:
                chosen.add("volume-kvm")
        elif path.startswith(("crates/kubernetes/", "images/kubernetes-guard/", "tests/kubernetes_")):
            if "kata" in path:
                chosen.add("kubernetes-kata-public")
            elif "firecracker" in path:
                chosen.add("kubernetes-firecracker-public")
            elif "gvisor" in path or "csi" in path:
                chosen.add("kubernetes-gvisor")
            elif "install" in path or "bundle" in path:
                chosen.update(PACKAGED_CLUSTER)
            else:
                chosen.update({"kubernetes-gvisor", "kubernetes-kata-public", "kubernetes-firecracker-public"})
        elif path.startswith(("packaging/docker/", "images/server/")) or path in {
                "scripts/build_server_image.sh", "scripts/ci_publish_images.sh"}:
            chosen.add("host-release")
        elif path.startswith(("packaging/", "images/host/", "scripts/release_")):
            chosen.add("host-install")
            if "firecracker" in path:
                chosen.update({"namespace", "native-install", "native-upgrade"})
            if "kubernetes" in path:
                chosen.update(PACKAGED_CLUSTER)
            if "upgrade" in path or "releases.json" in path:
                chosen.update({"host-upgrade", "sqlite-upgrade"})
        elif "artifact" in path or path.startswith("tests/postgres_"):
            chosen.add("storage-recovery" if "recovery" in path or "postgres" in path else "artifacts")
        elif "sqlite" in path or "migration" in path:
            chosen.add("sqlite-upgrade")
            if "upgrade" in path or "migration" in path:
                chosen.add("host-upgrade")
        elif path.startswith(("crates/control/", "crates/worker/", "crates/client/", "crates/protocol/", "crates/cli/", "spec/")):
            chosen.add("host-quickstart")
        elif path.startswith(".github/actions/ci-"):
            # A recipe change is validated against every case it can affect, including
            # the release variants. No publishing jobs are available to PRs.
            audit = True
        elif path == ".github/actions/setup-rust/action.yml" or path == "rust-toolchain.toml":
            chosen.update({"host-quickstart", "kvm-prerequisites"})

    if audit:
        # The full suite also subsumes narrow PR-only aliases of these tests.
        chosen.update({"agent", "network", "host-release", "rootfs-coldboot", "volume-kvm"})
    return software, lint, "audit" if audit else "pr", squash_overlap(chosen)


def squash_overlap(chosen):
    chosen = set(chosen)
    if "agent" in chosen:
        chosen.discard("agent-kernel")
    if {"network-credentials", "network-creation"} <= chosen:
        chosen.add("network")
    if "network" in chosen:
        chosen -= {"network-credentials", "network-creation"}
    if "rootfs-coldboot" in chosen:
        chosen -= {"rootfs-producer", "rootfs-inspector"}
    if "rootfs-inspector" in chosen:
        chosen.discard("rootfs-producer")
    if "volume-kvm" in chosen:
        chosen.discard("volume-public")
    if {"host-install", "host-upgrade"} <= chosen:
        chosen.add("host-release")
    if "host-release" in chosen:
        chosen -= {"host-install", "host-upgrade"}
    return chosen


def select(profile, requested=(), software="all"):
    rows = catalog()
    requested = set(requested)
    if requested - {row["case"] for row in rows}:
        raise ValueError("unknown test case in CI plan")
    if profile == "pr":
        requested = squash_overlap(requested)
        selected = [row for row in rows if row["case"] in requested]
        if "kubernetes-package" not in requested and any(
                row["batch"] in {"installed", "installed_gvisor"} for row in selected):
            selected.extend(row for row in rows if row["batch"] == "package")
        for row in selected:
            if row["case"] == "host-release":
                row["params"].update(benchmark_samples=3, benchmark_concurrency=2)
    elif profile in PHASES:
        # A PR touching CI routing still needs explicitly selected cases that
        # have no scheduled or release phase, such as the source quickstart.
        selected = [row for row in rows if row.get("phase") in PHASES[profile]
                    or (profile in ("audit", "release") and row["case"] == "desktop-continuation")
                    or (profile == "audit" and row["case"] in requested)]
    else:
        raise ValueError("unknown CI profile")
    for row in selected:
        if row["case"] == "python":
            row["params"]["suite"] = software if profile == "pr" else "all"
        elif row["case"] == "desktop-continuation" and profile in ("audit", "release"):
            row.setdefault("params", {})["installer"] = True
            row["timeout"] = 100  # also boot the shipped artifact in two clean installation modes
    return selected


def plan_changes(base, head):
    """Shared entry point for the local scope command and the PR gate."""
    paths = changed_paths(base, head)
    software, lint, profile, cases = pull_request(paths, base, head)
    typescript = any(p.startswith(("sdk/typescript/", "crates/protocol/", "crates/control/src/api/"))
                     or p in {"crates/control/src/api.rs", "crates/control/src/http.rs", "spec/domain.openapi.json"}
                     for p in paths)
    return {"suite": software, "typescript": str(typescript).lower(), "pages": str(pages_changed(paths)).lower(),
            "workflows": str(lint).lower(), "profile": profile, "cases": compact(sorted(cases)),
            "checks_required": str(software not in {"docs", "typescript"} or bool(cases)).lower()}


def output(name, value):
    entry = f"{name}={value}\n"
    if os.environ.get("GITHUB_OUTPUT"):
        with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8", newline="\n") as f:
            f.write(entry)
    else:
        print(entry, end="")


def compact(value):
    return json.dumps(value, separators=(",", ":"))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="cmd", required=True)
    pr = sub.add_parser("pr")
    pr.add_argument("base")
    pr.add_argument("head")
    matrix = sub.add_parser("matrix")
    matrix.add_argument("profile", choices=["pr", *PHASES])
    matrix.add_argument("--cases", default="[]")
    matrix.add_argument("--software", default="all", choices=["all", "rust", "python", "docs"])
    args = parser.parse_args()
    if args.cmd == "pr":
        for key, value in plan_changes(args.base, args.head).items():
            output(key, value)
        return
    rows = select(args.profile, json.loads(args.cases), args.software)
    if not rows:
        raise SystemExit("CI plan selected no tests")
    timings = {}
    if path := os.getenv("CI_TIMINGS"):
        if Path(path).is_file():
            timings = json.loads(Path(path).read_text(encoding="utf-8"))
    for batch in BATCHES:
        # New cases use a fraction of the configured timeout as an initial
        # estimate. History only affects order, never membership or timeout.
        jobs = sorted((r for r in rows if r["batch"] == batch),
                      key=lambda r: -timings.get(r["id"], 20 * r["timeout"]))
        output(batch, compact(jobs))
    output("profile", args.profile)
    print("Selected tests:", ", ".join(row["id"] for row in rows))


if __name__ == "__main__":
    main()
