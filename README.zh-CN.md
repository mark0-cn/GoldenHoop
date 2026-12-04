# GoldenHoop

[English](README.md) · [中文文档目录](docs/README.zh-CN.md)

**在自己的基础设施上，为 AI Agent 提供独立的 Linux 工作环境。**

GoldenHoop 是用 Rust 编写的沙箱服务。Agent 可以通过 HTTP API、命令行或 Python、Rust SDK
执行命令和读写文件。

[中文文档站](https://mark0-cn.github.io/GoldenHoop/zh/) · [快速开始](docs/quickstart.zh-CN.md) · [接入已有服务](docs/clients.zh-CN.md) · [示例](docs/examples.zh-CN.md) · [Kubernetes 安装](docs/kubernetes-installation.zh-CN.md) · [发布版本](https://github.com/mark0-cn/GoldenHoop/releases)

## 安装 GoldenHoop

服务镜像面向 Linux x86-64。Windows、macOS、Linux ARM64 可以用 Python 或 Rust SDK 连接，只需服务地址和令牌，客户端不必安装 Docker。下表的 SDK 版本对应已发布的 Beta；接入更新版时使用该版发布说明里的版本号。

| 你已经有 | 推荐方式 |
| --- | --- |
| 装有 Docker 的 Linux x86-64 主机 | 首选 [Docker Compose 启动](docs/quickstart.zh-CN.md#docker-compose)。选择带 `goldenhoop-compose.yaml` 附件的 Release；`server-v…` 镜像已装好 API、worker 和 CLI。**v0.1.0-beta.1** 只发布了沙箱 agent 镜像，请用该版的[原生主机包](docs/quickstart.zh-CN.md#download-release)。 |
| 服务地址、令牌和 Python 项目 | 在虚拟环境运行 `python -m pip install "goldenhoop==0.1.0b1"`（[PyPI](https://pypi.org/project/goldenhoop/0.1.0b1/)），然后运行 [Python 示例](docs/quickstart.zh-CN.md#2-安装-python-sdk)。 |
| 服务地址、令牌和 Rust 项目 | 运行 `cargo add goldenhoop-client@=0.1.0-beta.1`（[crates.io](https://crates.io/crates/goldenhoop-client/0.1.0-beta.1)），完整依赖和示例见 [Cargo 快速开始](docs/quickstart-rust.zh-CN.md#创建-cargo-项目)。 |

## 功能

| 功能 | 能做什么 |
| --- | --- |
| [命令和文件](docs/quickstart.zh-CN.md#3-创建并使用沙箱) | 给 Agent 分配工作目录，设置资源上限和有效期。 |
| [网络控制（英文）](docs/network-policy.md) | 默认关闭网络；在支持的 profile 上按需配置访问。 |
| [运行时选型](docs/choose-runtime.zh-CN.md) | 在单机或 Kubernetes 上部署，按主机条件选择隔离运行时。 |
| [保留执行结果](docs/artifacts.zh-CN.md) | 把任务写出的文件保存为产物，删掉沙箱后仍可下载。 |

<a name="跑第一条命令"></a>

## 快速开始

本机试用时，先[启动服务](docs/quickstart.zh-CN.md#start-local-service)，再在同一个 Bash 终端运行以下任一示例。
示例使用的 `local-runc-dev` 仅用于可信任务。已有服务地址和令牌可以直接[接入服务](docs/clients.zh-CN.md)。

### Python

先[安装 Python SDK](docs/quickstart.zh-CN.md#2-安装-python-sdk)。将下方代码保存为
`$demo/quickstart.py`：

<!-- snippet:include python-example -->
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
<!-- /snippet -->

运行 Python 示例：

<!-- snippet:include python-run -->
```bash
"$demo/venv/bin/python" "$demo/quickstart.py"
```
<!-- /snippet -->

### Rust

按[指南创建 Cargo 项目](docs/quickstart-rust.zh-CN.md#创建-cargo-项目)，使用 crates.io 上的 Rust SDK。
将下方代码保存为 `$demo/rust-quickstart/src/main.rs`：

<!-- snippet:include rust-example -->
```rust
use std::{env, error::Error};

use goldenhoop_client::{
    CleanupState, Client, CommandSpec, CreateSandbox, ExecutionState, SandboxState,
};

const MESSAGE: &[u8] = b"Hello from GoldenHoop\n";

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let endpoint = env::var("GOLDENHOOP_ENDPOINT")?;
    let token = env::var("GOLDENHOOP_API_TOKEN")?;
    let client = Client::new(&endpoint, &token)?;

    let mut request = CreateSandbox::new("local-runc-dev", "debian:bookworm-slim");
    request.ttl_seconds = 300;
    let mut lease = client.lease(&request).await?;
    let sandbox_id = lease.id();

    let work: Result<(), Box<dyn Error>> = async {
        client.write_file(sandbox_id, "hello.txt", MESSAGE).await?;
        let command = CommandSpec::new(["/bin/cat", "/workspace/hello.txt"]);
        let output = client.run(sandbox_id, &command).await?;
        if output.execution.state != ExecutionState::Succeeded || output.stdout != MESSAGE {
            return Err("The sandbox command did not return the expected output".into());
        }
        if client.read_file(sandbox_id, "hello.txt", 1024).await? != MESSAGE {
            return Err("The sandbox file did not match".into());
        }
        print!("{}", std::str::from_utf8(&output.stdout)?);
        Ok(())
    }
    .await;

    if let Err(error) = lease.close().await {
        return Err(format!("Cleanup was not confirmed for sandbox {sandbox_id}: {error}").into());
    }
    work?;

    let record = client.sandbox(sandbox_id).await?;
    if record.state != SandboxState::Terminated || record.cleanup != CleanupState::Complete {
        return Err(format!(
            "Sandbox {sandbox_id}: expected terminated/complete, got {:?}/{:?}",
            record.state, record.cleanup
        )
        .into());
    }
    println!("Sandbox cleanup: complete");
    Ok(())
}
```
<!-- /snippet -->

运行 Rust 示例：

<!-- snippet:include rust-run -->
```bash
cargo run --quiet --manifest-path "$demo/rust-quickstart/Cargo.toml"
```
<!-- /snippet -->

两个示例的预期输出相同：

<!-- snippet:include expected-output -->
```text
Hello from GoldenHoop
Sandbox cleanup: complete
```
<!-- /snippet -->

完成后按[结束演示](docs/quickstart.zh-CN.md#结束演示)关闭本机服务并清理演示文件。

## 示例

[查看场景示例](docs/examples.zh-CN.md)，了解如何运行一次任务、在删除沙箱后保留输出，或使用能保留状态的 Python 上下文。

<a name="接入已有服务"></a>

## SDK 和命令行

按[接入步骤](docs/clients.zh-CN.md)配置服务地址和 API 令牌。
按你使用的接口阅读：[Python SDK](docs/clients.zh-CN.md#python)、[Rust SDK](docs/clients.zh-CN.md#rust)、
[命令行](docs/clients.zh-CN.md#cli)和 [HTTP API（英文）](docs/control.md#rest-surface)。

## 部署 GoldenHoop

[按环境和隔离需求选择运行时](docs/choose-runtime.zh-CN.md)。选型页会带你前往对应的安装指南：
单机 Docker 配合 gVisor、KVM 主机上的 Firecracker，或 Kubernetes 集群。

Release 提供可直接安装的 Linux x86-64 主机包。`main` 上的 NVIDIA 接入尚未通过实机验收。

## 参与贡献

可以先读[系统架构](docs/design.zh-CN.md)，了解一次沙箱请求会经过哪些组件，以及对应的 Rust 源码在哪里。
开发验证见[贡献指南（英文）](CONTRIBUTING.md)，漏洞请按[安全政策（英文）](SECURITY.md)私下报告。
GoldenHoop 使用 Rust 开发，以 [Apache-2.0](LICENSE) 协议开源，提供独立的 API 和 SDK。
