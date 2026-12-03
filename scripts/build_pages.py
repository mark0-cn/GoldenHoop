#!/usr/bin/env python3
"""Build the project Pages site from its Markdown documentation (Python 3.11+)."""

import argparse
import posixpath
import re
from html import escape, unescape
from pathlib import Path
from urllib.parse import quote, unquote, urlsplit, urlunsplit

from markdown import Markdown
from markdown.treeprocessors import Treeprocessor


ROOT = Path(__file__).resolve().parents[1]
DOCS = ROOT / "docs"
TEMPLATES = DOCS / "site"
REPOSITORY = "https://github.com/mark0-cn/GoldenHoop"
OPENAPI = ROOT / "spec/domain.openapi.json"


def doc_path(source):
    path = source.relative_to(ROOT)
    return path.with_name("index.html") if path.name == "README.md" else path.with_suffix(".html")


def relative(page, target):
    return posixpath.relpath(target.as_posix(), page.parent.as_posix())


def site_link(url, source, page, routes, image=False):
    parts = urlsplit(url)
    main_blob = "/mark0-cn/GoldenHoop/blob/main/"
    if parts.scheme == "https" and parts.netloc == "github.com" and parts.path.startswith(main_blob):
        target = ROOT / unquote(parts.path.removeprefix(main_blob))
        if target not in routes:
            return url
    elif parts.scheme or parts.netloc or not parts.path:
        return url
    else:
        target = (source.parent / unquote(parts.path)).resolve()
    if not target.is_relative_to(ROOT) or not target.exists():
        raise ValueError(f"{source.relative_to(ROOT)}: invalid repository link: {url}")
    if target in routes:
        path = quote(relative(page, routes[target]))
    else:
        mode = "tree" if target.is_dir() else "blob"
        path = f"{REPOSITORY}/{mode}/main/{quote(target.relative_to(ROOT).as_posix())}"
        if image:
            path += "?raw=true"
    if parts.query or parts.fragment:
        rewritten = urlsplit(path)
        return urlunsplit(rewritten._replace(query=parts.query or rewritten.query, fragment=parts.fragment))
    return path


class DocumentLinks(Treeprocessor):
    def __init__(self, source, page, routes):
        self.source, self.page, self.routes = source, page, routes

    def run(self, root):
        for element in root.iter():
            key = {"a": "href", "img": "src"}.get(element.tag)
            if key in element.attrib:
                element.set(key, site_link(element.get(key), self.source, self.page, self.routes, key == "src"))


def github_slugs():
    used = set()

    def slugify(label, separator):
        base = re.sub(r"[^\w\s-]", "", unescape(label).lower()).replace(" ", separator)
        slug = base
        index = 0
        while slug in used:
            index += 1
            slug = f"{base}-{index}"
        used.add(slug)
        return slug

    return slugify


def layout(page, title, body, chinese, alternate, home=False):
    root = relative(page, Path(".")) + "/"
    docs_label, examples_label = ("文档", "示例") if chinese else ("Docs", "Examples")
    home_page = "zh/index.html" if chinese else "index.html"
    examples = "docs/examples.zh-CN.html" if chinese else "docs/examples.html"
    alt_lang, alt_label = ("en", "English") if chinese else ("zh-CN", "中文")
    if alternate:
        alt = f'<a href="{relative(page, alternate)}" hreflang="{alt_lang}" lang="{alt_lang}">{alt_label}</a>'
    else:
        alt = f'<a href="{root}zh/index.html" hreflang="zh-CN" lang="zh-CN">中文首页</a>'
    return f"""<!doctype html>
<html lang="{'zh-CN' if chinese else 'en'}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{escape(title)} · GoldenHoop</title>
<link rel="icon" href="{root}assets/icon.svg" type="image/svg+xml">
<link rel="stylesheet" href="{root}assets/style.css">
</head>
<body>
<a class="skip-link" href="#main">{'跳至正文' if chinese else 'Skip to content'}</a>
<header class="site-header"><div class="site-bar">
<a class="brand" href="{root}{home_page}"><span class="brand-mark" aria-hidden="true">G</span><span class="brand-name">GoldenHoop</span></a>
<nav class="site-nav" aria-label="{'主导航' if chinese else 'Main navigation'}">
<a href="{root}docs/index.html">{docs_label}</a><a href="{root}{examples}">{examples_label}</a>
<a href="{REPOSITORY}">GitHub</a>{alt}</nav></div></header>
<main id="main" class="{'home' if home else 'doc-shell'}">{body}</main>
<footer class="site-footer"><span>GoldenHoop</span> · <a href="{REPOSITORY}/blob/main/LICENSE">Apache-2.0</a></footer>
</body>
</html>
"""


def document(source, page, routes):
    chinese = source.name.endswith(".zh-CN.md")
    sibling = source.with_name(source.name.replace(".zh-CN.md", ".md") if chinese else source.stem + ".zh-CN.md")
    md = Markdown(
        extensions=["fenced_code", "tables", "sane_lists", "toc"],
        extension_configs={"toc": {"slugify": github_slugs()}},
    )
    md.treeprocessors.register(DocumentLinks(source, page, routes), "site_links", 1)
    article = md.convert(source.read_text(encoding="utf-8"))
    if not md.toc_tokens or md.toc_tokens[0]["level"] != 1:
        raise ValueError(f"{source}: document needs an H1 title")
    heading = md.toc_tokens[0]
    title = heading["name"]
    sections = [node for node in heading["children"] if node["level"] == 2]
    if len(sections) >= 3:
        links = "".join(
            f'<li><a href="#{escape(node["id"])}">{escape(unescape(node["name"]))}</a></li>'
            for node in sections
        )
        toc = f'<details class="on-this-page"><summary>{"本页目录" if chinese else "On this page"}</summary><ul>{links}</ul></details>'
        article = article.replace("</h1>", f"</h1>\n{toc}", 1)
    diagram = '<pre><code class="language-mermaid">'
    if diagram in article:
        diagram_url = f"{REPOSITORY}/blob/main/{quote(source.relative_to(ROOT).as_posix())}"
        caption = "在 GitHub 上查看关系图" if chinese else "View the rendered diagram on GitHub"
        article = article.replace(diagram, f'<p><a href="{diagram_url}">{caption}</a></p>\n{diagram}')
    home = Path("zh/index.html" if chinese else "index.html")
    crumbs = f'<a href="{relative(page, home)}">{"首页" if chinese else "Home"}</a>'
    if source != DOCS / "README.md":
        crumbs += f' / <a href="{relative(page, Path("docs/index.html"))}">{"文档" if chinese else "Docs"}</a>'
    body = f'<nav class="breadcrumbs" aria-label="{"面包屑" if chinese else "Breadcrumb"}">{crumbs}</nav>\n<article class="prose">{article}</article>'
    return layout(page, title, body, chinese, routes.get(sibling))


def homepage(chinese, page):
    lang = "zh" if chinese else "en"
    suffix = ".zh-CN.md" if chinese else ".md"
    body = (TEMPLATES / f"home.{lang}.html").read_text(encoding="utf-8")
    values = {"root": relative(page, Path(".")) + "/"}
    for language, guide in (("python", "quickstart"), ("rust", "quickstart-rust")):
        source = DOCS / (guide + suffix)
        match = re.search(rf"^```{language}\n(.*?)^```$", source.read_text(encoding="utf-8"), re.M | re.S)
        if not match:
            raise ValueError(f"{source}: missing {language} example")
        values[language + "_example"] = escape(match[1], quote=False)
    body = re.sub(r"{{(\w+)}}", lambda match: values[match[1]], body)
    title = "智能体代码沙箱" if chinese else "Code sandboxes for agents"
    return layout(page, title, body, chinese, Path("index.html" if chinese else "zh/index.html"), home=True)


def build(output):
    output = output.resolve()
    if output.is_relative_to(DOCS) or (output.exists() and (not output.is_dir() or any(output.iterdir()))):
        raise ValueError("use a new or empty output directory outside the documentation sources")
    sources = sorted(DOCS.rglob("*.md"))
    routes = {source: doc_path(source) for source in sources}
    routes.update({
        ROOT / "README.md": Path("index.html"),
        ROOT / "README.zh-CN.md": Path("zh/index.html"),
        OPENAPI: OPENAPI.relative_to(ROOT),
    })
    files = {routes[source]: document(source, routes[source], routes) for source in sources}
    for chinese in (False, True):
        page = Path("zh/index.html" if chinese else "index.html")
        files[page] = homepage(chinese, page)
    files[Path(".nojekyll")] = ""
    for path, content in files.items():
        dest = output / path
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_text(content, encoding="utf-8", newline="\n")
    for src, dest in (
        (TEMPLATES / "site.css", Path("assets/style.css")),
        (TEMPLATES / "icon.svg", Path("assets/icon.svg")),
        (OPENAPI, routes[OPENAPI]),
    ):
        (output / dest).parent.mkdir(parents=True, exist_ok=True)
        (output / dest).write_bytes(src.read_bytes())
    print(f"Built {len(sources)} guides and two home pages in {output}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True, type=Path, help="new or empty output directory")
    try:
        build(parser.parse_args().output)
    except (OSError, ValueError) as error:
        parser.exit(1, f"{parser.prog}: {error}\n")
