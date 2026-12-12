# GoldenHoop 场景示例

[English](examples.md) · [文档](README.zh-CN.md)

| 想做什么 | 示例 |
| --- | --- |
| 给 Agent 一个临时工作目录 | 用 [Python SDK](quickstart.zh-CN.md#3-创建并使用沙箱) 或 [Rust SDK](quickstart-rust.zh-CN.md)读写文件、执行命令并确认回收。 |
| 从 Shell 脚本操作沙箱 | 用本机演示服务[试用命令行](quickstart.zh-CN.md#4-试用命令行可选)。 |
| 删除沙箱后保留一个文件 | [保存任务的分数](artifacts.zh-CN.md#public-contract-and-clients)，删掉源沙箱，再把结果下载到本机。 |
| 运行多段共享变量的 Python 代码 | [打开 Python 代码上下文](clients.zh-CN.md#python-code-contexts)。选择可用且已配置对应语言的 profile。 |
| 管理沙箱和云电脑 | 在服务地址后加 `/console/`，用实例令牌连接。远程访问使用 HTTPS 或 SSH 本地端口转发。 |

## 从云电脑继续任务

在启用了可休眠桌面的实例上，使用同版 SDK。先按[客户端指南](clients.zh-CN.md)设置地址和令牌。
为创建请求保留一个唯一的键，断线后可以用原键重试。下面的桌面在空闲五分钟后自动休眠。
查看器连接和前台任务会阻止空闲休眠。运行中的沙箱仍有原来的有效期限制。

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

再次连接时，调用 `Desktop.connect(workspace_id, auto_resume=True)`。Rust 客户端可用
`Desktop::create_with_options` 和 `Desktop::connect_or_resume`。恢复后旧连接票据失效。
控制台支持用工作区列表查找并恢复桌面。按需设置 `retention_seconds` 时，休眠达到保留期限后会永久删除快照。
默认保留快照。运行时的快照数量和空间上限仍然生效。

还没有服务时，先走一遍[快速开始](quickstart.zh-CN.md)。可选功能见[运行时能力表（英文）](runtime-capabilities.md)。
