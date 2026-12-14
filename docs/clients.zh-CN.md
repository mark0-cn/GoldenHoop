# 把应用接到已有的 GoldenHoop 服务

[English](clients.md)

在自己的电脑上就能连接服务。Windows、macOS 和 Linux 都可以，执行任务所需的 Docker 或虚拟机由服务器提供。只想在网页上试试，可以[打开控制台](getting-started.zh-CN.md#console)。

| 目标 | 从这里开始 |
| --- | --- |
| 在程序里运行命令 | [Python](#python) · [Rust](#rust) · [TypeScript](agent-workspaces.zh-CN.md#typescript) |
| 在脚本或其他语言中调用 | [命令行](#cli) · [HTTP](#http) · [API 查询](api-reference.zh-CN.md) |
| 给 AI 助手使用 | [配置 MCP](agent-workspaces.zh-CN.md#接入-mcp) |
| 操作云桌面、恢复断开的任务 | [桌面 SDK](#desktop-sdk) · [重试与结果查询](#outcomes-retries-and-observation) |

先向管理员拿到 **API 根地址、令牌、运行时名称和镜像**。这个令牌要能创建沙箱、运行命令、读写文件和删除沙箱。自己用向导装了单机 Docker 服务，可以在[安装主机直接读取这四项](quickstart.zh-CN.md#managed-service)。还缺服务时，先[安装服务](interactive-installation.zh-CN.md#start-installer)。

<a name="connect"></a>

## 先查这个服务能用什么运行时

在要运行程序的终端设置下面四个环境变量。比如控制台地址是 `http://127.0.0.1:18080/console/`，API 根地址就填 `http://127.0.0.1:18080`。SDK 会自动补上 `/v1`。只在客户端保存令牌。使用 Bash 时执行下面的命令。

```bash
read -rp 'GoldenHoop API URL: ' GOLDENHOOP_ENDPOINT
read -rsp 'API token: ' GOLDENHOOP_API_TOKEN; printf '\n'
read -rp 'Profile: ' GOLDENHOOP_PROFILE
read -rp 'Image: ' GOLDENHOOP_IMAGE
export GOLDENHOOP_ENDPOINT GOLDENHOOP_API_TOKEN GOLDENHOOP_PROFILE GOLDENHOOP_IMAGE
```

PowerShell 用户可以这样设置：

```powershell
$env:GOLDENHOOP_ENDPOINT = Read-Host 'GoldenHoop API URL'
$secret = Read-Host 'API token' -AsSecureString
$env:GOLDENHOOP_API_TOKEN = [System.Net.NetworkCredential]::new('', $secret).Password
$env:GOLDENHOOP_PROFILE = Read-Host 'Profile'
$env:GOLDENHOOP_IMAGE = Read-Host 'Image'
```

远程地址请用 HTTPS。如果 API 只监听服务器的回环地址，在另一个终端运行 `ssh -N -L 127.0.0.1:18080:127.0.0.1:18080 -o ExitOnForwardFailure=yes -o ServerAliveInterval=30 user@server`（把 `user@server` 换成你的 SSH 登录地址），保持连接，再将客户端地址设为 `http://127.0.0.1:18080`。Python 和 Rust SDK 只允许本机地址使用明文 HTTP。连接时请使用没有用户名和密码的最终地址。它们会拒绝重定向，也不会自动读取系统代理设置。

如果已经安装命令行工具（CLI），用 `goldenhoop profiles` 查看能用的运行环境。也可以在 Bash 里发同一个只读请求：

```bash
printf 'Authorization: Bearer %s\n' "$GOLDENHOOP_API_TOKEN" |
  curl --silent --show-error --fail-with-body --noproxy '*' --header @- \
    "${GOLDENHOOP_ENDPOINT%/}/v1/profiles"
```

看到列表说明服务地址和读取权限可用。在列表中找到需要的运行环境名称 `id`。如果 `availability` 是 `available`，就可以试着创建沙箱了。否则先看同一行的 `reason`。返回 `401` 时检查令牌，`403` 时检查权限。能查看列表的密钥也可能只有读取权限。

下面的 Python、Rust 和 CLI 示例都会运行 `/bin/echo ready`。请确认所选的镜像里有 `/bin/echo`。运行时名称就是 `GOLDENHOOP_PROFILE`，向导安装的普通沙箱通常填 `local-gvisor`。镜像填管理员给的名称或摘要。集群对进程数量等资源有额外要求时，请使用[集群专用示例](kubernetes-installation.zh-CN.md#verify-the-installation)。

## Rust

服务版本是 `v0.1.0-beta.5` 时，用 Rust 1.99 或更高版本安装[对应的 crate](https://crates.io/crates/goldenhoop-client/0.1.0-beta.5)。其他版本请按服务端发行说明选 SDK。

```bash
cargo new --bin sandbox-probe
cd sandbox-probe
cargo add 'goldenhoop-client@=0.1.0-beta.5'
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
    let profile = env::var("GOLDENHOOP_PROFILE")?;
    let image = env::var("GOLDENHOOP_IMAGE")?;
    let mut request = CreateSandbox::new(profile, image);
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

正常情况下，终端会显示 `ready`。示例先保存 `run` 的返回值，等 `lease.close().await` 释放沙箱后再检查执行结果。这样命令报错时仍能等到资源释放。直接丢弃 `lease` 时，后台清理还需要 Tokio 在运行。要继续验证文件读写，见 [Rust 快速开始](quickstart-rust.zh-CN.md#创建并使用沙箱)。查看方法签名请用 [Rust API 参考](https://docs.rs/goldenhoop-client/0.1.0-beta.5/goldenhoop_client/)。

## Python

使用 Python 3.11 或更高版本，在虚拟环境里安装 [PyPI 上的 SDK](https://pypi.org/project/goldenhoop/0.1.0b5/)。服务版本 `0.1.0-beta.5` 在 PyPI 上的写法是 `0.1.0b5`。

```bash
python3 -m venv .venv
.venv/bin/python -m pip install 'goldenhoop==0.1.0b5'
```

在 Windows PowerShell 中：

```powershell
py -3 -m venv .venv
.\.venv\Scripts\python.exe -m pip install 'goldenhoop==0.1.0b5'
```

把下面的代码存为 `probe.py`。在设置了以上四个变量的终端运行 `.venv/bin/python probe.py`；Windows 用 `.\.venv\Scripts\python.exe probe.py`。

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

终端显示 `ready`，说明命令已成功执行，输出符合预期，沙箱也已释放。`result.execution` 是包含执行状态的字典，标准输出和错误输出都是字节。退出内层 `with` 时，即使代码抛出异常，SDK 也会尝试清理沙箱。遇到 `CleanupError`，可以用异常中的 `sandbox_id` 查进度。自己调用 `create` 创建的沙箱需要单独删除。

在 asyncio 应用里，用 `async with AsyncClient(...) as client` 打开客户端，`async with client.lease(spec) as sandbox` 管理沙箱，再 `await client.run(...)`。要传入文件并核对读回的数据，可接着看 [Python 快速开始](quickstart.zh-CN.md#3-创建并使用沙箱)。

<a name="desktop-sdk"></a>

## 打开工作区桌面

只想用浏览器连接时，请看[桌面使用说明](desktop.zh-CN.md)。用代码控制桌面需要管理员准备好 `local-firecracker` 桌面，还要选择支持桌面的服务端和 SDK 版本。

用工作区 ID 查询当前沙箱。桌面每恢复一次，`generation` 就会增加，SDK 会核对这个编号，确保你连到当前桌面。密钥需要同时具备最初和当前沙箱的 **Read**、**Execute** 权限。服务已配置查看器后，可以把这次生成的链接直接交给浏览器打开。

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

链接沿用客户端配置的域名、端口和路径前缀。里面的 `#ticket=…` 是一次性凭据，请在 60 秒内打开。链接用过或桌面恢复后，用工作区 ID 再取一条新链接。

### 启动桌面，再用代码操作窗口

先用管理员准备的桌面镜像创建 `local-firecracker` 沙箱。等创建成功，再启动显示服务。给启动请求设置一个唯一的请求键（幂等键）。如果连接中断，用相同的键和参数重试。

```python
service = client.start_desktop_service(sandbox_id, timeout_seconds=540, key="start-display")
```

这是一个持续运行的命令。等标准输出出现 `{"ready": true}` 后，再调用 `client.enroll_workspace_desktop(sandbox_id)` 登记工作区。登记需要整个实例的 **Write** 和 **Execute** 权限。执行任务的后台服务（worker）还会检查镜像和桌面的实际状态。

以下操作以沙箱内的普通用户身份运行。每个操作使用自己的请求键。截图采用 PNG 格式，默认大小是 1024×768，图片内容也会保留在命令的标准输出里。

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

记下**工作区 ID 和当前的 `generation`**，用 `workspace_desktop_state` 查询进度。如果看到 `hibernating`，请继续等待。服务会核对正在保存的内存和磁盘快照。出现 `hibernated` 时，原来的虚拟机已经释放，可以恢复桌面了。

```python
state = client.hibernate_workspace(workspace_id, desktop["generation"])
# 下次连接时，确认 workspace_desktop_state(workspace_id)["phase"] 为 "hibernated"：
state = client.resume_workspace(workspace_id, desktop["generation"])
```

恢复时会创建新沙箱，需要整个实例的 **Write** 权限。定时读取状态，设置一个最长等待时间。状态变为 `active` 且 `generation` 增加后，重新查询当前沙箱并获取浏览器链接。原来运行的显示服务也会恢复。休眠或恢复时丢失响应，用提交时的 `generation` 重试。若出现 `failed` 或 `unavailable`，先[排查原因](troubleshooting.zh-CN.md#desktop)。

```rust
let state = client.workspace_desktop_state(workspace_id).await?;
let sleeping = client.hibernate_workspace(workspace_id, state.generation).await?;
// 等到状态为 Hibernated：
let waking = client.resume_workspace(workspace_id, sleeping.generation).await?;
```

如果决定不再恢复，等状态变为 `hibernated`，然后调用
`client.discard_workspace(workspace_id, generation)`。Rust 参数相同，调用时加
`.await?`。这会永久删除保存的内存和磁盘，不会重启虚拟机。Write 权限必须覆盖工作区和当前绑定的沙箱。
用 `workspace_desktop_state` 查进度。`discarding` 表示正在清理，`discarded` 表示空间已释放。
如果没有收到结果，用原来的 `generation` 重试。恢复一旦开始，就不能删除正在使用的快照。该操作只删除当前版本的快照。
要删除更早的快照，请按各自的源沙箱查询，等对应的恢复目标已经回收，再删除。

## CLI

Linux x86-64 的[主机安装包](quickstart.zh-CN.md#download-release)里有 `bin/goldenhoop`。用 Compose 安装时，可以[直接调用 API 容器里的 CLI](quickstart.zh-CN.md#docker-compose)。开发时也可以在源码目录执行 `cargo build --locked -p goldenhoop-cli`。

确认当前终端能运行 `goldenhoop` 后，创建一个沙箱并记下 ID。下面的 Bash 示例使用 `jq` 读取 JSON：

```bash
id=$(goldenhoop create --profile "$GOLDENHOOP_PROFILE" --image "$GOLDENHOOP_IMAGE" --ttl 300 |
  jq -er '.sandbox.id')
goldenhoop exec "$id" -- /bin/echo ready
```

`--` 后面的参数原样传给程序。想在沙箱里执行管道或重定向，要显式调用 shell。`exec` 会输出命令的标准输出和标准错误，正常退出时保留命令退出码。要区分错误来源可用 `exec --json`：命令本身可能返回 `124`、`125` 或 `130`，CLI 也用这三个值分别表示超时、客户端或读取结果失败，以及取消。

`exec` 失败也要删除沙箱。正常结束时，最后一条命令显示 `"state": "terminated"` 和 `"cleanup": "complete"`：

```bash
goldenhoop delete "$id"
goldenhoop get "$id" | jq '{state, cleanup}'
```

如果 `cleanup` 还没有变成 `complete`，保留沙箱 ID，用 `goldenhoop get "$id"` 查状态。有删除操作 ID 时，可以用 `goldenhoop operation "$operation_id"` 查进度。保持 worker 运行，让它继续清理。

## HTTP

[HTTP 接入步骤](control.zh-CN.md#rest-surface)说明了要保存哪些 ID。请求体和返回字段可以查 [OpenAPI 文件](../spec/domain.openapi.json)。操作沙箱的请求都要带 `Authorization: Bearer <token>`。

1. 带 `Idempotency-Key` 调用 `POST /v1/sandboxes`。`202` 表示请求已受理，请保存响应里的 **sandbox ID 和 operation ID**。轮询 `GET /v1/operations/{operation.id}`，等创建操作成功，再用 `GET /v1/sandboxes/{sandbox.id}` 确认沙箱为 `running`。
2. 换一个新的请求键，调用 `POST /v1/sandboxes/{sandbox.id}/commands`。返回的执行 ID 代表这一次命令。读取事件获得输出，再查看命令状态和退出码。网络断开时命令可能还在运行。
3. 为删除操作另选一个请求键，调用 `DELETE /v1/sandboxes/{sandbox.id}`。等操作完成，再查询沙箱。正常删除后应显示 `state: terminated` 和 `cleanup: complete`。

<a name="outcomes-retries-and-observation"></a>

## 没有收到结果，还能重试吗？

没有收到回复时，服务端可能已经开始执行了。先根据手里已有的编号判断下一步。

| 已知情况 | 下一步 |
| --- | --- |
| 发出了创建沙箱或运行命令的请求，还没有拿到资源 ID。 | 用原来的键重发**同一个请求**。便捷方法遇到 `UncertainRequest` 时会给出这个键。Rust 用 `lease_with_key` 或 `run_with_key`；Python 用 `client.create(spec, key)` 或 `client.run(sandbox_id, command, key=key)`。Python 直接调 `create` 返回沙箱和操作记录，后续等待与清理由调用方负责。 |
| 已有 execution ID，读输出时断线。 | 用 `GET /v1/executions/{id}` 或 `client.execution(id)` 查询原命令。要续读输出，从**已处理**的最后一个事件序号开始：Python 用 `client.events(id, after=sequence)`，Rust 用 `client.events(id, Some(sequence))`。不用重新执行。 |
| 本地等待超时，想让服务器上的命令也停下来。 | 用执行 ID 调用 `cancel`，等服务确认命令已结束。即使本地已经断开连接，远端命令仍可能在执行。 |
| `run` 返回了结果，但输出不符合预期。 | 先看 `state` 和 `exit_code`，再看错误输出。超时、取消或非零退出也会返回执行记录。如果输出不完整，再检查 `output_truncated`。 |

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

第二次提交打印 `42`，说明第一次定义的变量 `value` 仍在。Python 代码抛异常后解释器可能仍可继续用；显式取消一次**代码运行**则会关闭整个上下文，变量和队列中的任务也会丢失。如果只是读结果失败，手里已经有 run ID，就先查这次运行。[语言镜像说明](code-languages.zh-CN.md)介绍如何准备镜像，[上下文执行与恢复](development/workloads.zh-CN.md#stateful-code-contexts)说明 worker 如何处理运行中断。

在终端用 `goldenhoop code-get <run-uuid>` 可以查到那一次运行。如果想继续读整个上下文的新输出，用 `goldenhoop context-events <context-uuid> --after <sequence>`。同一个流里可能有多次提交的输出，也可能有后台输出；要把一条结果归到某段代码，先核对 run ID。

<a name="retained-artifacts"></a>

## 沙箱删掉以后，还要下载结果文件

在关闭 lease **之前**，用 `capture_artifact` 保存工作区中的结果文件，记下 artifact ID。如果等待保存结果时断线，Python 的 `ArtifactError` 或 Rust 的 `Error::Artifact` 也会携带这个 ID。`artifact_bytes` 下载时会校验长度和 SHA-256。沙箱回收不会连带删除这些文件；用完请显式删除产物，再确认 `state: deleted` 和 `cleanup: complete`。见[保存、下载和删除产物](artifacts.zh-CN.md#public-contract-and-clients)。

<a name="interactive-rust-sessions"></a>

## 连续向同一个 shell 输入命令

想连续运行多条命令并沿用同一个工作目录，可以打开终端会话。Rust 支持 `session_socket`。Rust 和 Python 也都可以通过 HTTP 发送输入、读取输出。每次输入前保存序号。`applied` 表示输入已经送达，命令是否成功还要看执行结果。只关闭 WebSocket 时，终端仍可以继续运行。要结束它，可以取消这次执行，或关闭沙箱的 `lease`。详见[交互输入、PTY 和断线重连](sessions.zh-CN.md)。

<a name="isolated-child-sandboxes"></a>

## 另一个任务需要单独的工作区

如果两项任务需要独立的工作区和资源上限，先在创建父沙箱时预留 `child_budget`，再用 `isolated_lease` 创建子沙箱。子沙箱使用和父沙箱相同的运行环境，结束时间最迟与父沙箱相同。资源释放后，可用配额才会恢复。只需要共用文件时，可以使用同一沙箱里的代码上下文。详见[子任务的资源分配](control.zh-CN.md#isolated-child-sandboxes)。

<a name="actual-validation"></a>
<a name="compatibility"></a>

## SDK 升级前能依赖哪些检查？

发布前会使用上一个公开版本的 Rust 和 Python SDK 连接新服务，依次检查登录、创建沙箱、执行命令、读写文件和释放资源。可选功能要以目标服务的 `goldenhoop profiles` 结果为准。详细检查步骤见[验证指南](development/verification.zh-CN.md)。
