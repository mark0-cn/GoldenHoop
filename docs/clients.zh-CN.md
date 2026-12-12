# 把应用接到已有的 GoldenHoop 服务

[English](clients.md)

Node.js 客户端、MCP 配置、浏览器操作、服务预览和快照分叉见 [Agent 工作区指南](agent-workspaces.zh-CN.md)。

请向服务管理员要三样东西：**API 地址**、**允许创建沙箱和执行命令的令牌**，以及**可以使用的 profile 名和工作负载镜像**。Docker 和 Linux x86-64 服务端都在执行任务的主机上；写客户端的电脑不必安装 Docker，也不必克隆 GoldenHoop。Windows、macOS 和 Linux（包括 ARM64）都可以通过 Rust 或 Python SDK 接入。如果还没有服务，先看[本地快速开始](quickstart.zh-CN.md#start-local-service)。

## 先查这个服务能用什么运行时

在客户端设置下面两个环境变量。填公开 API 的根地址，不要在末尾加 `/v1`，SDK 会补上路由。令牌留在客户端，不要写进沙箱的命令或文件。在 Bash 中运行：

```bash
read -rp 'GoldenHoop API URL: ' GOLDENHOOP_ENDPOINT
read -rsp 'API token: ' GOLDENHOOP_API_TOKEN; printf '\n'
export GOLDENHOOP_ENDPOINT GOLDENHOOP_API_TOKEN
```

PowerShell 用户可以这样设置：

```powershell
$env:GOLDENHOOP_ENDPOINT = Read-Host 'GoldenHoop API URL'
$secret = Read-Host 'API token' -AsSecureString
$env:GOLDENHOOP_API_TOKEN = [System.Net.NetworkCredential]::new('', $secret).Password
```

远程地址请用 HTTPS。如果 API 只监听服务器的回环地址，在另一个终端运行 `ssh -N -L 127.0.0.1:18080:127.0.0.1:18080 user@server`（把 `user@server` 换成你的 SSH 登录地址），保持连接，再将客户端地址设为 `http://127.0.0.1:18080`。两个 SDK 都只允许回环地址使用明文 HTTP，不接受 URL 内嵌的账号密码，也不会跟随重定向或自动使用环境代理。

如果已经安装 CLI，用 `goldenhoop profiles` 查看可用的运行时配置。也可以在 Bash 里发同一个只读请求：

```bash
printf 'Authorization: Bearer %s\n' "$GOLDENHOOP_API_TOKEN" |
  curl --silent --show-error --fail-with-body --noproxy '*' --header @- \
    "${GOLDENHOOP_ENDPOINT%/}/v1/profiles"
```

API 返回 profile 列表，说明地址能连上，令牌也有读取列表的权限。找到打算使用的 `id`，检查它的 **`availability` 是不是 `available`**。不可用时先看这行的 `reason`；服务不会自动切换到另一种隔离方式。`401` 要检查令牌，`403` 要检查令牌权限。能列出 profile，并不一定有权创建沙箱。

下面分别用 [Rust](#rust)、[Python](#python) 和 [CLI](#cli) 运行 `/bin/echo ready`；没有对应语言的 SDK 可以直接[用 HTTP](#http)。示例选用 `local-gvisor` 和执行主机已缓存的 `debian:bookworm-slim`。如果管理员提供了其他 profile 和镜像，请替换它们。[本地可信任务示例](quickstart.zh-CN.md)用的是 `local-runc-dev`。

## Rust

服务版本是 `v0.1.0-beta.3` 时，用 Rust 1.99 或更高版本安装[对应的 crate](https://crates.io/crates/goldenhoop-client/0.1.0-beta.3)。其他版本请按服务端发行说明选 SDK。

```bash
cargo new --bin sandbox-probe
cd sandbox-probe
cargo add 'goldenhoop-client@=0.1.0-beta.3'
cargo add tokio@1.54 --features macros,rt
```

把下面的代码存为 `src/main.rs`，运行 `cargo run --quiet`：

```rust
use std::{env, error::Error};

use goldenhoop_client::{Client, CommandSpec, CreateSandbox, ExecutionState};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let endpoint = env::var("GOLDENHOOP_ENDPOINT")?;
    let token = env::var("GOLDENHOOP_API_TOKEN")?;
    let client = Client::new(&endpoint, &token)?;
    let mut request = CreateSandbox::new("local-gvisor", "debian:bookworm-slim");
    request.ttl_seconds = 300;
    let mut lease = client.lease(&request).await?;
    let id = lease.id();
    let command = CommandSpec::new(["/bin/echo", "ready"]);
    let result = client.run(id, &command).await;
    lease.close()
        .await
        .map_err(|e| format!("cleanup unconfirmed for {id}: {e}"))?;

    let output = result?;
    if output.execution.state != ExecutionState::Succeeded || output.stdout != b"ready\n" {
        return Err(format!("command failed in {id}: {:?}", output.execution).into());
    }
    print!("{}", std::str::from_utf8(&output.stdout)?);
    Ok(())
}
```

正常会输出 `ready`。示例先把 `run` 的返回值存下来，等待 `lease.close().await` 确认回收，再检查命令结果。这样即使命令报错，也能等到沙箱清理完。直接丢弃 lease 只会在 Tokio 还在运行时尝试后台回收。如果还要验证读写文件，见 [Rust 快速开始](quickstart-rust.zh-CN.md#创建并使用沙箱)；完整方法签名见 [Rust API 参考](https://docs.rs/goldenhoop-client/0.1.0-beta.3/goldenhoop_client/)。

## Python

使用 Python 3.11 或更高版本，在虚拟环境里安装 [PyPI 上的 SDK](https://pypi.org/project/goldenhoop/0.1.0b3/)。服务版本 `0.1.0-beta.3` 在 PyPI 上的写法是 `0.1.0b3`。

```bash
python3 -m venv .venv
.venv/bin/python -m pip install 'goldenhoop==0.1.0b3'
```

在 Windows PowerShell 中：

```powershell
py -3 -m venv .venv
.\.venv\Scripts\python.exe -m pip install 'goldenhoop==0.1.0b3'
```

把下面的代码存为 `probe.py`。在设置了地址和令牌的终端运行 `.venv/bin/python probe.py`；Windows 用 `.\.venv\Scripts\python.exe probe.py`。

```python
import os

from goldenhoop import Client, Command, CreateSandbox

with Client(os.environ["GOLDENHOOP_ENDPOINT"], os.environ["GOLDENHOOP_API_TOKEN"]) as client:
    spec = CreateSandbox("local-gvisor", "debian:bookworm-slim", ttl_seconds=300)
    with client.lease(spec) as sandbox:
        result = client.run(sandbox.id, Command(["/bin/echo", "ready"]))
        if result.execution["state"] != "succeeded" or result.stdout != b"ready\n":
            raise RuntimeError(f"command failed in {sandbox.id}: {result.execution}")
    print(result.stdout.decode("ascii"), end="")
```

`result.execution` 是字典，标准输出和标准错误都是字节。这里要同时拿到命令成功的终态、读到 `ready\n`，并退出沙箱的 `with` 块，才会打印 `ready`。即使代码抛异常，退出内层 `with` 时仍会回收沙箱。如果收到 `CleanupError`，用它的 `sandbox_id` 查询回收状态。仅关闭 HTTP 客户端，不会删除手动创建的沙箱。

在 asyncio 应用里，用 `async with AsyncClient(...) as client` 打开客户端，`async with client.lease(spec) as sandbox` 管理沙箱，再 `await client.run(...)`。要传入文件并核对读回的数据，可接着看 [Python 快速开始](quickstart.zh-CN.md#3-创建并使用沙箱)。

## 打开工作区桌面

服务端和 SDK 都需要包含工作区桌面功能，管理员还要明确配置一个 `local-firecracker` 桌面。普通沙箱和已发布的 beta.2 SDK 没有这个入口。

用管理员给你的工作区 ID 读取当前沙箱和代数。SDK 会复核两者，再为这次打开操作申请一张一次性票据。API 密钥需要对**最初的沙箱和当前沙箱**同时持有 **Read** 和 **Execute** 权限。服务端已配置查看器时，可以把链接直接交给浏览器：

```python
import webbrowser

desktop = client.workspace_desktop(workspace_id)
link = client.desktop_viewer_link(desktop)
webbrowser.open_new_tab(link.url)
```

使用 Python 的 `AsyncClient` 时，在两次客户端调用前加 `await`。Rust 的调用方式如下：

```rust
let desktop = client.workspace_desktop(workspace_id).await?;
let link = client.desktop_viewer_link(&desktop).await?;
// 将 link.as_str() 交给应用打开浏览器。
```

链接保留客户端配置的 API 域名、端口和路径前缀。`#ticket=…` 中是短期有效的凭据，不要记录或分享链接。恢复工作区后要重新读取绑定并申请新链接。成功拿到票据只表示可以尝试连接，不能据此判断桌面已经显示。

### 启动桌面，再用代码操作窗口

先用运维配置的桌面镜像创建 `local-firecracker` 沙箱，等创建操作成功，再启动显示服务。给这次启动取一个固定的幂等键，响应丢失后可以用同一个键重试：

```python
service = client.start_desktop_service(sandbox_id, timeout_seconds=540, key="start-display")
```

这个命令会持续运行。等它的标准输出出现 `{"ready": true}` 后，再调用 `client.enroll_workspace_desktop(sandbox_id)` 登记第一代工作区。登记需要全局 **Write** 和 **Execute** 权限；worker 会核实镜像和实际运行的桌面。拿到了命令 ID 并不意味着桌面已经可以连接。

后续操作都以沙箱内的普通用户身份执行。每个操作使用独立的幂等键。截图是 1024×768 的 PNG；图片内容也会保留在该命令的标准输出中。

```python
from pathlib import Path

desktop = client.workspace_desktop(workspace_id)
client.desktop_launch(desktop, "mousepad", key="open-editor")
client.desktop_type(desktop, "notes for tomorrow", key="write-notes")
client.desktop_key(desktop, "Return", key="newline")
Path("workspace.png").write_bytes(client.desktop_screenshot(desktop, key="frame-1"))
# 坐标从左上角算起，按钮 1 表示单击左键。
client.desktop_click(desktop, 320, 240, 1, key="select-window")
```

Rust 的方法名相同，传入当前的 `&desktop`：

```rust
client.desktop_type(&desktop, "notes for tomorrow", "write-notes").await?;
let frame = client.desktop_screenshot(&desktop, "frame-1").await?;
std::fs::write("workspace.png", frame)?;
```

### 保存当前工作，下次从原处继续

保留**工作区 ID 和当前代号**，用 `workspace_desktop_state` 查询进度。看到 `hibernating` 时继续查询同一个工作区：快照元数据繁忙时，worker 会再次核对原来那份快照。等到 `hibernated` 再恢复，此时 GoldenHoop 已验证内存和磁盘快照，并确认原虚拟机已回收。休眠和恢复都不需要浏览器票据。

```python
state = client.hibernate_workspace(workspace_id, desktop["generation"])
# 下次连接时，确认 workspace_desktop_state(workspace_id)["phase"] 为 "hibernated"：
state = client.resume_workspace(workspace_id, desktop["generation"])
```

恢复会创建一个新的沙箱，因此需要全局 **Write** 权限。给状态轮询设定超时；遇到 `failed` 或 `unavailable` 应先检查状态。等下一代工作区变为 `active`，再读取新的桌面绑定和浏览器链接。不需要重新启动显示服务，恢复的虚拟机内已经有原来的进程。如果休眠或恢复请求的响应丢失，可以用**原代号**重试。

```rust
let state = client.workspace_desktop_state(workspace_id).await?;
let sleeping = client.hibernate_workspace(workspace_id, state.generation).await?;
// 等到状态为 Hibernated：
let waking = client.resume_workspace(workspace_id, sleeping.generation).await?;
```

如果决定不再恢复，等状态变为 `hibernated`，然后调用
`client.discard_workspace(workspace_id, generation)`。Rust 参数相同，调用时加
`.await?`。这会永久删除保存的内存和磁盘，不会重启虚拟机。Write 权限必须覆盖工作区和当前绑定的沙箱。
查询 `workspace_desktop_state`：`discarding` 表示仍在回收，只有 `discarded` 才能确认空间已释放。
响应丢失时可以用原代号重试。如果恢复已经开始，丢弃请求会被拒绝。这个操作只回收当前代的快照。
要删除更早的快照，请按各自的源沙箱查询，等对应的恢复目标已经回收，再删除。

## CLI

Linux x86-64 的[主机安装包](quickstart.zh-CN.md#download-release)里有 `bin/goldenhoop`。用 Compose 安装时，可以[直接调用 API 容器里的 CLI](quickstart.zh-CN.md#docker-compose)。开发时也可以在源码目录执行 `cargo build --locked -p goldenhoop-cli`。

确认当前终端能运行 `goldenhoop` 后，创建一个沙箱并记下 ID。下面的 Bash 示例使用 `jq` 读取 JSON：

```bash
id=$(goldenhoop create --profile local-gvisor --image debian:bookworm-slim --ttl 300 |
  jq -er '.sandbox.id')
goldenhoop exec "$id" -- /bin/echo ready
```

`--` 后面的参数原样传给程序。想在沙箱里执行管道或重定向，要显式调用 shell。`exec` 会输出命令的标准输出和标准错误，正常退出时保留命令退出码。要区分错误来源可用 `exec --json`：命令本身可能返回 `124`、`125` 或 `130`，CLI 也用这三个值分别表示超时、客户端或读取结果失败，以及取消。

`exec` 失败也要删除沙箱。正常结束时，最后一条命令显示 `"state": "terminated"` 和 `"cleanup": "complete"`：

```bash
goldenhoop delete "$id"
goldenhoop get "$id" | jq '{state, cleanup}'
```

如果没有确认回收，保留沙箱 ID，用 `goldenhoop get "$id"` 查看状态；已经拿到操作 ID 时，用 `goldenhoop operation "$operation_id"` 查那次删除。worker 需要继续运行才能完成清理。

## HTTP

[OpenAPI JSON](../spec/domain.openapi.json) 给出了核心路由和请求体；[HTTP 参考（英文）](control.md#rest-surface)还包含可选功能的路由。每次请求都要带 `Authorization: Bearer <token>`。使用其他语言时，一次执行分三步：

1. 带 `Idempotency-Key` 调用 `POST /v1/sandboxes`。`202` 表示请求已受理，请保存响应里的 **sandbox ID 和 operation ID**。轮询 `GET /v1/operations/{operation.id}`，等创建操作成功，再用 `GET /v1/sandboxes/{sandbox.id}` 确认沙箱为 `running`。
2. 用另一个键调用 `POST /v1/sandboxes/{sandbox.id}/commands`。返回的 execution ID 标识这次命令。读它的事件拿输出，看终态判断命令是否成功。建立连接或遇到流结束都不能代替退出结果。
3. 用删除操作自己的键调用 `DELETE /v1/sandboxes/{sandbox.id}`。等操作结束，再读一次沙箱记录。沙箱已进入终态且 `cleanup: complete` 时，才能确认工作区已回收。

<a name="outcomes-retries-and-observation"></a>

## 没有收到结果，还能重试吗？

回复丢了，不代表请求没到服务端。先看手上拿到了什么：

| 已知情况 | 下一步 |
| --- | --- |
| 发出了创建沙箱或运行命令的请求，还没有拿到资源 ID。 | 用原来的键重发**同一个请求**。便捷方法遇到 `UncertainRequest` 时会给出这个键。Rust 用 `lease_with_key` 或 `run_with_key`；Python 用 `client.create(spec, key)` 或 `client.run(sandbox_id, command, key=key)`。Python 直接调 `create` 返回沙箱和操作记录，后续等待与清理由调用方负责。 |
| 已有 execution ID，读输出时断线。 | 用 `GET /v1/executions/{id}` 或 `client.execution(id)` 查询原命令。要续读输出，从**已处理**的最后一个事件序号开始：Python 用 `client.events(id, after=sequence)`，Rust 用 `client.events(id, Some(sequence))`。不用重新执行。 |
| 应用已停止等待，希望远程命令也停下。 | 用 execution ID 调 `cancel`，再等待终态。客户端等待超时、取消观察任务或关闭事件流，都不会取消远程命令。 |
| `run` 返回了结果，业务却没有拿到预期输出。 | 先查 `state`、`exit_code`，再看标准错误。非零退出、超时和取消都可能正常返回一条终态记录。如果必须收齐全部输出，再检查 `output_truncated`。 |

如果应用重启后仍要找回任务，在**第一次提交之前**就保存一个新键和完整请求。同一个键换一份请求内容会冲突；同一份任务换一个新键，则可能执行两次。

如果 Python 客户端只打算读取前几个事件，也要关闭迭代器。同步代码用 `with contextlib.closing(client.events(id)) as events`，asyncio 用 `async with contextlib.aclosing(client.events(id)) as events`。这会释放读取事件的连接，命令仍在沙箱里运行。

<a name="python-code-contexts"></a>

## 怎样让两段 Python 代码共用一个变量？

普通 `run` 每次启动一个新进程。要让第二段代码访问第一段定义的变量，可以在同一个沙箱里创建 Python 代码上下文。先选支持 `code_contexts` 和 Python 的 profile，把客户端环境变量 `KERNEL_IMAGE` 设为管理员准备好的镜像名。镜像里必须有 Python 和 `ipykernel`，普通 Debian 基础镜像不够。profile 探测通过，验证的是管理员用于探测的镜像，不能说明任意工作负载镜像都有内核。

```python
import os
from uuid import uuid4

from goldenhoop import Client, CodeContextSpec, CodeRunSpec, CreateSandbox

with Client(os.environ["GOLDENHOOP_ENDPOINT"], os.environ["GOLDENHOOP_API_TOKEN"]) as client:
    spec = CreateSandbox("local-gvisor", os.environ["KERNEL_IMAGE"],
                         required_capabilities=["code_contexts"], ttl_seconds=300)
    with client.lease(spec) as sandbox:
        ctx = client.create_code_context(sandbox.id, CodeContextSpec(), str(uuid4()))["id"]
        try:
            client.wait_code_context_ready(ctx)
            first = client.run_code(ctx, CodeRunSpec("value = 40"))
            if first.run["state"] != "kernel_succeeded":
                raise RuntimeError(first.errors)
            second = client.run_code(ctx, CodeRunSpec("print(value + 2)"))
            if second.run["state"] != "kernel_succeeded" or second.stdout != "42\n":
                raise RuntimeError(f"{second.run}: {second.errors}")
            print(second.stdout, end="")
        finally:
            client.close_code_context(ctx, str(uuid4()))
            client.wait_code_context_closed(ctx)
```

第二次提交打印 `42`，说明第一次定义的变量 `value` 仍在。Python 代码抛异常后解释器可能仍可继续用；显式取消一次**代码运行**则会关闭整个上下文，变量和队列中的任务也会丢失。如果只是读结果失败，手里已经有 run ID，就先查这次运行。[语言镜像说明（英文）](code-languages.md)介绍如何准备镜像，[上下文执行与恢复（英文）](development/workloads.md#stateful-code-contexts)说明 worker 如何处理运行中断。

在终端用 `goldenhoop code-get <run-uuid>` 可以查到那一次运行。如果想继续读整个上下文的新输出，用 `goldenhoop context-events <context-uuid> --after <sequence>`。同一个流里可能有多次提交的输出，也可能有后台输出；要把一条结果归到某段代码，先核对 run ID。

<a name="retained-artifacts"></a>

## 沙箱删掉以后，还要下载结果文件

在关闭 lease **之前**，用 `capture_artifact` 保存工作区中的结果文件，记下 artifact ID。如果等待保存结果时断线，Python 的 `ArtifactError` 或 Rust 的 `Error::Artifact` 也会携带这个 ID。`artifact_bytes` 下载时会校验长度和 SHA-256。沙箱回收不会连带删除这些文件；用完请显式删除产物，再确认 `state: deleted` 和 `cleanup: complete`。见[保存、下载和删除产物](artifacts.zh-CN.md#public-contract-and-clients)。

<a name="interactive-rust-sessions"></a>

## 连续向同一个 shell 输入命令

如果下一条命令还要沿用 shell 上次切换到的工作目录，就在已有沙箱里打开 session。Rust 支持 `session_socket`；Rust 和 Python 也都能通过 REST 发送输入，再读执行事件。每次发送输入之前保存其序号。`applied` 回执只说明输入已送达，不能证明 shell 语句执行成功。关掉 WebSocket 不会结束 shell；要停止它，可以取消该 execution，或关闭整个沙箱的 lease。见[交互输入、PTY 和断线重连（英文）](sessions.md)。

<a name="isolated-child-sandboxes"></a>

## 另一个任务需要单独的工作区

如果两项工作不能共享工作区和资源限额，创建父沙箱时先预留 `child_budget`，再用 `isolated_lease` 分配子沙箱。子沙箱沿用父级的运行时，有效期不能超出父级；只有确认回收后，它占的配额才会释放。代码上下文则与所在沙箱共用文件系统。见[子沙箱的预算、能力限制和回收（英文）](isolated-sessions.md)。

<a name="actual-validation"></a>
<a name="compatibility"></a>

## SDK 升级前能依赖哪些检查？

发版检查会用上一个公开版本的 Rust 和 Python SDK 连接候选服务，依次认证、创建沙箱、执行命令、读写文件并确认回收。这覆盖了常见的接入流程。可选能力仍需查看目标 profile 的实际结果。维护客户端时，可以在[验证指南（英文）](development/verification.md)里找到完整的服务和客户端检查。
