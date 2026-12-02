# GoldenHoop

[English](README.md)

**在自己的基础设施上，为 AI Agent 提供独立的 Linux 工作环境。**

GoldenHoop 是用 Rust 编写的沙箱服务。Agent 可以通过 HTTP API、命令行或 Python、Rust SDK
执行命令和读写文件。

[快速开始](docs/quickstart.zh-CN.md) · [SDK](docs/clients.md) · [示例](docs/examples.zh-CN.md) · [Kubernetes](docs/kubernetes-installation.md) · [文档](docs/README.md) · [发布版本](https://github.com/mark0-cn/GoldenHoop/releases)

## 功能

| 功能 | 能做什么 |
| --- | --- |
| [命令和文件](docs/clients.md) | 给 Agent 分配工作目录，设置资源上限和有效期。 |
| [网络控制](docs/network-policy.md) | 默认关闭网络；在支持的 profile 上按需配置访问。 |
| [运行时配置](docs/runtime-capabilities.md) | 在单机或 Kubernetes 上部署，按主机条件选择隔离运行时。 |
| [保留执行结果](docs/artifacts.md) | 配置制品存储后，删除沙箱也能保留所需文件。 |

<a name="跑第一条命令"></a>

## 快速开始

可选 [Python 示例](docs/quickstart.zh-CN.md)或 [Rust 示例](docs/quickstart-rust.zh-CN.md)，两者共用同一套本机服务。

要运行下面的 Python 示例，先按[快速开始](docs/quickstart.zh-CN.md)启动本机服务并安装同版 SDK。把代码保存为演示目录中的
`quickstart.py`，在原终端执行 `"$demo/venv/bin/python" "$demo/quickstart.py"`。
Docker 开发模式用于运行本机的可信任务。

```python
import os

from goldenhoop import Client, Command, CreateSandbox

with Client(
    os.environ["GOLDENHOOP_ENDPOINT"],
    os.environ["GOLDENHOOP_API_TOKEN"],
) as client:
    spec = CreateSandbox("local-runc-dev", "debian:bookworm-slim", ttl_seconds=300)
    with client.lease(spec) as sandbox:
        sandbox_id = sandbox.id
        message = b"Hello from GoldenHoop\n"
        client.write_file(sandbox_id, "hello.txt", message)

        result = client.run(sandbox_id, Command(["/bin/cat", "/workspace/hello.txt"]))
        if result.execution["state"] != "succeeded" or result.stdout != message:
            raise RuntimeError("The sandbox command did not return the expected output")
        if client.read_file(sandbox_id, "hello.txt") != message:
            raise RuntimeError("The sandbox file did not match")
        print(result.stdout.decode(), end="")

    record = client.sandbox(sandbox_id)
    if record["state"] != "terminated" or record["cleanup"] != "complete":
        raise RuntimeError(f"Cleanup has not completed for sandbox {sandbox_id}")
    print("Sandbox cleanup: complete")
```

示例会输出 `Hello from GoldenHoop` 和 `Sandbox cleanup: complete`。

## 示例

[查看场景示例](docs/examples.zh-CN.md)，了解如何运行一次任务、在删除沙箱后保留输出，或使用能保留状态的 Python 上下文。

<a name="接入已有服务"></a>

## SDK 和命令行

GoldenHoop 提供 [Python SDK](docs/clients.md#python)、[Rust SDK](docs/clients.md#rust)、
[命令行](docs/clients.md#cli)和 [HTTP API](docs/control.md#rest-surface)。
接入已有服务时，使用该服务的地址和你的 API 令牌。

## 部署 GoldenHoop

[按环境和隔离需求选择运行时](docs/choose-runtime.zh-CN.md)。选型页会带你前往对应的安装指南：
单机 Docker 配合 gVisor、KVM 主机上的 Firecracker，或 Kubernetes 集群。

已发布的 [Alpha 版](https://github.com/mark0-cn/GoldenHoop/releases/tag/v0.1.0-alpha.1)
面向 Linux x86-64 执行主机，不提供 GPU 支持。`main` 上的 NVIDIA 接入尚未通过实机验收。

## 参与贡献

开发验证见[贡献指南](CONTRIBUTING.md)，漏洞请按[安全政策](SECURITY.md)私下报告。
GoldenHoop 使用 Rust 开发，以 [Apache-2.0](LICENSE) 协议开源，提供独立的 API 和 SDK。
