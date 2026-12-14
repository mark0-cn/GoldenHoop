"""Check the generated documentation as a GitHub project site, without HTTP access."""
import argparse
import hashlib
import json
import os
import re
import sys
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import unquote, urljoin, urlsplit


ROOT = Path(__file__).resolve().parents[1]
BUILDER = ROOT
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
        self.locale = None
        self.search = None
        self.editions = []
        self.language = None
        self.blocks = {}
        self.block_sequence = []
        self.capture = None
        self.in_site_nav = False
        self.in_pre = False
        self.in_article = False
        self.block_controls = []
        self.divs = []
        self.feed(path.read_text(encoding="utf-8"))
        self.close()

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == "article":
            self.in_article = True
        if tag == "body":
            self.search = attrs.get("data-search")
        if tag == "html":
            self.language = attrs.get("lang")
        if tag == "a" and "data-edition" in attrs:
            self.editions.append(attrs["href"])
        classes = set(attrs.get("class", "").split())
        if tag == "a" and "locale" in classes:
            self.locale = attrs.get("href")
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
        if tag == "article":
            self.in_article = False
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
        if self.in_article and self.language == "en" and not self.in_pre and re.search("[一-鿿]", data):
            raise ValueError(f"Untranslated English guide text: {data[:120]}")
        if self.capture:
            self.capture[2].append(data)


def check(site):
    pages = {p.relative_to(site).as_posix(): Page(p) for p in site.rglob("*.html")
             if "dev" != p.relative_to(site).parts[0]}
    expected_assets = {}
    for source, stem, suffix in (("site.css", "style", "css"), ("site.js", "site", "js")):
        data = (BUILDER / "docs/site" / source).read_bytes().replace(b"\r\n", b"\n")
        path = f"assets/{stem}.{hashlib.sha256(data).hexdigest()}.{suffix}"
        if not (site / path).is_file() or (site / path).read_bytes() != data:
            raise ValueError(f"missing or stale content-addressed asset for {source}")
        expected_assets[suffix] = BASE + path
    links = 0
    indexes = {}
    for name, page in pages.items():
        if name.startswith("docs/") and name.endswith(".zh-CN.html"):
            paired = name.removesuffix(".zh-CN.html") + ".html"
            if paired not in pages or urljoin(BASE + name, page.locale) != BASE + paired:
                raise ValueError(f"{name}: language switch must open the same article in English")
            if urljoin(BASE + paired, pages[paired].locale) != BASE + name:
                raise ValueError(f"{paired}: language switch must open the same article in Chinese")
        if not page.search:
            raise ValueError(f"{name}: missing search index")
        index = (site / name).parent / page.search
        index = index.resolve()
        if not index.is_relative_to(site.resolve() / "assets"):
            raise ValueError(f"{name}: search outside current edition")
        if index not in indexes:
            data = index.read_bytes()
            if hashlib.sha256(data).hexdigest() not in index.name:
                raise ValueError(f"unversioned search data: {index}")
            rows = json.loads(data)
            for path, title, sections in rows:
                if path not in pages or not title or not sections:
                    raise ValueError(f"Invalid search result {path}")
                for fragment, _, _ in sections:
                    if fragment and fragment not in pages[path].targets:
                        raise ValueError(f"Unreachable search result: {path}#{fragment}")
            indexes[index] = {row[0] for row in rows}
        if name.startswith("docs/") and name not in indexes[index]:
            raise ValueError(f"{name}: article missing from search")
        if ("zh-CN" if page.language == "zh-CN" else "en") != ("zh-CN" if "search-zh." in index.name else "en"):
            raise ValueError(f"{name}: wrong search language")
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
            demo = [key for key in ("compose-start", "compose-client", "service-load", "service-start", "service-profiles")
                    if key in blocks]
            if "managed-client" in blocks:
                steps = ["managed-client", "existing-client", *sdk_steps, *demo, "service-finish"]
            else:
                steps = [*demo, *sdk_steps, "service-finish"]
            expected = [(languages[step], blocks[step]) for step in steps]
            snippets = {value for _, value in expected}
            observed = [block for block in pages[path].block_sequence if block[1] in snippets]
            if observed != expected:
                raise ValueError(f"{path}: expected each canonical step once, in order: {', '.join(steps)}")
        commands = pages[home].blocks.get("bash", [])
        if commands.count(blocks["cli-run"]) != 1 or commands[-1] != blocks["cli-run"]:
            raise ValueError(f"{home}: CLI example differs from the checked quickstart")
        if "os-windows" in pages[home].targets:
            tunnel = pages[home].blocks["powershell"]
            if len(tunnel) != 1 or "ssh -N -L 127.0.0.1:17892:" not in tunnel[0] or commands[:-1] != tunnel * 2:
                raise ValueError(f"{home}: desktop connection instructions differ by platform")
        if (ROOT / "docs/agent-workspaces.md").exists():
            if pages[home].blocks.get("typescript") != pages[f"docs/agent-workspaces{suffix}.html"].blocks.get("typescript", [])[:1]:
                raise ValueError(f"{home}: missing or inconsistent TypeScript example")
            for marker in ("os-windows", "os-macos", "os-linux", "example-typescript"):
                if marker not in pages[home].targets:
                    raise ValueError(f"{home}: missing {marker}")
    spec = Path("spec/domain.openapi.json")
    if (site / spec).read_bytes() != (ROOT / spec).read_bytes():
        raise ValueError("Published OpenAPI schema differs from the repository")
    print(f"Verified {len(pages)} pages, {links} local links, SDK examples, expected output and OpenAPI.")


def editions(site):
    roots = [site, site / "dev", *(site / "versions").iterdir()]
    count = 0
    for root in roots:
        for path in [root / "index.html", root / "zh/index.html", *(root / "docs").rglob("*.html")]:
            hrefs = Page(path).editions
            if len(set(hrefs)) != len(roots) - 1:
                raise ValueError(f"{path}: incomplete version picker")
            for href in hrefs:
                target = (path.parent / urlsplit(href).path).resolve()
                candidates = {base for base in roots if target.is_relative_to(base.resolve())}
                if not candidates or not target.is_file():
                    raise ValueError(f"{path}: missing version target {href}")
                edition = max(candidates, key=lambda d: len(d.parts))
                if edition == root:
                    raise ValueError(f"{path}: version link points to itself")
                same_page = edition / path.relative_to(root)
                if same_page.is_file() and same_page.resolve() != target:
                    raise ValueError(f"{path}: version switch lost article")
                if not same_page.exists() and urlsplit(href).query != "missing=topic":
                    raise ValueError(f"{path}: missing fallback notice")
                count += 1
    print(f"Verified {count} switches across {len(roots)} documentation editions.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("site", type=Path)
    parser.add_argument("--editions", action="store_true")
    args = parser.parse_args()
    if args.editions:
        editions(args.site)
    else:
        check(args.site)
