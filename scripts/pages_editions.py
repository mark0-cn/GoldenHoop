"""Assemble version-aware links and adapt the three pre-handbook releases."""
import argparse
import json
import os
from html import escape
from pathlib import Path
import re
import subprocess
import sys
import tarfile
import tempfile

from pages_navigation import relative

REPO = Path(__file__).resolve().parents[1]
# Immutable sources for manuals that predate automated release discovery.
# Published pages also acquire the latest verified tag from the release workflow.
ARCHIVE = {
    "v0.1.0-beta.3": "453acd95dff5c2257cbfd331fc83cafc59e86f2a",
    "v0.1.0-beta.2": "9f7e52b6478177431b0901df487dbb788217fac0",
    "v0.1.0-beta.1": "7dc49d78990406983284a4c193cfc5cd6e88f43e",
}
for release in json.loads((REPO / "packaging/releases.json").read_bytes())["published"]:
    ARCHIVE["v" + release["version"]] = release["source_commit"]


BETA3_TASK = """(
  set -euo pipefail
  dir=/var/lib/goldenhoop-installer/docker
  gh_cli() {
    sudo docker compose -p goldenhoop-managed --env-file "$dir/.env" -f "$dir/compose.yaml" exec -T api goldenhoop "$@"
  }
  image=$(sudo jq -er 'select(.profile == "local-gvisor") | .workload_image' "$dir/receipt")
  id=$(gh_cli create --profile local-gvisor --image "$image" --ttl 300 | jq -er '.sandbox.id')
  echo "$id"
  status=0
  gh_cli exec "$id" -- /bin/echo ready || status=$?
  gh_cli delete "$id" >/dev/null
  gh_cli get "$id" | jq -er 'select(.state == "terminated" and .cleanup == "complete") | .cleanup'
  exit "$status"
)"""


def localize_legacy_menus(root):
    """Give the Chinese-only beta.4 and beta.5 menus English names and stable numeric paths."""
    labels = json.loads((REPO / "docs/site/legacy-menu.en.json").read_bytes())

    def label(match):
        text = match[1]
        if not re.search("[一-鿿]", text):
            return match[0]
        path = " → ".join(labels[step] for step in text.split(" → "))
        return f"**{path}**"

    for page in (root / "docs").rglob("*.md"):
        if page.name.endswith(".zh-CN.md"):
            continue
        source = page.read_text(encoding="utf-8")
        if not re.search("[一-鿿]", source.replace("[简体中文]", "")):
            continue
        body = re.sub(r"\*\*([^*\n]+)\*\*(?: \([a-z][^()\n]*\))?", label, source)
        for old, new in labels.items():
            body = body.replace(f"[{old}]", f"[{new}]")
            body = re.sub(r"(?m)^(\| )" + re.escape(old) + r"(?: — [^|\n]+)?( \|)", rf"\g<1>{new}\2", body)
            body = re.sub(r"\[" + re.escape(old) + r" — [^]\n]+\]", f"[{new}]", body)
        body = re.sub(r"(\]\(#[^)\n]+\)) \((?:Docker volumes|full backup|desktop snapshots)[^)]*\)", r"\1", body)
        body = re.sub(r"(?m)^!\[.*?\]\(site/console-[^)]+\.png\)\n\n", "", body)
        body = re.sub(r"(?m)^The screenshots use [^\n]+\n\n", "", body)
        body = body.replace("The overview (**Overview**) confirms", "The **Overview** page confirms")
        if page.name == "interactive-installation.md":
            body = body.replace("## Start the installer online", "## Start the installer online\n\n"
                                "This release shows the wizard in Chinese. Use the numbered choices below. "
                                "For the bilingual wizard and resumable downloads, select Development (main) in the version menu.")
        if body != source:
            page.write_text(body, encoding="utf-8", newline="\n")


def prepare(root, tag):
    """Pin examples in a private, disposable checkout. Never run code from that checkout."""
    import release_version

    if tag in {"v0.1.0-beta.1", "v0.1.0-beta.2", "v0.1.0-beta.3"}:
        index = root / "docs/README.md"
        # The edition header already links to the translated guide.
        text = re.sub(r" · \[[^\]\n]*[一-鿿][^\]\n]*\]\([^)]+\.zh-CN\.md\)", "", index.read_text(encoding="utf-8"))
        index.write_text(text, encoding="utf-8", newline="\n")
    if tag == "v0.1.0-beta.1":
        for lang in ("", ".zh-CN"):
            path = root / f"docs/quickstart{lang}.md"
            text = path.read_text(encoding="utf-8")
            path.write_text(text.replace("git clone --no-local", f"git clone --branch {tag} --no-local"),
                            encoding="utf-8", newline="\n")
        return
    release_version.ROOT = root
    for file, content in release_version.guide_edits(tag[1:]).items():
        release_version.write(file, content)
    if tag in {"v0.1.0-beta.4", "v0.1.0-beta.5"}:
        localize_legacy_menus(root)
        # Apply transport fixes to the instructions, retaining the verified release tag.
        from sync_docs import source_blocks
        original = source_blocks(root)["install-release"]
        current = source_blocks(REPO)["install-release"]
        pinned = re.sub(r"^release_tag=v[0-9a-z.-]+$", "release_tag=" + tag, current, flags=re.M)
        for lang in ("", ".zh-CN"):
            page = root / f"docs/download{lang}.md"
            text = page.read_text(encoding="utf-8").replace(original, pinned)
            page.write_text(text, encoding="utf-8", newline="\n")
    if tag == "v0.1.0-beta.4":
        # The tagged download page preserved two beta.3-only paragraphs
        # directly below the new installer and in the development section.
        menus = {
            "": "Choose **1** for a single host, **2** for a hibernating desktop, or **3** for Kubernetes. Under **3**, choose **1** to install K3s locally, **2** to set up several servers or **3** for an existing cluster.",
            ".zh-CN": "首次安装时，选 **1 单机沙箱**、**2 可休眠桌面**或 **3 Kubernetes 集群**。进入集群菜单后，选 **1** 在本机安装 K3s，选 **2** 搭建多机集群，选 **3** 接入已有集群。",
        }
        for lang, menu in menus.items():
            page = Path(f"docs/download{lang}.md")
            body = release_version.read(page)
            history = [line for line in body.splitlines() if "<!-- historical-release -->" in line]
            if len(history) != 3:
                raise ValueError("unexpected beta.4 installer comparisons")
            release_version.write(page, body.replace(history[0], menu).replace(history[2] + "\n\n", ""))
    if tag == "v0.1.0-beta.3":
        from sync_docs import source_blocks
        script = source_blocks(REPO)["install-release"]
        script, count = re.subn(r"^([ \t]*)release_tag=v[0-9a-z.-]+$", r"\1release_tag=" + tag, script, flags=re.M)
        if count != 1:
            raise ValueError("expected exactly one release tag in the installer command")
        for template in (REPO / "docs/site/beta3").glob("*.md.in"):
            path = root / "docs" / template.stem
            text = template.read_text(encoding="utf-8")
            updated = text.replace("{{install}}", script.rstrip()).replace("{{task}}", BETA3_TASK)
            path.write_text(updated, encoding="utf-8", newline="\n")


def archive(site, latest, fetch):
    for tag, revision in ARCHIVE.items():
        if tag == latest:
            continue
        if fetch:
            subprocess.run(["git", "fetch", "--no-tags", "--depth=1", "origin", f"refs/tags/{tag}"], check=True)
            if subprocess.check_output(["git", "rev-parse", "FETCH_HEAD"], text=True).strip() != revision:
                raise ValueError(f"unexpected archived revision for {tag}")
        with tempfile.TemporaryDirectory(prefix="gh-guide-") as scratch:
            root = Path(scratch) / "source"
            root.mkdir()
            with tempfile.TemporaryFile() as archive_file:
                subprocess.run(["git", "archive", "--format=tar", revision], stdout=archive_file, check=True)
                archive_file.seek(0)
                with tarfile.open(fileobj=archive_file) as bundle:
                    bundle.extractall(root, filter="data")
            prepare(root, tag)
            out = site / "versions" / tag
            env = dict(os.environ, GOLDENHOOP_GUIDE_EDITION=tag, GOLDENHOOP_GUIDE_ROOT=str(root))
            for program, args in (("scripts/build_pages.py", ["--output", out]), ("tests/test_pages.py", [out])):
                subprocess.run([sys.executable, "-B", program, *args], env=env, check=True)


def link_editions(site, latest):
    """Resolve every switch in advance, including pages absent from older releases."""
    editions = {latest: Path("."), "main": Path("dev")}
    editions.update({tag: Path("versions") / tag for tag in ARCHIVE if tag != latest})
    for name, folder in editions.items():
        base = site / folder
        paths = [base / "index.html", base / "zh/index.html", *(base / "docs").rglob("*.html")]
        for path in paths:
            page = path.relative_to(base)
            chinese = page.name.endswith(".zh-CN.html") or page == Path("zh/index.html")
            source = path.read_text(encoding="utf-8")
            links = []
            for edition, destination in editions.items():
                if edition == name:
                    continue
                target = destination / page
                available = (site / target).is_file()
                label = ("开发版 main" if chinese else "Development (main)") if edition == "main" else edition
                if not available:
                    target = destination / ("docs/index.zh-CN.html" if chinese else "docs/index.html")
                    label += " · 此版无该页，查看目录" if chinese else " · Topic unavailable, see contents"
                if not (site / target).is_file():
                    raise ValueError(f"Missing destination: {target}")
                href = relative(folder / page, target)
                suffix = "" if available else "?missing=topic"
                links.append(f'<a href="{escape(href)}{suffix}" data-edition>{escape(label)}</a>')
            placeholder = "<!-- guide-editions -->"
            if source.count(placeholder) != 1:
                raise ValueError(f"Missing version picker: {page}")
            path.write_text(source.replace(placeholder, "".join(links)), encoding="utf-8", newline="\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("prepare", "archive"))
    parser.add_argument("root", type=Path)
    parser.add_argument("tag")
    parser.add_argument("--fetch", action="store_true")
    args = parser.parse_args()
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+(?:-(?:alpha|beta|rc)\.[0-9]+)?", args.tag):
        parser.error("invalid release tag")
    if args.mode == "prepare":
        prepare(args.root, args.tag)
    else:
        archive(args.root, args.tag, args.fetch)
        link_editions(args.root, args.tag)
