"""Order the handbooks by user task. Each edition exposes its own available topics."""
from html import escape
from pathlib import Path
from urllib.parse import quote
import posixpath

# Each entry refers to a real article. Deep links below use language-independent
# anchors so changing languages can preserve a step.
SECTIONS = (
    ("Get started", "快速开始", (
        ("index", "Guide directory", "手册目录"),
        ("getting-started", "Your first sandbox", "创建第一个沙箱"),
        ("download", "Download and verify", "下载安装包"),
        ("choose-runtime", "Choose a setup", "我该选哪种安装方式？"),
    )),
    ("Install and deploy", "安装与部署", (
        ("interactive-installation", "Installation wizard", "使用安装向导"),
        ("interactive-installation#downloads", "Language and mirrors", "语言和下载源"),
        ("interactive-installation#requirements", "System requirements", "系统要求"),
        ("interactive-installation#single-host", "Install on one server", "单机安装"),
        ("interactive-installation#cluster", "Create a cluster", "新建 Kubernetes 集群"),
        ("interactive-installation#existing-cluster", "Use an existing cluster", "使用已有集群"),
        ("interactive-installation#join-node", "Add a node", "添加工作节点"),
        ("interactive-installation#both", "Host and cluster", "单机和集群同时安装"),
        ("interactive-installation#offline", "Install offline", "离线安装"),
        ("interactive-installation#custom", "Select components", "自选组件"),
        ("interactive-installation#batch", "Repeat a setup", "批量安装"),
        ("single-host-installation", "Manual host setup", "手动安装单机服务"),
        ("firecracker-installation", "Firecracker setup", "安装 Firecracker"),
        ("kubernetes-installation", "Kubernetes configuration", "配置 Kubernetes"),
        ("helm", "Helm deployment", "使用 Helm 部署"),
        ("fleet", "Multiple workers", "多台服务器分担任务"),
    )),
    ("Work with sandboxes", "使用沙箱", (
        ("examples", "Run commands and use files", "执行命令和读写文件"),
        ("code-languages", "Run code in different languages", "运行不同语言的代码"),
        ("artifacts", "Keep output files", "保存任务结果"),
        ("sessions", "Terminal sessions", "终端会话"),
        ("isolated-sessions", "Isolated child sandboxes", "创建独立的子沙箱"),
        ("network-policy", "Network access", "设置网络访问"),
        ("credentials", "Service credentials", "连接外部服务"),
        ("public-snapshot-api", "Create snapshots", "创建快照"),
        ("public-snapshot-restoration", "Restore snapshots", "恢复快照"),
        ("template-management", "Environment templates", "环境模板"),
        ("managed-volumes", "Persistent storage", "持久存储"),
        ("sandbox-pools", "Warm pools", "预热池"),
        ("sandbox-batches", "Batch jobs", "批量运行任务"),
    )),
    ("Remote desktop", "云桌面", (
        ("desktop", "Open a desktop", "打开可休眠桌面"),
        ("desktop#windows", "Connect from Windows", "从 Windows 连接"),
        ("desktop#controls", "Mouse and keyboard", "鼠标和键盘"),
        ("desktop#resume", "Hibernate and resume", "休眠和恢复"),
        ("desktop#replay", "Record and replay", "录制和回放"),
        ("interactive-installation#desktop-legacy", "Connect to a desktop", "连接可休眠桌面"),
    )),
    ("Connect applications", "接入 AI 助手与应用", (
        ("clients", "Connect to a service", "连接已有服务"),
        ("agent-workspaces", "MCP and agent tools", "MCP 与 AI 助手"),
        ("quickstart", "Python SDK", "Python SDK"),
        ("quickstart-rust", "Rust SDK", "Rust SDK"),
        ("agent-workspaces#typescript", "TypeScript SDK", "TypeScript SDK"),
        ("clients#cli", "Command line", "命令行工具"),
        ("api-reference", "HTTP API", "HTTP 接口"),
        ("control", "API behavior", "接口使用说明"),
    )),
    ("Manage a service", "管理与维护", (
        ("operations", "Service management", "管理服务"),
        ("operations#tokens", "Access tokens", "登录令牌与权限"),
        ("operations#quota", "Resource limits", "资源配额"),
        ("operations#monitoring", "Monitoring and alerts", "监控与告警"),
        ("operations#backup", "Backup and recovery", "备份与恢复"),
        ("operations#upgrade", "Upgrade and roll back", "升级与回退"),
        ("operations#remove", "Uninstall", "卸载服务"),
        ("single-host-upgrade", "Upgrade one host", "单机升级"),
        ("diagnostics", "Runtime diagnostics", "服务诊断"),
        ("runtime-capabilities", "Supported features", "查看支持的功能"),
    )),
    ("Troubleshooting", "常见问题", (
        ("troubleshooting", "Installation problems", "安装失败"),
        ("troubleshooting#connection", "Connection problems", "无法连接服务器"),
        ("troubleshooting#runtime", "Sandbox startup", "沙箱创建失败"),
        ("troubleshooting#desktop", "Desktop access", "桌面打开失败"),
        ("troubleshooting#cluster", "Cluster nodes", "集群节点异常"),
    )),
    ("Developers", "开发者文档", (
        ("design", "System architecture", "系统架构"),
        ("development/control-flow", "Requests and recovery", "请求与恢复"),
        ("development/runtime-internals", "Runtime drivers", "运行环境的实现"),
        ("development/network", "Network and credentials", "网络与凭据"),
        ("development/storage", "Storage and templates", "存储与模板"),
        ("performance", "Benchmarks", "性能测试"),
        ("development/index", "Contributing", "参与贡献"),
        ("development/writing", "Writing guides", "文档写作规范"),
        ("development/verification", "Verify a change", "查看与运行测试"),
        ("development/release", "Release a version", "发布版本"),
        ("progress", "Project status", "开发进度"),
        ("roadmap", "Roadmap", "开发计划"),
    )),
)


def localized_doc(stem, chinese):
    return Path(f"docs/{stem}{'.zh-CN' if chinese else ''}.html")


def relative(page, target):
    return posixpath.relpath(target.as_posix(), page.parent.as_posix())


def nav_link(page, target, label, fragment=""):
    current = ' aria-current="page"' if page == target and not fragment else ""
    href = relative(page, target) + ("#" + quote(fragment) if fragment else "")
    return f'<a href="{href}"{current}>{escape(label)}</a>'


def chapters(anchors, chinese):
    untranslated = []
    for en, zh, items in SECTIONS:
        topics = []
        for ref, english, label in items:
            stem, _, fragment = ref.partition("#")
            target = localized_doc(stem, chinese)
            if target not in anchors and chinese:
                target = localized_doc(stem, False)
                if target in anchors and not fragment:
                    untranslated.append((target, label, ""))
                continue
            if target in anchors and (not fragment or fragment in anchors[target]):
                topics.append((target, label if chinese else english, fragment))
        if topics:
            yield zh if chinese else en, topics
    if untranslated:
        yield "更多参考（英文）", untranslated


def navigation(page, chinese, contents):
    label = "手册导航" if chinese else "Browse the guides"
    sections, order = [], []
    for index, (name, items) in enumerate(contents):
        opened = (index == 0 or any(target == page for target, _, _ in items))
        links = "".join(f"<li>{nav_link(page, *item)}</li>" for item in items)
        sections.append(f'<details class="topic"{" open" if opened else ""}>'
                        f'<summary>{name}</summary><ul>{links}</ul></details>')
        order.extend((target, title) for target, title, fragment in items
                     if not fragment and (not chinese or target.name.endswith(".zh-CN.html")))
    aside = (f'<aside class="doc-sidebar"><details class="doc-menu" open><summary>{label}</summary>'
             f'<nav aria-label="{label}">{"".join(sections)}</nav></details></aside>')
    locations = [target for target, _ in order]
    previous, following = ("上一步", "下一步") if chinese else ("Previous", "Next")
    if page not in locations:
        order = [(localized_doc("index", chinese), "手册目录" if chinese else "Guide directory"),
                 (page, ""), (localized_doc("development/index", chinese), "开发者文档" if chinese else "Developers")]
        if order[-1][0] not in locations:
            order.pop()
        position = 1
    else:
        position = locations.index(page)
    pager = []
    for i, heading in ((position - 1, previous), (position + 1, following)):
        if 0 <= i < len(order):
            target, title = order[i]
            pager.append(f'<a href="{relative(page, target)}"><small>{heading}</small>{escape(title)}</a>')
    help_page = localized_doc("troubleshooting", chinese)
    help_link = ""
    if help_page in locations and help_page != page:
        help_link = nav_link(page, help_page, "遇到问题？查看排查步骤" if chinese else "Troubleshoot a problem")
    return aside, '<nav class="pager">' + "".join(pager) + "</nav>" + help_link
