"""Build a local, per-edition search index, including commands and error messages."""
from html.parser import HTMLParser
import hashlib
import json
from pathlib import Path


class Article(HTMLParser):
    def __init__(self):
        super().__init__()
        self.parts = []
        self.section = ""
        self.fragment = ""
        self.content = []
        self.heading = None
        self.ignore = 0

    def flush(self):
        body = " ".join(" ".join(self.content).split())
        if self.section or body:
            self.parts.append([self.fragment, self.section, body])
        self.content = []

    def handle_starttag(self, tag, attrs):
        if tag in ("nav", "button", "script", "style"):
            self.ignore += 1
        if self.ignore:
            return
        if tag in ("h1", "h2", "h3", "h4"):
            self.flush()
            self.fragment = dict(attrs).get("id", "")
            self.heading = []

    def handle_endtag(self, tag):
        if tag in ("nav", "button", "script", "style"):
            self.ignore -= 1
        if not self.ignore and tag in ("h1", "h2", "h3", "h4") and self.heading is not None:
            self.section = "".join(self.heading).strip()
            self.heading = None

    def handle_data(self, text):
        if not self.ignore:
            (self.content if self.heading is None else self.heading).append(text)

    def sections(self, document):
        self.feed(document.split('<article class="prose">', 1)[1].split("</article>", 1)[0])
        self.close()
        self.flush()
        return self.parts


def index_guides(files, chinese):
    records = []
    for path, html in files.items():
        if path.parts[0] != "docs":
            continue
        localized = path.name.endswith(".zh-CN.html")
        if not chinese and localized:
            continue
        if chinese and not localized and path.with_suffix(".zh-CN.html") in files:
            continue
        sections = Article().sections(html)
        title = sections[0][1] + ("（英文）" if chinese and not localized else "")
        records.append([path.as_posix(), title, sections])
    data = json.dumps(records, ensure_ascii=False, separators=(",", ":"))
    digest = hashlib.sha256(data.encode()).hexdigest()
    return Path(f"assets/search-{'zh' if chinese else 'en'}.{digest}.json"), data
