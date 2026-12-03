"""Check the generated documentation as a GitHub project site, without HTTP access."""
import argparse
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import unquote, urljoin, urlsplit


ROOT = Path(__file__).resolve().parents[1]
BASE = "https://preview.invalid/GoldenHoop/"


class Page(HTMLParser):
    def __init__(self, path):
        super().__init__()
        self.targets = set()
        self.links = []
        self.examples = []
        self.code = None
        self.feed(path.read_text(encoding="utf-8"))
        self.close()

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if "id" in attrs:
            self.targets.add(attrs["id"])
        if tag == "a" and "name" in attrs:
            self.targets.add(attrs["name"])
        for attr in ("href", "src"):
            if attr in attrs:
                self.links.append(attrs[attr])
        if tag == "code":
            self.code = []

    def handle_endtag(self, tag):
        if tag == "code" and self.code is not None:
            self.examples.append("".join(self.code).strip())
            self.code = None

    def handle_data(self, data):
        if self.code is not None:
            self.code.append(data)


def check(site):
    pages = {p.relative_to(site).as_posix(): Page(p) for p in site.rglob("*.html")}
    links = 0
    for name, page in pages.items():
        for href in page.links:
            url = urlsplit(urljoin(BASE + name, href))
            if url.netloc != "preview.invalid":
                continue
            path = unquote(url.path)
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
        if source.name == "README.md":
            output = output.with_name("index.html")
        if output.as_posix() not in pages:
            raise ValueError(f"Guide not published: {source}")
    for home, suffix in [("index.html", ""), ("zh/index.html", ".zh-CN")]:
        for lang, guide in [("rust", "quickstart-rust"), ("python", "quickstart")]:
            source = (ROOT / "docs" / f"{guide}{suffix}.md").read_text(encoding="utf-8")
            begin = "`" * 3
            example = source.split(f"{begin}{lang}\n", 1)[1].split(f"\n{begin}", 1)[0]
            if example.strip() not in pages[home].examples:
                raise ValueError(f"{home}: {lang} example differs from its quickstart")
    spec = Path("spec/domain.openapi.json")
    if (site / spec).read_bytes() != (ROOT / spec).read_bytes():
        raise ValueError("Published OpenAPI schema differs from the repository")
    print(f"Verified {len(pages)} pages, {links} local links, both SDK examples and OpenAPI.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("site", type=Path)
    check(parser.parse_args().site)
