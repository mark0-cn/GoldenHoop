# GoldenHoop 场景示例

[English](examples.md) · [第一次使用](getting-started.zh-CN.md)

| 想完成什么任务？ | 跟着哪个例子做？ |
| --- | --- |
| 在临时目录里运行命令，拿回文件 | [浏览器](getting-started.zh-CN.md#first-sandbox) · [Python](quickstart.zh-CN.md#3-创建并使用沙箱) · [Rust](quickstart-rust.zh-CN.md) · [TypeScript](agent-workspaces.zh-CN.md#typescript) · [命令行](clients.zh-CN.md#cli) |
| 让多段 Python 代码共享变量 | [打开 Python 代码上下文](clients.zh-CN.md#python-code-contexts) |
| 任务结束后还要下载评分结果 | [把结果保存到沙箱外](artifacts.zh-CN.md#public-contract-and-clients) |
| 从同一个环境开始做几组试验 | [创建快照](public-snapshot-api.zh-CN.md) · [复制成多个独立沙箱](agent-workspaces.zh-CN.md#fork) |
| 打开沙箱里运行的网站 | [预览网页服务](agent-workspaces.zh-CN.md#preview) |
| 让 AI 助手操作沙箱，再比较不同提示词 | [配置 MCP](agent-workspaces.zh-CN.md#接入-mcp) · [批量评测](agent-workspaces.zh-CN.md#批量评测) |
| 从另一台电脑继续编辑文档 | [用浏览器恢复桌面](desktop.zh-CN.md#resume) 或[用 Python 控制桌面](#desktop-code) |

<a name="network"></a>

## 让沙箱访问指定的网站

沙箱默认离线。只想从自己电脑打开沙箱里的应用时，用[服务预览](agent-workspaces.zh-CN.md#preview)。要让沙箱主动访问外部服务，再按下面的步骤设置。

1. 在服务端请管理员配置网络控制器和允许的目标范围。在客户端运行 `goldenhoop profiles`，确认选定的运行时提供 `network_policy` 能力。
2. 用 `GET /v1/sandboxes/{id}/network-policy` 读取当前规则和版本号 `revision`。和管理员确认目标域名或地址及端口。
3. 按[网络策略请求示例](network-policy.zh-CN.md#api-and-clients)向同一地址发送 `PUT`，填写当前版本号和新的访问规则。记录返回的操作 ID。等操作成功，再在沙箱里访问目标服务。

如果返回 `unsupported_capability`，请管理员确认网络控制器已启用，再使用支持该能力的新沙箱。云桌面有单独的[联网设置](agent-workspaces.zh-CN.md#桌面联网和浏览器)。

<a name="desktop-code"></a>

## 从云电脑继续任务

先按[客户端指南](clients.zh-CN.md#connect)配置桌面服务地址和令牌，安装支持 `Desktop` 的 Python SDK。在同一终端为本次创建设置唯一编号。若中途断线，保留原编号用来查询或重试。

```bash
export WORKSPACE_KEY=$(python -c "import uuid; print(uuid.uuid4())")
```

把下面的代码保存为 `desktop_demo.py`，运行 `python desktop_demo.py`。它会打开文本编辑器，输入两行文字，把截图保存到当前电脑，再主动休眠桌面。保存终端打印的工作区 ID。

```python
import os
from goldenhoop import Desktop

with Desktop.create(key=os.environ["WORKSPACE_KEY"], size="1280x720", idle_seconds=300) as desktop:
    print(desktop.workspace_id)
    desktop.launch("mousepad")
    desktop.type("first line\nsecond line")
    desktop.screenshot("editor.png", region=(0, 0, 600, 400))
    desktop.hibernate()
```

检查当前目录的 `editor.png`。下次连接时，用 `Desktop.connect(workspace_id, auto_resume=True)`，或在[云电脑列表](desktop.zh-CN.md#resume)里选择同一个工作区。Rust 对应的方法是 `Desktop::create_with_options` 和 `Desktop::connect_or_resume`。

这里设置了 5 分钟空闲休眠。脚本提前结束时，连接着查看器或运行前台任务会影响空闲计时。桌面本身仍有运行时限。测试结束后，先保存需要的文件，再从云电脑列表删除不再使用的休眠快照。
