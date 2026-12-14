#!/usr/bin/env python3
"""Build the project Pages site from its Markdown documentation (Python 3.11+)."""

import argparse
import hashlib
import os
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
from pygments.lexers.javascript import TypeScriptLexer
from pygments.lexers.shell import BashLexer
from sync_docs import source_blocks
from pages_navigation import chapters, localized_doc, nav_link, navigation, relative
from pages_search import index_guides


ROOT = Path(os.environ.get("GOLDENHOOP_GUIDE_ROOT", Path(__file__).resolve().parents[1])).resolve()
EDITION = os.environ.get("GOLDENHOOP_GUIDE_EDITION", "main")
if not re.fullmatch(r"main|v[0-9]+\.[0-9]+\.[0-9]+(?:-(?:alpha|beta|rc)\.[0-9]+)?", EDITION):
    raise ValueError("invalid documentation edition")
DOCS = ROOT / "docs"
# Current site chrome surrounds the Markdown and screenshots from the selected tag.
TEMPLATES = Path(__file__).resolve().parents[1] / "docs/site"
REPOSITORY = "https://github.com/mark0-cn/GoldenHoop"
OPENAPI = ROOT / "spec/domain.openapi.json"
ASSETS = {
    TEMPLATES / "site.css": Path("assets/style.css"),
    TEMPLATES / "site.js": Path("assets/site.js"),
    TEMPLATES / "icon.svg": Path("assets/icon.svg"),
    **{asset: Path("assets") / asset.name for asset in sorted((DOCS / "site").glob("*"))
       if asset.suffix in {".svg", ".png"} and asset.name != "icon.svg"},
    OPENAPI: OPENAPI.relative_to(ROOT),
}
QUICKSTARTS = {"quickstart.md", "quickstart.zh-CN.md", "quickstart-rust.md", "quickstart-rust.zh-CN.md"}
SHARED_ANCHORS = {"start-local-service", "finish-local-demo"}
SHARED_CHAPTER = re.compile(r"^<!-- pages:shared (start|finish) -->\n(.*?)^<!-- /pages:shared -->$", re.M | re.S)
CODE = re.compile(r'<pre><code(?: class="language-([\w.+-]+)")?>(.*?)</code></pre>', re.S)
CODE_LANGUAGES = {"bash": "Bash", "sh": "Shell", "json": "JSON", "rust": "Rust", "python": "Python",
                  "typescript": "TypeScript", "powershell": "PowerShell", "text": "Output",
                  "toml": "TOML", "yaml": "YAML", "sql": "SQL", "mermaid": "Mermaid"}


def doc_path(source):
    path = source.relative_to(ROOT)
    if path.name in {"README.md", "README.zh-CN.md"}:
        return path.with_name(path.name.replace("README", "index")).with_suffix(".html")
    return path.with_suffix(".html")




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

    def translated_link(self, element, url):
        # Chinese articles in beta.3 predate several translated chapters.
        parts = urlsplit(url)
        if parts.scheme or parts.netloc or not parts.path.endswith(".md"):
            return url
        translated = Path(parts.path).with_suffix(".zh-CN.md")
        target = (self.source.parent / translated).resolve()
        if target == self.source or target not in self.routes:
            return url
        if element.text:
            element.text = element.text.removesuffix("（英文）")
        if element.tail:
            element.tail = element.tail.removeprefix("（英文）")
        return urlunsplit(parts._replace(path=translated.as_posix()))

    def run(self, root):
        translate = EDITION == "v0.1.0-beta.3" and self.source.name.endswith(".zh-CN.md")
        for element in root.iter():
            key = {"a": "href", "img": "src"}.get(element.tag)
            if key in element.attrib:
                url = element.get(key)
                if translate and key == "href":
                    url = self.translated_link(element, url)
                element.set(key, site_link(url, self.source, self.page, self.routes, key == "src"))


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
    prefix = relative(page, Path(".")) + "/"
    home_page = Path("zh/index.html" if chinese else "index.html")
    alt = alternate or localized_doc("index", not chinese)
    language = "English" if chinese else "简体中文"
    if not alternate:
        language += " · 目录"
    lang = "zh" if chinese else "en"
    search = "搜索手册或报错信息" if chinese else "Search guides and errors"
    edition = (("开发版" if chinese else "Development") + " · main") if EDITION == "main" else EDITION
    edition_button = f'<span class="site-edition">{edition}</span>'
    if os.environ.get("GOLDENHOOP_GUIDE_EDITION"):
        edition_button = (f'<details class="versions"><summary class="site-edition">{edition}</summary>'
                          '<div class="edition-links"><!-- guide-editions --></div></details>')
    links = [(localized_doc("index", chinese), "手册" if chinese else "Guides"),
             (localized_doc("examples", chinese), "示例" if chinese else "Examples")]
    if DOCS.joinpath("api-reference.md").is_file():
        links.append((localized_doc("api-reference", chinese), "API"))
    top = "".join(nav_link(page, path, label) for path, label in links)
    notice = ""
    if EDITION == "main":
        notice = ("开发版手册。部分功能尚未发布。安装时请核对向导版本。" if chinese else
                  "Development guides. Some features are unreleased. Check your installer version.")
    return f"""<!doctype html>
<html lang="{'zh-CN' if chinese else 'en'}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{escape(title)} · GoldenHoop</title>
<link rel="icon" href="{relative(page, routes[TEMPLATES / 'icon.svg'])}" type="image/svg+xml">
<link rel="stylesheet" href="{relative(page, routes[TEMPLATES / 'site.css'])}">
<script src="{relative(page, routes[TEMPLATES / 'site.js'])}" defer></script>
</head>
<body data-root="{prefix}" data-search="{prefix}__GUIDE_SEARCH_{lang}__">
<a class="skip-link" href="#main">{'跳至正文' if chinese else 'Skip to content'}</a>
<header class="site-header"><div class="site-bar">
<div class="site-identity"><a class="brand" href="{relative(page, home_page)}"><span class="brand-mark" aria-hidden="true">G</span>GoldenHoop</a>
{edition_button}</div>
<button class="search-open" hidden aria-haspopup="dialog">{escape(search)}<kbd>Ctrl K</kbd></button>
<nav class="site-nav" aria-label="{'主导航' if chinese else 'Main navigation'}">
{top}<a href="{REPOSITORY}">GitHub</a><a class="locale" href="{relative(page, alt)}" hreflang="{'en' if chinese else 'zh-CN'}">{language}</a></nav>
</div></header>
{f'<div class="edition-note">{notice}</div>' if notice else ''}
<div class="edition-note" id="missing-topic" hidden>{'这个版本没有对应的页面。请在下方目录选择相关主题。' if chinese else 'This topic is unavailable in this version. Choose a related guide below.'}</div>
<dialog id="find-guide" aria-label="{search}">
<div class="find-bar"><input id="query" autofocus type="search" aria-label="{search}" placeholder="{search}" autocomplete="off">
<button type="button" class="find-close">{'关闭' if chinese else 'Close'}</button></div>
<div role="status" id="find-status"></div><div id="matches"></div></dialog>
<main id="main" class="{'home' if home else 'doc-shell'}">{body}</main>
<footer class="site-footer"><a href="{REPOSITORY}/tree/{EDITION}">GoldenHoop · {EDITION}</a>
<a href="{REPOSITORY}/releases">{'发布记录' if chinese else 'Releases'}</a>
<a href="{REPOSITORY}/blob/{EDITION}/LICENSE">Apache-2.0</a></footer>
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
    title = "选择使用方式" if chinese else "Choose a client"
    choices = [(localized_doc("quickstart", chinese), "Python", ""),
               (localized_doc("quickstart-rust", chinese), "Rust", "")]
    if (DOCS / "agent-workspaces.md").is_file():
        choices.append((localized_doc("agent-workspaces", chinese), "TypeScript", "typescript"))
    choices.append((localized_doc("quickstart", chinese), "CLI", "cli-example"))
    links = "".join(nav_link(page, *choice) for choice in choices)
    return f'<nav class="sdk-choice" aria-label="{title}"><span>{title}</span>{links}</nav>'


def outline(nodes):
    if not nodes:
        return ""
    links = "".join(
        f'<li><a href="#{escape(node["id"])}">{escape(unescape(node["name"]))}</a>'
        f'{outline([child for child in node["children"] if child["level"] <= 3])}</li>'
        for node in nodes
    )
    return f"<ul>{links}</ul>"


def document(source, page, routes, contents, history=(), graphs=None):
    chinese = source.name.endswith(".zh-CN.md")
    sibling = source.with_name(source.name.replace(".zh-CN.md", ".md") if chinese else source.stem + ".zh-CN.md")
    md = Markdown(
        extensions=["fenced_code", "tables", "sane_lists", "toc"],
        extension_configs={"toc": {"slugify": github_slugs()}},
    )
    md.treeprocessors.register(DocumentLinks(source, page, routes), "site_links", 1)
    text = quickstart_content(source, source.read_text(encoding="utf-8"))
    if source.name in QUICKSTARTS and "-rust" not in source.name:
        marker = f"<!-- snippet:{'include' if chinese else 'source'} cli-run -->"
        text = text.replace(marker, '<a name="cli-example"></a>\n\n' + marker)
    # Language selection lives in the header, including for old Markdown editions.
    text = re.sub(r"^\[(?:简体中文|English|中文)\]\([^)]+\)(?: *· *)?", "", text, count=1, flags=re.M)
    text = re.sub(r" · \[(?:简体中文|English|中文)\]\([^)]+\)$", "", text, count=1, flags=re.M)
    if not chinese:
        text = text.replace("[中文安装手册](", "[Chinese installation guide](")
    article = md.convert(text)
    if not md.toc_tokens or md.toc_tokens[0]["level"] != 1:
        raise ValueError(f"{source}: document needs an H1 title")
    heading = md.toc_tokens[0]
    title = heading["name"]
    under_title = quickstart_navigation(page, chinese) if source.name in QUICKSTARTS else ""
    sections = [node for node in heading["children"] if node["level"] == 2]
    page_outline = ""
    if len(sections) >= 2:
        toc_label = "本页目录" if chinese else "On this page"
        page_outline = (f'<nav class="on-this-page" aria-label="{toc_label}">'
                        f'<details><summary>{toc_label}</summary>{outline(sections)}</details></nav>')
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
    sidebar, pager = navigation(page, chinese, contents)
    template = TEMPLATES / "beta3" / (source.name + ".in")
    if EDITION == "v0.1.0-beta.3" and source.parent == DOCS and template.is_file():
        edit = f'{REPOSITORY}/blob/main/docs/site/beta3/{quote(template.name)}'
    else:
        edit = f'{REPOSITORY}/blob/{EDITION}/{quote(source.relative_to(ROOT).as_posix())}'
    context = f'<a class="source-link" href="{edit}">{"在 GitHub 上查看" if chinese else "View source"}</a>'
    body = (
        sidebar + page_outline
        + f'<div class="doc-content"><nav class="breadcrumbs" aria-label="{"面包屑" if chinese else "Breadcrumb"}">{crumbs}{context}</nav>'
        + f'\n<article class="prose">{article}</article>{pager}</div>'
    )
    return layout(page, title, body, chinese, routes.get(sibling), routes)


def highlight_example(source, language):
    lexer = {"python": PythonLexer, "rust": RustLexer, "typescript": TypeScriptLexer, "bash": BashLexer}[language]()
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


def tabs(label, choices):
    links, panels = [], []
    for name, identifier, content in choices:
        links.append(f'<a href="#{identifier}" id="{identifier}-tab" data-sdk-tab>{name}</a>')
        panels.append(f'<section id="{identifier}" class="sdk-panel" data-sdk-panel>{content}</section>')
    return (f'<div class="sdk-examples" data-sdk-tabs><div class="sdk-tab-list" aria-label="{label}">'
            + " ".join(links) + "</div>" + "".join(panels) + "</div>")


def home_examples(page, chinese, blocks):
    clients = [
        ("Python", "python", "quickstart.py", "quickstart", "", blocks["python-example"]),
        ("Rust", "rust", "src/main.rs", "quickstart-rust", "", blocks["rust-example"]),
    ]
    if (DOCS / "agent-workspaces.md").is_file():
        examples = []
        for suffix in ("", ".zh-CN"):
            text = (DOCS / f"agent-workspaces{suffix}.md").read_text(encoding="utf-8")
            examples.append(re.search(r"^```typescript\n(.*?)^```", text, re.M | re.S)[1])
        if examples[0] != examples[1]:
            raise ValueError("TypeScript examples differ between guides")
        clients.append(("TypeScript", "typescript", "hello.mjs", "agent-workspaces", "typescript", examples[0]))
    clients.append(("CLI", "bash", "Bash", "quickstart", "cli-example", blocks["cli-run"]))
    choices = []
    for name, language, filename, guide, anchor, example in clients:
        link = nav_link(page, localized_doc(guide, chinese), "完整步骤" if chinese else "Full guide", anchor)
        code = code_block(highlight_example(example, language), language, chinese,
                          filename, f'<span class="sdk-guide">{link}</span>')
        choices.append((name, "example-" + language, code))
    return tabs("选择示例语言" if chinese else "Choose a client", choices)


def desktop_access(chinese, page, target):
    title = "在自己的电脑上打开远程桌面" if chinese else "Open the desktop from your computer"
    help_text = ("服务器已安装可休眠桌面并允许 SSH 登录时，在电脑上运行下面的命令。"
                 "把 user 和 linux-host 换成你的登录用户名和服务器地址。" if chinese else
                 "If your server has the desktop installed and accepts SSH, replace user and linux-host "
                 "with your SSH username and server address. Run this command on your computer.")
    finish = ("保持窗口打开，在浏览器访问" if chinese else "Leave the window open and visit")
    platforms = []
    for system, language, app in (("Windows", "powershell", "PowerShell"), ("macOS", "bash", "Terminal"),
                                  ("Linux", "bash", "终端" if chinese else "Terminal")):
        shell = "ssh -N -L 127.0.0.1:17892:127.0.0.1:17892 -o ExitOnForwardFailure=yes -o ServerAliveInterval=30 user@linux-host\n"
        platforms.append((system, "os-" + system.lower(), code_block(shell, language, chinese, app)))
    guide = nav_link(page, target, "如何登录和恢复桌面" if chinese else "Sign in and resume", "windows")
    return (f'<section class="gh-section" id="remote-desktop"><h2>{title}</h2><p>{help_text}</p>'
            + tabs("你的电脑" if chinese else "Your computer", platforms)
            + f'<p>{finish} <code>http://127.0.0.1:17892/desktop/</code> · {guide}</p></section>')


def homepage(chinese, page, blocks, routes):
    language = "zh" if chinese else "en"
    template = (TEMPLATES / f"home.{language}.html").read_text(encoding="utf-8")
    available = set(routes.values())

    def url(*choices):
        for stem in choices:
            if localized_doc(stem, chinese) in available:
                return relative(page, localized_doc(stem, chinese))
        raise ValueError(f"missing guide for {choices}")

    wizard = localized_doc("interactive-installation", chinese) in available
    latest = localized_doc("download", chinese) in available
    download = url("download") if latest else f"{REPOSITORY}/releases/tag/{EDITION}"
    start = url("getting-started", "quickstart")
    connect = url("clients", "index")
    install = url("interactive-installation", "choose-runtime")
    manage = url("operations") if latest else (install + ("#重启已有实例" if chinese else "#restart-an-existing-installation")
                                                if wizard else url("index"))
    output = escape(blocks["expected-output"], quote=False)
    if latest and chinese:
        picture = relative(page, routes[DOCS / "site/console-overview.png"])
        preview = (f'<a class="home-screen" href="{start}#console">'
                   f'<img src="{picture}" width="1360" height="890" alt="控制台里有一个正在运行的沙箱"></a>')
    else:
        caption = "运行示例后，你会看到" if chinese else "Python quickstart · Run a command and release the sandbox"
        preview = (f'<figure class="gh-console"><figcaption>{caption}</figcaption>'
                   f'<pre><span>$ python quickstart.py</span>\n{output}</pre></figure>')
    if latest:
        intro = ("先设置服务地址、令牌、运行环境和镜像。示例会在沙箱里运行命令，然后删除沙箱。" if chinese else
                 "Set the URL, token, runtime profile and image first. Each example runs a command and deletes the sandbox.")
    else:
        intro = ("以下示例使用只适合运行可信代码的本机演示环境。先按完整步骤启动服务。" if chinese else
                 "These examples use the local demo for trusted code. Start the service using the full guide first.")
    questions = ""
    remote = ""
    if wizard:
        cluster = ("没有 Kubernetes，能直接安装吗？" if chinese else "Can I install without Kubernetes?")
        answer = (("可以。选择单机沙箱或桌面就够了。需要集群时，向导也能安装 K3s。" if latest else
                   "一台服务器就能运行普通沙箱或桌面。这个版本的选项 6 需要已有的 Kubernetes 集群。")
                  if chinese else ("One server is enough. The wizard can also install K3s for you." if latest else
                                   "One host can run sandboxes or a desktop. Option 6 requires an existing Kubernetes cluster."))
        faq = f'<details><summary>{cluster}</summary><p>{answer}</p></details>'
        for zh, en, guide, section in (
            ("无法连接服务器，先检查什么？", "Why can’t I connect?", "troubleshooting", "connection"),
            ("怎样调整沙箱数量上限？", "How do I change the sandbox limit?", "operations", "quota"),
        ):
            if localized_doc(guide, chinese) in available:
                faq += f'<a href="{url(guide)}#{section}">{zh if chinese else en}</a>'
        label = "常见问题" if chinese else "Common questions"
        target = localized_doc("desktop" if latest else "interactive-installation", chinese)
        questions = f'<section class="questions"><h2>{label}</h2>{faq}</section>'
        remote = desktop_access(chinese, page, target)
    values = dict(start=start, download=download, install=install, connect=connect, manage=manage,
                  questions=questions, remote=remote, preview=preview, example_intro=intro,
                  sdk_examples=home_examples(page, chinese, blocks), expected_output=output)
    body = re.sub(r"{{(\w+)}}", lambda match: values[match[1]], template)
    return layout(page, "使用手册" if chinese else "User guide", body, chinese,
                  Path("index.html" if chinese else "zh/index.html"), routes, home=True)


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
    anchors = {routes[source]: set(re.findall(r'<a name="([^"]+)"', source.read_text(encoding="utf-8")))
               for source in sources}
    # Markdown headings for the SDK have identical slugs in both translations.
    for source in sources:
        if source.name.split(".")[0] in {"clients", "agent-workspaces"}:
            text = source.read_text(encoding="utf-8")
            anchors[routes[source]].update(word.lower() for word in re.findall(r"^## (CLI|TypeScript)$", text, re.M))
    sections = {lang: list(chapters(anchors, lang)) for lang in (True, False)}
    files = {routes[source]: document(source, routes[source], routes, sections[source.name.endswith(".zh-CN.md")],
                                      history, graphs) for source in sources}
    blocks = source_blocks(ROOT)
    for chinese in (False, True):
        page = Path("zh/index.html" if chinese else "index.html")
        files[page] = homepage(chinese, page, blocks, routes)
    for chinese, language in ((True, "zh"), (False, "en")):
        search_path, data = index_guides(files, chinese)
        (output / search_path).parent.mkdir(parents=True, exist_ok=True)
        (output / search_path).write_text(data, encoding="utf-8", newline="\n")
        for path, content in files.items():
            files[path] = content.replace(f"__GUIDE_SEARCH_{language}__", search_path.as_posix())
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
