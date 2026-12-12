"""Check the generated documentation as a GitHub project site, without HTTP access."""
import argparse
import hashlib
import os
import sys
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import unquote, urljoin, urlsplit


ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
from sync_docs import SOURCES, source_blocks

if "GOLDENHOOP_GUIDE_ROOT" in os.environ:
    ROOT = Path(os.environ["GOLDENHOOP_GUIDE_ROOT"]).resolve()

BASE = "https://preview.invalid/GoldenHoop/"


class Page(HTMLParser):
    def __init__(self, path):
        super().__init__()
        self.targets = set()
        self.links = []
        self.stylesheets = []
        self.scripts = []
        self.nav_links = []
        self.blocks = {}
        self.block_sequence = []
        self.capture = None
        self.in_site_nav = False
        self.in_pre = False
        self.block_controls = []
        self.divs = []
        self.feed(path.read_text(encoding="utf-8"))
        self.close()

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        classes = set(attrs.get("class", "").split())
        if tag == "link" and "stylesheet" in attrs.get("rel", "").split():
            self.stylesheets.append(attrs["href"])
        if tag == "script" and "src" in attrs:
            self.scripts.append(attrs["src"])
        controls = self.divs[-1] if self.divs else None
        if tag == "div":
            if "code-block" in classes:
                controls = []
                self.block_controls.append(controls)
            self.divs.append(controls)
        if "id" in attrs:
            self.targets.add(attrs["id"])
        if tag == "a" and "name" in attrs:
            self.targets.add(attrs["name"])
        if tag == "nav":
            self.in_site_nav = attrs.get("class") == "site-nav"
        if tag == "a" and self.in_site_nav and "href" in attrs:
            self.nav_links.append(attrs["href"])
        if tag == "pre":
            self.in_pre = True
        if tag == "code" and self.in_pre:
            if controls is None:
                self.block_controls.append(["unwrapped-code"])
            else:
                controls.append("code")
        if tag == "button" and controls is not None:
            action = classes & {"code-copy", "code-wrap"}
            if action:
                controls.append(" ".join(sorted(action)))
        for attr in ("href", "src"):
            if attr in attrs:
                self.links.append(attrs[attr])
        if tag == "samp" or (tag == "code" and attrs.get("class", "").startswith("language-")):
            kind = "output" if tag == "samp" else attrs["class"].removeprefix("language-")
            self.capture = tag, kind, []

    def handle_endtag(self, tag):
        if tag == "div":
            self.divs.pop()
        if tag == "nav":
            self.in_site_nav = False
        if tag == "pre":
            self.in_pre = False
        if self.capture and tag == self.capture[0]:
            _, kind, parts = self.capture
            value = "".join(parts)
            self.blocks.setdefault(kind, []).append(value)
            self.block_sequence.append((kind, value))
            self.capture = None

    def handle_data(self, data):
        if self.capture:
            self.capture[2].append(data)


def check(site):
    pages = {p.relative_to(site).as_posix(): Page(p) for p in site.rglob("*.html")
             if "dev" != p.relative_to(site).parts[0]}
    expected_assets = {}
    for source, stem, suffix in (("site.css", "style", "css"), ("site.js", "site", "js")):
        data = (ROOT / "docs/site" / source).read_bytes().replace(b"\r\n", b"\n")
        path = f"assets/{stem}.{hashlib.sha256(data).hexdigest()}.{suffix}"
        if not (site / path).is_file() or (site / path).read_bytes() != data:
            raise ValueError(f"missing or stale content-addressed asset for {source}")
        expected_assets[suffix] = BASE + path
    links = 0
    for name, page in pages.items():
        for kind, refs in (("css", page.stylesheets), ("js", page.scripts)):
            if [urljoin(BASE + name, ref) for ref in refs] != [expected_assets[kind]]:
                raise ValueError(f"{name}: expected the current fingerprinted {kind} asset")
        if any(sorted(controls) != ["code", "code-copy", "code-wrap"] for controls in page.block_controls):
            raise ValueError(f"{name}: each code block needs its own copy and line-wrap controls")
        for href in page.links:
            url = urlsplit(urljoin(BASE + name, href))
            if url.netloc != "preview.invalid":
                continue
            path = unquote(url.path)
            if site.name == "dev" and path in ("/index.html", "/zh/index.html"):
                if not (site.parent / path.lstrip("/")).is_file():
                    raise ValueError(f"{name}: missing release edition {href}")
                continue
            if not path.startswith("/GoldenHoop/"):
                raise ValueError(f"{name}: {href} escapes the project site")
            target = site / path.removeprefix("/GoldenHoop/")
            if target.is_dir():
                target /= "index.html"
            if not target.is_file():
                raise ValueError(f"{name}: missing target {href}")
            destination = pages.get(target.relative_to(site).as_posix())
            if destination and url.fragment and unquote(url.fragment) not in destination.targets:
                raise ValueError(f"{name}: missing anchor {href}")
            links += 1
    for source in (ROOT / "docs").rglob("*.md"):
        output = source.relative_to(ROOT).with_suffix(".html")
        if source.name in {"README.md", "README.zh-CN.md"}:
            output = output.with_name(output.name.replace("README", "index"))
        if output.as_posix() not in pages:
            raise ValueError(f"Guide not published: {source}")
    blocks = source_blocks(ROOT)
    languages = {step: language for source in SOURCES.values() for step, language in source.items()}
    for home, suffix in [("index.html", ""), ("zh/index.html", ".zh-CN")]:
        index_url = f"{BASE}docs/index{suffix}.html"
        if index_url not in {urljoin(BASE + home, href) for href in pages[home].nav_links}:
            raise ValueError(f"{home}: Docs must open the index in the current language")
        if pages[home].blocks.get("output") != [blocks["expected-output"]]:
            raise ValueError(f"{home}: terminal preview differs from expected-output")
        for lang, guide in [("rust", "quickstart-rust"), ("python", "quickstart")]:
            example = blocks[f"{lang}-example"]
            if pages[home].blocks.get(lang) != [example]:
                raise ValueError(f"{home}: {lang} example differs from {lang}-example")
            path = f"docs/{guide}{suffix}.html"
            if not {"start-local-service", "finish-local-demo"} <= pages[path].targets:
                raise ValueError(f"{path}: the quickstart must include service setup and cleanup")
            sdk_steps = (["rust-project", "rust-manifest", "rust-example", "rust-run", "expected-output"]
                         if lang == "rust" else ["python-install", "python-example", "python-run", "expected-output", "cli-run"])
            steps = ["compose-start", "compose-client", "service-load", "service-start", "service-profiles",
                     *sdk_steps, "service-finish"]
            expected = [(languages[step], blocks[step]) for step in steps]
            snippets = {value for _, value in expected}
            observed = [block for block in pages[path].block_sequence if block[1] in snippets]
            if observed != expected:
                raise ValueError(f"{path}: expected each canonical step once, in order: {', '.join(steps)}")
    spec = Path("spec/domain.openapi.json")
    if (site / spec).read_bytes() != (ROOT / spec).read_bytes():
        raise ValueError("Published OpenAPI schema differs from the repository")
    print(f"Verified {len(pages)} pages, {links} local links, SDK examples, expected output and OpenAPI.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("site", type=Path)
    check(parser.parse_args().site)
