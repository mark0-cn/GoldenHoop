# GoldenHoop

[English](README.md) · [中文手册](https://mark0-cn.github.io/GoldenHoop/zh/) · [下载](docs/download.zh-CN.md)

**在自己的服务器上，给每个 AI Agent 一个独立的 Linux 工作区。** 短任务可以在沙箱中执行命令、读写文件，完成后回收环境。需要跨天继续的任务，可以用浏览器打开桌面，休眠后再恢复原来的程序。

| 你想做什么 | 从这里开始 |
| --- | --- |
| 部署服务 | [在 Linux 上首次安装](docs/getting-started.zh-CN.md)，或[部署可休眠桌面和集群](docs/interactive-installation.zh-CN.md#start-installer)。 |
| 接入已有服务 | 拿到 API 地址和令牌后，在 Windows、macOS 或 Linux 上[配置客户端](docs/clients.zh-CN.md)。 |
| 管理已有实例 | [检查服务、管理容量和恢复数据](docs/operations.zh-CN.md)。 |

![GoldenHoop 控制台中的沙箱活动和资源使用情况](docs/site/console-overview.png)

首次安装时，选 **1** 运行单机沙箱、**2** 使用可休眠桌面，或选 **3** 新建 K3s 或接入已有集群。还在用 v0.1.0-beta.3 的用户，请按[旧版向导](https://mark0-cn.github.io/GoldenHoop/versions/v0.1.0-beta.3/docs/interactive-installation.zh-CN.html)操作。 <!-- historical-release -->

## 在 Linux x86-64 上安装

进入空目录，把整段命令粘贴到 Bash。脚本通过同版校验后会打开向导。

<!-- snippet:include install-release -->
```bash
release_tag=v0.1.0-beta.5
(
  set -euo pipefail
  base="https://github.com/mark0-cn/GoldenHoop/releases/download/$release_tag"
  sums=$(mktemp)
  trap 'rm -f -- "$sums"' EXIT
  fetch=(-q -fsSL --proto '=https' --proto-redir '=https' --http1.1
         --connect-timeout 12 --speed-limit 1 --speed-time 45 --retry 5 --retry-all-errors)
  curl "${fetch[@]}" "$base/goldenhoop-install.sh" -o goldenhoop-install.sh
  curl "${fetch[@]}" "$base/SHA256SUMS" -o "$sums"
  awk '$2 == "goldenhoop-install.sh" {print; n++} END {exit n != 1}' "$sums" |
    sha256sum --strict -c -
  sudo bash goldenhoop-install.sh
)
```
<!-- /snippet -->

要运行下方示例，请在交互终端选择 **1 单机沙箱**，按提示检查 Docker、Compose 和 gVisor。装好后[读取连接信息](docs/quickstart.zh-CN.md#managed-service)。[离线安装](docs/download.zh-CN.md#offline) · [控制台入门](docs/getting-started.zh-CN.md#first-sandbox)

<a name="跑第一条命令"></a>
<a name="接入已有服务"></a>

## 运行第一条命令

先[配置连接并安装 Python SDK](docs/clients.zh-CN.md#python)。下面的示例会创建一个沙箱，执行命令并回收沙箱，成功后打印 `ready`。

<!-- snippet:include python-probe -->
```python
import os
from goldenhoop import Client, Command, CreateSandbox

with Client(os.environ["GOLDENHOOP_ENDPOINT"], os.environ["GOLDENHOOP_API_TOKEN"]) as client:
    spec = CreateSandbox(os.environ["GOLDENHOOP_PROFILE"], os.environ["GOLDENHOOP_IMAGE"], ttl_seconds=300)
    with client.lease(spec) as sandbox:
        result = client.run(sandbox.id, Command(["/bin/echo", "ready"]))
        if result.execution["state"] != "succeeded" or result.stdout != b"ready\n":
            raise RuntimeError(f"command failed in {sandbox.id}: {result.execution}")
    print(result.stdout.decode("ascii"), end="")
```
<!-- /snippet -->

[Rust 示例](docs/quickstart-rust.zh-CN.md) · [命令行](docs/clients.zh-CN.md#cli) · [Agent 工作区](docs/agent-workspaces.zh-CN.md) · [HTTP API](docs/api-reference.zh-CN.md)

## 参与贡献

[系统架构](docs/design.zh-CN.md) · [开发验证](CONTRIBUTING.md) · [报告安全问题](SECURITY.md) · [Apache-2.0 许可证](LICENSE)
