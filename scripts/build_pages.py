#!/usr/bin/env python3
"""Build the project Pages site from its Markdown documentation (Python 3.11+)."""

import argparse
import hashlib
import os
import posixpath
import re
from html import escape, unescape
from pathlib import Path
from urllib.parse import quote, unquote, urlsplit, urlunsplit

from benchmark_report import dashboard, read_history, verified_graphs
from markdown import Markdown
from markdown.treeprocessors import Treeprocessor
from pygments.lexers.python import PythonLexer
from pygments.lexers.rust import RustLexer
from pygments.token import Comment, Keyword, Name, Number, String
from sync_docs import source_blocks


ROOT = Path(os.environ.get("GOLDENHOOP_GUIDE_ROOT", Path(__file__).resolve().parents[1])).resolve()
EDITION = os.environ.get("GOLDENHOOP_GUIDE_EDITION", "main")
if not re.fullmatch(r"main|v[0-9]+\.[0-9]+\.[0-9]+(?:-(?:alpha|beta|rc)\.[0-9]+)?", EDITION):
    raise ValueError("invalid documentation edition")
DOCS = ROOT / "docs"
TEMPLATES = DOCS / "site"
REPOSITORY = "https://github.com/mark0-cn/GoldenHoop"
OPENAPI = ROOT / "spec/domain.openapi.json"
ASSETS = {
    TEMPLATES / "site.css": Path("assets/style.css"),
    TEMPLATES / "site.js": Path("assets/site.js"),
    **{svg: Path("assets") / svg.name for svg in sorted(TEMPLATES.glob("*.svg"))},
    OPENAPI: OPENAPI.relative_to(ROOT),
}
QUICKSTARTS = {"quickstart.md", "quickstart.zh-CN.md", "quickstart-rust.md", "quickstart-rust.zh-CN.md"}
SHARED_ANCHORS = {"start-local-service", "finish-local-demo"}
SHARED_CHAPTER = re.compile(r"^<!-- pages:shared (start|finish) -->\n(.*?)^<!-- /pages:shared -->$", re.M | re.S)
CODE = re.compile(r'<pre><code(?: class="language-([\w.+-]+)")?>(.*?)</code></pre>', re.S)
CODE_LANGUAGES = {"bash": "Bash", "sh": "Shell", "json": "JSON", "rust": "Rust", "python": "Python",
                  "toml": "TOML", "yaml": "YAML", "sql": "SQL", "mermaid": "Mermaid"}


def doc_path(source):
    path = source.relative_to(ROOT)
    if path.name in {"README.md", "README.zh-CN.md"}:
        return path.with_name(path.name.replace("README", "index")).with_suffix(".html")
    return path.with_suffix(".html")


def relative(page, target):
    return posixpath.relpath(target.as_posix(), page.parent.as_posix())


def read_assets():
    """Snapshot the bytes once so every page links to the exact files this build writes."""
    assets = {}
    for source, target in ASSETS.items():
        data = source.read_bytes()
        if target.suffix in {".css", ".js", ".svg"}:
            # Publish the same bytes (and URL) from CRLF and LF checkouts.
            data = data.replace(b"\r\n", b"\n")
            target = target.with_stem(f"{target.stem}.{hashlib.sha256(data).hexdigest()}")
        assets[source] = (target, data)
    return assets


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
    if (source.name in QUICKSTARTS and "-rust" in source.name
            and target == source.with_name(source.name.replace("-rust", "", 1))
            and parts.fragment in SHARED_ANCHORS and not parts.query):
        return "#" + parts.fragment
    if target in routes:
        path = quote(relative(page, routes[target]))
    else:
        mode = "tree" if target.is_dir() else "blob"
        path = f"{REPOSITORY}/{mode}/{EDITION}/{quote(target.relative_to(ROOT).as_posix())}"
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


def localized_doc(stem, chinese):
    return Path(f"docs/{stem}{'.zh-CN' if chinese else ''}.html")


def nav_link(page, target, label, fragment=""):
    current = ' aria-current="page"' if page == target and not fragment else ""
    href = relative(page, target) + ("#" + quote(fragment) if fragment else "")
    return f'<a href="{href}"{current}>{escape(label)}</a>'


def doc_navigation(page, chinese):
    index = localized_doc("index", chinese)
    if chinese:
        entries = [
            (index, "文档首页", ""),
            (localized_doc("quickstart-rust", True), "快速开始", ""),
            (localized_doc("clients", True), "接入已有服务", ""),
            (localized_doc("choose-runtime", True), "运行时与部署", ""),
            (localized_doc("examples", True), "场景示例", ""),
            (Path("docs/control.html"), "API 参考（英文）", "rest-surface"),
            (localized_doc("design", True), "系统架构", ""),
            (localized_doc("performance", True), "性能基准", ""),
            (Path("docs/development/index.html"), "开发与维护（英文）", ""),
        ]
    else:
        entries = [
            (index, "Documentation", ""),
            (localized_doc("quickstart-rust", False), "Quick start", ""),
            (Path("docs/clients.html"), "Connect to a service", ""),
            (localized_doc("choose-runtime", False), "Runtimes and deployment", ""),
            (localized_doc("examples", False), "Examples", ""),
            (Path("docs/control.html"), "API reference", "rest-surface"),
            (localized_doc("design", False), "Architecture", ""),
            (localized_doc("performance", False), "Performance", ""),
            (Path("docs/development/index.html"), "Development", ""),
        ]
    title = "文档导航" if chinese else "Documentation navigation"
    arch = localized_doc("design", chinese)
    chapters = [
        (localized_doc("development/" + stem, chinese), zh if chinese else en)
        for stem, en, zh in (
            ("control-flow", "Requests and recovery", "请求与恢复"),
            ("runtime-internals", "Runtime drivers", "运行时驱动"),
            ("storage", "Storage and ownership", "存储与归属"),
            ("network", "Egress and credentials", "网络与凭据"),
        )
    ]
    chapter_links = ""
    if page == arch or any(page == target for target, _ in chapters):
        chapter_links = '<ul class="arch-chapters">' + "".join(
            f"<li>{nav_link(page, target, label)}</li>" for target, label in chapters
        ) + "</ul>"
    links = "".join(f"<li>{nav_link(page, *entry)}{chapter_links if entry[0] == arch else ''}</li>"
                    for entry in entries)
    return (f'<aside class="doc-sidebar"><details class="doc-menu" open><summary>{title}</summary>'
            f'<nav aria-label="{title}"><ul>{links}</ul></nav></details></aside>')


def ui_icon(name):
    shapes = {
        "branch": '<circle cx="5" cy="4" r="2"/><circle cx="5" cy="16" r="2"/><circle cx="15" cy="5" r="2"/><path d="M5 6v8m0-2c6 0 10-2 10-5"/>',
        "file": '<path d="M5 2.5h6.5L16 7v10.5H5zM11 3v4.5h4.5"/>',
        "copy": '<rect x="7" y="7" width="10" height="11" rx="2"/><path d="M12.5 4V3.5A1.5 1.5 0 0 0 11 2H4a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h.5"/>',
        "wrap": '<path d="M2.5 5h15M2.5 9.5h11a3.5 3.5 0 0 1 0 7H9m2.5-2.5L9 16.5l2.5 2.5M2.5 14h3"/>',
    }
    return (f'<svg class="ui-icon" width="16" height="16" viewBox="0 0 20 20" fill="none" '
            f'stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" '
            f'aria-hidden="true" focusable="false">{shapes[name]}</svg>')


def code_block(code_html, language, chinese, label=None, guide_link=""):
    name = label or CODE_LANGUAGES.get(language, language) or ("文本" if chinese else "Plain text")
    copy, copied = ("复制", "已复制") if chinese else ("Copy", "Copied")
    wrap = "自动换行" if chinese else "Wrap lines"
    verb = f"复制 {name}" if chinese else f"Copy {name}"
    failure = "请手动复制代码。" if chinese else "Use your browser's copy command."
    syntax = f' class="language-{escape(language)}"' if language else ""
    return (
        f'<div class="code-block"><div class="code-toolbar"><span class="code-name">'
        f'{ui_icon("file") if label else ""}{escape(name)}</span>{guide_link}'
        '<span class="code-status" role="status"></span>'
        f'<button type="button" class="code-wrap" hidden aria-pressed="true">{ui_icon("wrap")}{wrap}</button>'
        f'<button type="button" class="code-copy" hidden aria-label="{escape(verb)}" '
        f'data-copied="{escape(copied)}" data-copy-failed="{escape(failure)}">{ui_icon("copy")}{copy}</button>'
        f'</div><pre><code{syntax}>{code_html}</code></pre></div>'
    )


def layout(page, title, body, chinese, alternate, routes, home=False):
    root = relative(page, Path(".")) + "/"
    docs_label, examples_label = ("文档", "示例") if chinese else ("Docs", "Examples")
    home_page = "zh/index.html" if chinese else "index.html"
    alt_lang, alt_label = ("en", "English") if chinese else ("zh-CN", "中文")
    if alternate:
        alt = f'<a href="{relative(page, alternate)}" hreflang="{alt_lang}" lang="{alt_lang}">{alt_label}</a>'
    else:
        alt = f'<a href="{root}docs/index.zh-CN.html" hreflang="zh-CN" lang="zh-CN">中文文档</a>'
    edition = ("当前文档版本 " if chinese else "Documentation for ") + EDITION
    switch = ""
    if os.environ.get("GOLDENHOOP_GUIDE_EDITION"):
        target = ("../" if EDITION == "main" else "dev/") + home_page
        label = (("发行版" if chinese else "Release") if EDITION == "main" else
                 ("开发版" if chinese else "Development"))
        switch = f'<a href="{root}{target}">{label}</a>'
    return f"""<!doctype html>
<html lang="{'zh-CN' if chinese else 'en'}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{escape(title)} · GoldenHoop</title>
<link rel="icon" href="{relative(page, routes[TEMPLATES / "icon.svg"])}" type="image/svg+xml">
<link rel="stylesheet" href="{relative(page, routes[TEMPLATES / "site.css"])}">
<script src="{relative(page, routes[TEMPLATES / "site.js"])}" defer></script>
</head>
<body>
<a class="skip-link" href="#main">{'跳至正文' if chinese else 'Skip to content'}</a>
<header class="site-header"><div class="site-bar">
<div class="site-identity">
<a class="brand" href="{root}{home_page}"><span class="brand-mark" aria-hidden="true">G</span><span class="brand-name">GoldenHoop</span></a>
<a class="site-edition" href="{REPOSITORY}/tree/{EDITION}" aria-label="{edition}" title="{edition}">{ui_icon("branch")}{EDITION}</a>{switch}</div>
<nav class="site-nav" aria-label="{'主导航' if chinese else 'Main navigation'}">
{nav_link(page, localized_doc("index", chinese), docs_label)}{nav_link(page, localized_doc("examples", chinese), examples_label)}
{nav_link(page, localized_doc("design", chinese), "系统架构" if chinese else "Architecture")}
<a href="{REPOSITORY}/releases">{'发布版本' if chinese else 'Releases'}</a>
<a href="{REPOSITORY}">GitHub</a>{alt}</nav></div></header>
<main id="main" class="{'home' if home else 'doc-shell'}">{body}</main>
<footer class="site-footer"><span>GoldenHoop</span> · <a href="{REPOSITORY}/blob/main/LICENSE">Apache-2.0</a></footer>
</body>
</html>
"""


def quickstart_content(source, content):
    if source.name not in QUICKSTARTS or "-rust" not in source.name:
        return content
    shared_source = source.with_name(source.name.replace("-rust", "", 1))
    chapters = SHARED_CHAPTER.findall(shared_source.read_text(encoding="utf-8"))
    if sorted(name for name, _ in chapters) != ["finish", "start"]:
        raise ValueError(f"{shared_source}: expected one shared start and finish chapter")
    shared = dict(chapters)
    intro, heading, steps = content.partition("\n## ")
    if not heading:
        raise ValueError(f"{source}: missing Rust quickstart steps")
    return f"{intro.rstrip()}\n\n{shared['start'].strip()}\n\n## {steps.rstrip()}\n\n{shared['finish'].strip()}\n"


def quickstart_navigation(page, chinese):
    title = "选择 SDK 语言" if chinese else "Choose an SDK language"
    rust_link = nav_link(page, localized_doc("quickstart-rust", chinese), "Rust")
    python_link = nav_link(page, localized_doc("quickstart", chinese), "Python")
    return f'<nav class="sdk-choice" aria-label="{title}"><span>{title}</span>{rust_link}{python_link}</nav>'


def outline(nodes):
    if not nodes:
        return ""
    links = "".join(
        f'<li><a href="#{escape(node["id"])}">{escape(unescape(node["name"]))}</a>'
        f'{outline([child for child in node["children"] if child["level"] <= 3])}</li>'
        for node in nodes
    )
    return f"<ul>{links}</ul>"


def document(source, page, routes, history=(), graphs=None):
    chinese = source.name.endswith(".zh-CN.md")
    sibling = source.with_name(source.name.replace(".zh-CN.md", ".md") if chinese else source.stem + ".zh-CN.md")
    md = Markdown(
        extensions=["fenced_code", "tables", "sane_lists", "toc"],
        extension_configs={"toc": {"slugify": github_slugs()}},
    )
    md.treeprocessors.register(DocumentLinks(source, page, routes), "site_links", 1)
    article = md.convert(quickstart_content(source, source.read_text(encoding="utf-8")))
    if not md.toc_tokens or md.toc_tokens[0]["level"] != 1:
        raise ValueError(f"{source}: document needs an H1 title")
    heading = md.toc_tokens[0]
    title = heading["name"]
    under_title = quickstart_navigation(page, chinese) if source.name in QUICKSTARTS else ""
    sections = [node for node in heading["children"] if node["level"] == 2]
    if len(sections) >= 2:
        toc_label = "本页目录" if chinese else "On this page"
        under_title += (
            f'<nav class="on-this-page" aria-label="{toc_label}">'
            f'<p class="toc-title">{toc_label}</p>{outline(sections)}</nav>'
        )
    if under_title:
        article = article.replace("</h1>", f"</h1>\n{under_title}", 1)
    diagram = '<pre><code class="language-mermaid">'
    if diagram in article:
        diagram_url = f"{REPOSITORY}/blob/main/{quote(source.relative_to(ROOT).as_posix())}"
        caption = "在 GitHub 上查看关系图" if chinese else "View the rendered diagram on GitHub"
        article = article.replace(diagram, f'<p><a href="{diagram_url}">{caption}</a></p>\n{diagram}')
    article = CODE.sub(lambda match: code_block(match[2], match[1], chinese), article)
    if source in (DOCS / "performance.md", DOCS / "performance.zh-CN.md"):
        article = article.replace("<!-- benchmark-results -->", dashboard(history, chinese, graphs or {}))
    table_label = "可横向滚动的表格" if chinese else "Scrollable table"
    article = article.replace("<table>", f'<div class="table-scroll" role="region" aria-label="{table_label}" tabindex="0"><table>')
    article = article.replace("</table>", "</table></div>")
    home = Path("zh/index.html" if chinese else "index.html")
    crumbs = f'<a href="{relative(page, home)}">{"首页" if chinese else "Home"}</a>'
    index = localized_doc("index", chinese)
    if page != index:
        crumbs += " / " + nav_link(page, index, "文档" if chinese else "Docs")
    body = (
        doc_navigation(page, chinese)
        + f'<div class="doc-content"><nav class="breadcrumbs" aria-label="{"面包屑" if chinese else "Breadcrumb"}">{crumbs}</nav>'
        + f'\n<article class="prose">{article}</article></div>'
    )
    return layout(page, title, body, chinese, routes.get(sibling), routes)


def highlight_example(source, language):
    lexer = {"python": PythonLexer, "rust": RustLexer}[language]()
    styles = (
        (Keyword, "keyword"), (String, "string"), (Number, "number"), (Comment, "comment"),
        (Name.Function, "name"), (Name.Class, "name"), (Name.Builtin, "name"), (Name.Exception, "name"),
    )
    parts = []
    # The higher-level Pygments token stream can strip or append newlines.
    for _, token, text in lexer.get_tokens_unprocessed(source):
        text = escape(text, quote=False)
        style = next((css for kind, css in styles if token in kind), None)
        parts.append(f'<span class="syn-{style}">{text}</span>' if style else text)
    return "".join(parts)


def home_examples(page, chinese, blocks):
    label = "选择示例语言" if chinese else "Choose an example language"
    tabs, panels = [], []
    for language, filename, guide in (
        ("rust", "src/main.rs", "quickstart-rust"), ("python", "quickstart.py", "quickstart"),
    ):
        name = CODE_LANGUAGES[language]
        panel = f"example-{language}"
        tabs.append(f'<a href="#{panel}" id="{panel}-tab" data-sdk-tab>{name}</a>')
        guide_label = f"{name} 快速开始" if chinese else f"{name} quickstart"
        guide_link = nav_link(page, localized_doc(guide, chinese), guide_label)
        code = code_block(highlight_example(blocks[f"{language}-example"], language), language, chinese,
                          filename, f'<span class="sdk-guide">{guide_link}</span>')
        panels.append(
            f'<section class="sdk-panel" id="{panel}" data-sdk-panel>'
            f'{code}</section>'
        )
    return (
        f'<div class="sdk-examples" data-sdk-tabs><div class="sdk-tab-list" aria-label="{label}">'
        + " ".join(tabs) + "</div>" + "".join(panels) + "</div>"
    )


def homepage(chinese, page, blocks, routes):
    lang = "zh" if chinese else "en"
    body = (TEMPLATES / f"home.{lang}.html").read_text(encoding="utf-8")
    output = escape(blocks["expected-output"], quote=False).splitlines(keepends=True)
    if output:
        output[-1] = f"<strong>{output[-1]}</strong>"
    values = {
        "root": relative(page, Path(".")) + "/",
        "sdk_examples": home_examples(page, chinese, blocks),
        "expected_output": "".join(output),
    }
    body = re.sub(r"{{(\w+)}}", lambda match: values[match[1]], body)
    title = "智能体代码沙箱" if chinese else "Code sandboxes for agents"
    return layout(page, title, body, chinese, Path("index.html" if chinese else "zh/index.html"), routes, home=True)


def build(output, benchmark_history=None):
    output = output.resolve()
    if output.is_relative_to(DOCS) or (output.exists() and (not output.is_dir() or any(output.iterdir()))):
        raise ValueError("use a new or empty output directory outside the documentation sources")
    sources = sorted(DOCS.rglob("*.md"))
    assets = read_assets()
    routes = {source: doc_path(source) for source in sources}
    routes.update({
        ROOT / "README.md": Path("index.html"),
        ROOT / "README.zh-CN.md": Path("zh/index.html"),
        **{source: target for source, (target, _) in assets.items()},
    })
    history = read_history(benchmark_history)
    graphs = verified_graphs(*history[0]) if history else {}
    files = {routes[source]: document(source, routes[source], routes, history, graphs) for source in sources}
    blocks = source_blocks(ROOT)
    for chinese in (False, True):
        page = Path("zh/index.html" if chinese else "index.html")
        files[page] = homepage(chinese, page, blocks, routes)
    files[Path(".nojekyll")] = ""
    for path, content in files.items():
        dest = output / path
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_text(content, encoding="utf-8", newline="\n")
    for source, (dest, data) in assets.items():
        (output / dest).parent.mkdir(parents=True, exist_ok=True)
        (output / dest).write_bytes(data)
        # Preserve stable URLs for cached pages, direct asset links and the CSS logo.
        if dest != ASSETS[source]:
            (output / ASSETS[source]).write_bytes(data)
    if graphs:
        latest = history[0][0]
        dest = output / "assets" / "benchmarks" / f'{latest["run_id"]}-{latest["run_attempt"]}'
        dest.mkdir(parents=True)
        for role, svg in graphs.items():
            (dest / f"{role}.svg").write_bytes(svg)
    print(f"Built {len(sources)} guides and two home pages in {output}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True, type=Path, help="new or empty output directory")
    parser.add_argument("--benchmark-history", type=Path, help="verified manual baseline artifact directories")
    try:
        args = parser.parse_args()
        build(args.output, args.benchmark_history)
    except (OSError, ValueError) as error:
        parser.exit(1, f"{parser.prog}: {error}\n")
