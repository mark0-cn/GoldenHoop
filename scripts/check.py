"""The local and pull request checks. Uses no third-party Markdown tooling."""
import argparse
import ast
import os
from pathlib import Path
import posixpath
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
from urllib.parse import unquote, urlsplit

from release_version import check as check_release_version, parse as parse_release_version
from sync_docs import source_blocks, sync


ROOT = Path(__file__).resolve().parents[1]
LINK = re.compile(r"(?:\]\(\s*<?|^ {0,3}\[[^]]+\]:[ \t]*<?)([^<>\s)]+)")
HEADER = re.compile(r"^ {0,3}#{1,6}[ \t]+(.+?)[ \t]*#*[ \t]*$")
HTML_ANCHOR = re.compile(r'<a[^>]*\b(?:name|id)=["\x27]([^"\x27]+)')
FENCE = re.compile(r"^\s*(\x60{3,}|~{3,})(.*)$")
PAGES_TOOLS = {"scripts/build_pages.py", "scripts/pages_navigation.py", "scripts/pages_editions.py",
               "scripts/pages_search.py", "scripts/sync_docs.py", "scripts/verify_pages_gate.py",
               "scripts/benchmark_history.py", "scripts/benchmark_report.py", "scripts/build_checked_pages.sh",
               "scripts/pages-requirements.txt", "tests/test_pages.py", "tests/test_pages_gate.py"}
PAGES_INPUTS = PAGES_TOOLS | {"README.md", "README.zh-CN.md", "spec/domain.openapi.json",
                              ".github/workflows/ci.yml"}


def run(*args, **kwargs):
    return subprocess.run(args, cwd=ROOT, check=True, **kwargs)


def tracked():
    raw = run("git", "ls-files", "--cached", "--others", "--exclude-standard",
              "-z", capture_output=True).stdout
    return {path.decode("utf-8") for path in raw.split(b"\0") if path}


def markdown(text):
    prose, code = [], []
    start = None
    for line in text.splitlines():
        match = FENCE.match(line)
        if start:
            if match and match[1].startswith(start[1]) and not match[2].strip():
                code.append((start[2].strip(), "\n".join(body) + "\n"))
                start = None
            else:
                body.append(line)
        elif match:
            start, body = match, []
        else:
            prose.append(line)
    if start:
        raise ValueError("unclosed Markdown fence")
    return prose, code


def anchors(lines):
    found, counts = set(), {}
    for line in lines:
        found.update(HTML_ANCHOR.findall(line))
        match = HEADER.match(line)
        if match:
            slug = re.sub(r"[^\w -]", "", match[1].lower()).replace(" ", "-")
            i = counts.get(slug, 0)
            found.add(f"{slug}-{i}" if i else slug)
            counts[slug] = i + 1
    return found


def local_target(source, href):
    url = urlsplit(href)
    if url.netloc.lower() == "github.com":
        for kind in ("blob", "tree"):
            prefix = f"/mark0-cn/GoldenHoop/{kind}/main/"
            if url.path.startswith(prefix):
                return unquote(url.path[len(prefix):]), unquote(url.fragment)
    if url.scheme or url.netloc or url.path.startswith("/"):
        return None
    path = posixpath.normpath(posixpath.join(posixpath.dirname(source), unquote(url.path))) if url.path else source
    return path, unquote(url.fragment)


def need(condition, detail):
    if not condition:
        raise ValueError(detail)


def docs():
    sync(ROOT)
    files = {p for p in tracked() if (ROOT / p).is_file()}
    directories = {parent.as_posix() for p in files for parent in Path(p).parents}
    parsed = {p: markdown((ROOT / p).read_text(encoding="utf-8"))
              for p in files if p.endswith(".md")}
    indexed = {p: anchors(value[0]) for p, value in parsed.items()}
    links = 0
    for source, (prose, _) in sorted(parsed.items()):
        for line in prose:
            for href in LINK.findall(line):
                result = local_target(source, href)
                if result:
                    target, fragment = result
                    need(target in files or target in directories, f"{source}: broken link {href}")
                    need(not fragment or target not in indexed or fragment in indexed[target]
                         or re.fullmatch(r"L\d+(?:-L\d+)?", fragment), f"{source}: missing anchor {href}")
                    links += 1

    blocks = source_blocks(ROOT)
    ast.parse(blocks["python-example"])
    ast.parse(blocks["python-probe"])
    bash = shutil.which("bash")
    if os.name == "nt":
        git = shutil.which("git")
        companion = Path(git).resolve().parents[1] / "bin" / "bash.exe" if git else None
        if companion and companion.is_file():
            bash = str(companion)
    if bash:
        for path in ("docs/quickstart.md", "docs/quickstart-rust.md", "docs/download.md"):
            for lang, block in parsed[path][1]:
                if lang == "bash":
                    run(bash, "-n", input=block.encode("utf-8"))
    else:
        print("Bash unavailable; shell syntax is checked by the Linux PR gate.")
    check_release_version()
    cargo = tomllib.loads(blocks["rust-manifest"])
    pin = cargo["dependencies"]["goldenhoop-client"]
    need(isinstance(pin, str) and pin.startswith("="), "Rust quickstart must pin a published crate")
    version = pin[1:]
    _, python_version = parse_release_version(version)
    need(all(re.search(rf"^[ \t]*release_tag=v{re.escape(version)}$", blocks[key], re.MULTILINE)
             for key in ("service-load", "install-release", "compose-start"))
         and re.search(rf"""['"]goldenhoop=={re.escape(python_version)}['"]""", blocks["python-install"]),
         "Docker, host and SDK quickstarts must use the same release")
    rust_pin = tomllib.loads((ROOT / "rust-toolchain.toml").read_text(encoding="utf-8"))["toolchain"]["channel"]
    for image in ("agent", "host"):
        dockerfile = (ROOT / f"images/{image}/Dockerfile").read_text(encoding="utf-8")
        need(re.search(rf"^FROM rust:{re.escape(rust_pin)}-bookworm@sha256:[a-f0-9]{{64}} AS build$",
                       dockerfile, re.MULTILINE), f"{image} Dockerfile does not use the pinned compiler")
    print(f"Checked {links} local links, version metadata, the Rust pin and the bilingual quickstart examples.")


# Tests outside the ordinary suite must declare a concrete entry point. Isolated
# fixtures require separate privileges or dependencies and cannot run on a developer host.
PYTHON_TESTS = (
    "test_api_contract", "test_ci_scope", "test_ci_plan", "test_ci_download_receipts", "test_ci_shared_binaries",
    "test_weekly_dependencies", "test_dependency_diff",
    "test_skill_updates", "test_workbench_source", "test_project_drive", "test_supervised_catalog",
    "test_manual_benchmark", "test_manual_benchmark_profile", "test_manual_benchmark_stack_symbols",
    "test_benchmark_report", "test_benchmark_history",
    "test_m4_stage_report", "test_m5_stage_report", "test_m6_stage_report", "test_m6_release",
    "test_release_pipeline", "test_server_launcher", "test_interactive_install",
    "test_installer_download", "test_installer_https", "test_installer_offline_deps", "test_cluster_installer", "test_cluster_installer_service", "test_cluster_capacity",
    "test_desktop_bundle", "test_installer_desktop_evidence", "test_installer_multinode",
)
ISOLATED_TESTS = {
    "test_installer_ci_parent": "isolated Linux root in Acceptance",
    "test_installer_managed_data": "isolated Linux root in Acceptance",
    "test_installer_public_kube_upgrade": "installer preflight",
    "test_firecracker_fixture_download": "template-allocation",
    "test_pages": "site builder",
    "test_pages_gate": "Pages gate",
    "test_kubernetes_nvidia_public_contract": "separate hardware evidence suite",
    "test_kubernetes_nvidia_recovery_contract": "separate hardware evidence suite",
}


def verify_test_registry(root=ROOT):
    actual = {p.stem for p in (root / "tests").glob("test_*.py")}
    registered = set(PYTHON_TESTS) | ISOLATED_TESTS.keys()
    need(len(registered) == len(PYTHON_TESTS) + len(ISOLATED_TESTS), "duplicate CI test registration")
    need(registered == actual, f"Update the CI test registry. Unregistered: {sorted(actual - registered)}. "
                               f"Missing: {sorted(registered - actual)}")


def typescript():
    npm = shutil.which("npm.cmd" if os.name == "nt" else "npm")
    need(npm, "Install Node.js 22 or newer with npm to check the TypeScript client.")
    # npm ci replaces node_modules. Preserve the developer's installed dependencies.
    with tempfile.TemporaryDirectory(prefix="goldenhoop-node-") as work:
        sdk = Path(work) / "sdk"
        shutil.copytree(ROOT / "sdk/typescript", sdk,
                        ignore=shutil.ignore_patterns("node_modules", "dist", "*.tgz", ".npmrc"))
        subprocess.run([npm, "ci", "--ignore-scripts", "--no-audit", "--no-fund"], cwd=sdk, check=True)
        subprocess.run([npm, "test"], cwd=sdk, check=True)


def software(kind):
    if kind in {"all", "typescript"}:
        typescript()
    if kind in {"all", "rust"}:
        run("cargo", "fmt", "--all", "--check")
        run("cargo", "clippy", "--locked", "--workspace", "--all-targets", "--", "-D", "warnings")
        run("cargo", "test", "--locked", "--workspace", "--", "--test-threads=2")
    if kind in {"all", "python", "sdk"}:
        env = {**os.environ, "PYTHONPATH": str(ROOT / "sdk/python/src")}
        run(sys.executable, "-B", "-m", "unittest", "discover", "-s", "sdk/python/tests", "-v", env=env)
    if kind in {"all", "python"}:
        verify_test_registry()
        for check in PYTHON_TESTS:
            run(sys.executable, "-B", f"tests/{check}.py", "-v")


def quickstart(*, published):
    """Run the same reader examples against the release or the exact source revision."""
    blocks = source_blocks(ROOT)

    def save(path, code):
        need("GH_EXAMPLE_EOF" not in code, "unexpected heredoc marker in example")
        return f"cat >\"$demo/{path}\" <<'GH_EXAMPLE_EOF'\n{code}GH_EXAMPLE_EOF\n"

    def check_output(name):
        # Keep stderr visible, and compare stdout byte for byte, including its final newline.
        return '{\n' + blocks[name] + '} >"$demo/actual-output"\ndiff -u "$demo/expected-output" "$demo/actual-output"'

    bootstrap = r'''
set -euo pipefail
cleanup() {
  local status=$? id labels
  trap - EXIT
  set +e
  for id in "${api_pid:-}" "${worker_pid:-}"; do
    if [[ "$id" =~ ^[0-9]+$ ]]; then kill "$id" 2>/dev/null; wait "$id" 2>/dev/null; fi
  done
  if [[ "${installation_id:-}" =~ ^[a-f0-9-]{36}$ ]]; then
    local owned="label=dev.goldenhoop.installation=$installation_id"
    for id in $(docker ps -aq --filter "$owned" --filter label=dev.goldenhoop.role=sandbox); do
      docker rm -f "$id" || status=1
    done
    for id in $(docker volume ls -q --filter "$owned" --filter label=dev.goldenhoop.role=agent-bundle); do
      labels=$(docker volume inspect --format '{{index .Labels "dev.goldenhoop.installation"}}' "$id")
      if [[ "$labels" == "$installation_id" ]]; then docker volume rm "$id" || status=1; fi
    done
    [[ -z "$(docker ps -aq --filter "$owned")$(docker volume ls -q --filter "$owned")" ]] || status=1
  fi
  if [[ -n "${agent_ref:-}" ]] && docker image inspect "$agent_ref" >/dev/null 2>&1; then
    labels=$(docker image inspect --format '{{index .Config.Labels "dev.goldenhoop.quickstart"}}' "$agent_ref")
    if [[ "$labels" == "$demo" ]]; then docker image rm "$agent_ref" || status=1; else status=1; fi
  fi
  case "${demo:-}" in /tmp/goldenhoop-demo.????????) rm -rf -- "$demo" || status=1;; esac
  exit "$status"
}
trap cleanup EXIT
'''
    available = r'''
for ((attempt=0; attempt<30; attempt++)); do
  if goldenhoop profiles 2>/dev/null | jq -e 'any(.[]; .id == "local-runc-dev" and .availability == "available")'; then break; fi
  sleep 1
done
goldenhoop profiles | jq -e 'any(.[]; .id == "local-runc-dev" and .availability == "available")'
'''
    verify = r'''
goldenhoop list | jq -e '.next_cursor == null and (.items | length == 3 and all(.[]; .state == "terminated" and .cleanup == "complete"))'
test -z "$(docker ps -aq --filter "label=dev.goldenhoop.installation=$installation_id")"
'''
    load, install, manifest = (blocks[key] for key in ("service-load", "python-install", "rust-manifest"))
    if not published:
        load = r'''
demo=$(mktemp -d /tmp/goldenhoop-demo.XXXXXXXX)
git clone --no-local --depth 1 --no-tags -- "$PWD" "$demo/source"
test "$(git -C "$demo/source" rev-parse HEAD)" = "$QUICKSTART_REVISION"
(cd "$demo/source" && cargo build --locked --target-dir "$demo/target" \
  -p goldenhoop-control --bin goldenhoopd -p goldenhoop-cli --bin goldenhoop)
bin_dir="$demo/target/debug"
agent_ref="goldenhoop-quickstart:${demo##*.}"
docker build --build-arg VALIDATE_WORKSPACE=0 --label "dev.goldenhoop.quickstart=$demo" \
  -f "$demo/source/images/agent/Dockerfile" -t "$agent_ref" "$demo/source"
agent_image=$(docker image inspect --format '{{.Id}}' "$agent_ref")
docker pull debian:bookworm-slim
'''
        install = 'python3 -m venv "$demo/venv" && "$demo/venv/bin/python" -m pip install "$demo/source/sdk/python"'
        manifest, count = re.subn(r'^goldenhoop-client = "[^"\n]+"$', 'goldenhoop-client = { path = "../source/crates/client" }',
                                  manifest, flags=re.MULTILINE)
        need(count == 1, "cannot select the local Rust client for the source quickstart")
    script = "\n".join((bootstrap, load, blocks["service-start"], available,
                       blocks["service-profiles"], install, save("expected-output", blocks["expected-output"]),
                       save("quickstart.py", blocks["python-example"]), check_output("python-run"),
                       blocks["rust-project"], save("rust-quickstart/Cargo.toml", manifest),
                       save("rust-quickstart/src/main.rs", blocks["rust-example"]), check_output("rust-run"),
                       blocks["cli-run"], verify, blocks["service-finish"],
                       'test ! -e "$demo" && test -z "$(docker volume ls -q --filter "label=dev.goldenhoop.installation=$installation_id")"',
                       'unset api_pid worker_pid'))
    revision = run("git", "rev-parse", "HEAD", capture_output=True, text=True).stdout.strip()
    env = {**os.environ, "QUICKSTART_REVISION": revision}
    run("bash", "-s", input=script.encode("utf-8"), env=env)


def pages_changed(paths):
    """Match the Pages push paths in ci.yml, including deleted site inputs."""
    return any(path in PAGES_INPUTS or path.startswith("docs/") for path in paths)


def check_scope(paths):
    suites = set()
    workflow_changed = False
    for path in paths:
        workflow_changed |= path.startswith((".github/workflows/", ".github/actions/"))
        if (path in {"README.md", "README.zh-CN.md", "CONTRIBUTING.md", "SECURITY.md", "AGENTS.md"}
                or path in PAGES_TOOLS or path.startswith("docs/site/")
                or (path.startswith("docs/") and path.endswith(".md"))):
            continue
        if path.startswith("sdk/python/"):
            suites.add("python")
        elif (path in {"Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "rustfmt.toml"}
              or (path.startswith("crates/")
                  and not path.startswith(("crates/protocol/", "crates/control/src/api/"))
                  and path not in {"crates/control/src/api.rs", "crates/control/src/http.rs"})):
            suites.add("rust")
        else:
            # Shared API, workflow, packaging and unknown files exercise both suites.
            suites.update(("rust", "python"))
    if not paths or len(suites) == 2:
        return "all", workflow_changed
    return next(iter(suites), "docs"), workflow_changed


def changed_paths(base, head):
    for revision in (base, head):
        need(re.fullmatch(r"[a-f0-9]{40}", revision), "expected full Git object IDs")
    raw = run("git", "diff", "--name-only", "--no-renames", "-z",
              f"{base}...{head}", capture_output=True).stdout
    return [p.decode("utf-8") for p in raw.split(b"\0") if p]


def scope(base, head):
    from ci_plan import plan_changes
    for name, value in plan_changes(base, head).items():
        print(f"{name}={value}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("check", nargs="?", default="all",
                        choices=["docs", "rust", "python", "sdk", "typescript", "all", "scope",
                                 "source-quickstart", "published-quickstart"])
    parser.add_argument("revisions", nargs="*")
    args = parser.parse_args()
    if args.check == "scope":
        scope(*args.revisions)
    elif args.check in {"published-quickstart", "source-quickstart"}:
        quickstart(published=args.check == "published-quickstart")
    else:
        if args.check in {"docs", "all"}:
            docs()
            verify_test_registry()
            run(sys.executable, "-B", "scripts/api_contract.py", "--check")
        software(args.check)


if __name__ == "__main__":
    main()
