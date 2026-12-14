# Agent 工作区

[English](agent-workspaces.md)

先在[客户端设置服务地址和令牌](clients.zh-CN.md)。想让助手直接操作沙箱，先[连接 MCP](#接入-mcp)。要写自己的应用，可以跳到 [TypeScript 示例](#typescript)。要给沙箱预装工具，在运行 Docker 的 Linux 服务器上[准备模板](#准备环境模板)。

请按服务版本选择 CLI 和 SDK。下文的“客户端”指运行应用的电脑，可以是 Windows。构建镜像和调整桌面联网权限要在服务器上操作。

<a name="scheduled-images"></a>

## Kubernetes 开发镜像

管理员需要准备 Linux amd64 的 OCI 归档。每个镜像须包含对应的开发工具，并将同版已验证的静态 Agent 放到 `/usr/local/bin/goldenhoop-agent`。批准前应核对完整镜像及其来源。普通 Docker 开发镜像归档不能直接替代该归档。

`environments.json` 使用 JSON 对象，把需要的名称（`python`、`nodejs`、`rust`、`browser`、`office`、`ai-coding`、`data-analysis`、`vscode`）映射为完整仓库名、`@sha256:` 和清单摘要组成的固定引用。归档内 `index.json` 中每个描述符的 `io.containerd.image.name` 都应与登记的固定引用一致，不得包含未登记镜像。向导核对 CRI 身份和镜像配置摘要。节点缺少已批准镜像时，该环境不能启动。

## 接入 MCP

在安装向导的 **管理中心 → 配置 Agent 工具** 里，可以生成配置、测试连接、给指定沙箱发放 24 小时有效的密钥，或查看当前用户的 MCP 客户端。首次安装时也可以走 **自定义安装 → Agent 工具**。

向导使用 Kubernetes 安装包里的 `bin/goldenhoop`。它是静态链接的，Ubuntu 22.04 也可以单独使用。从 beta.5 起，原生单机服务包需要 glibc 2.35 或更高版本。beta.4 需要 glibc 2.38。

在运行 AI 助手的电脑上安装与服务器版本一致的 `goldenhoop`。在设置了服务地址和令牌的终端执行以下命令，启动助手时也要让它能读取这两个环境变量。

```bash
goldenhoop mcp --config
goldenhoop mcp --check
goldenhoop mcp --clients
```

将第一条命令输出的配置导入助手。第二条命令应列出工具。每个客户端通过标准输入输出和一个 `goldenhoop mcp` 进程通信。第三条命令只列出本机当前用户登记的连接。用 sudo 启动向导时，看到的是 root 的连接。密钥只允许访问一个已有沙箱时，助手可以在该沙箱内执行获准的操作。要创建新沙箱，需要整个实例的相应权限。

先让助手调用 `profiles` 查看可用环境，再按需调用 `sandbox_create`、`sandbox_exec`、`file_write`、`file_read` 和 `sandbox_destroy`。每次新操作分配独立的 `key`，没有收到结果时，用相同的参数和请求键重试。桌面工具使用固定的 `workspace_id`。

## 准备环境模板

在运行 Docker 的 Linux 服务器上，选 **配置 Agent 工具 → 在线构建官方环境模板**，或执行下面的命令。前两条会列出模板、构建并检查 Python 环境。第三条把镜像导出到 `python.tar`，供另一台服务器离线导入。使用模板前，确认该服务器的 `local-gvisor` 可用，且镜像已在本地。

```bash
goldenhoop catalog list
goldenhoop catalog build python
goldenhoop catalog export python python.tar
```

可选模板有 `python`、`nodejs`、`rust`、`browser`、`office`、`ai-coding`、`data-analysis` 和 `vscode`。浏览器模板可在 Playwright 启动参数中指定 `executable_path="/usr/bin/chromium"`。可休眠的 `desktop` 由向导的 **可休眠桌面** 单独部署。

在离线主机上选 **配置 Agent 工具 → 导入离线模板归档**，用可信渠道取得导出时打印的归档 SHA-256 和完整镜像 ID。也可以运行 `goldenhoop catalog import python python.tar "$ARCHIVE_SHA256" "$IMAGE_ID"`。使用 `goldenhoop catalog build python --context ./custom` 从自有 Dockerfile 构建，会更新本机同名标签。需要固定内容时用构建输出的镜像 ID。

在控制台“镜像与模板”选择环境，或在应用中用 Python 的 `CreateSandbox.from_template("python")`、Rust 的 `goldenhoop_client::environment("python")?`、TypeScript 的 `environment("python")` 创建请求。

## 桌面联网和浏览器

桌面默认离线。在桌面服务器上打开 **配置 Agent 工具 → 调整桌面联网授权**，输入活动工作区 ID，选择完全离线、指定域名、指定内网服务或代理。每个目标填写一个精确的 `域名=IPv4:端口`，私网模式只接受 RFC 1918 地址。代理使用 CONNECT，HTTPS 代理还需要证书域名。授权会替换该工作区原有目标，恢复桌面后需要重新授权。

例如，先让桌面处于运行状态。在服务器上把 `WORKSPACE` 设为它的工作区 ID，把下方域名、地址和端口换成你获准访问的服务。

```bash
sudo goldenhoop-desktop network "$WORKSPACE" --allow "reports.internal=10.20.0.5:443" --private
```

后台服务（worker）每秒重新读取授权文件，日志中的 `desktop_egress` 记录目标和连接结果。Chromium、Firefox 使用虚机内的 SOCKS5 代理，其他应用需显式配置 `socks5h://127.0.0.1:1080`。宿主机按名称匹配后连接固定 IP 和端口。该授权允许 TCP 字节流，同 IP 的站点和 URL 路径需要由上游代理进一步约束。

在运行脚本的电脑上设置 `GOLDENHOOP_ENDPOINT`、`GOLDENHOOP_API_TOKEN` 和 `WORKSPACE`，使用相同的工作区 ID。把示例网址和页面元素换成你刚授权的站点。

```python
import os
from goldenhoop import Desktop

with Desktop.connect(os.environ["WORKSPACE"]) as desktop:
    browser = desktop.browser()
    browser.goto("https://reports.internal/")
    browser.fill("#query", "sales")
    browser.click("#search")
    print(browser.text("#result"))
    browser.screenshot("report.png")
```

看到查询结果并确认 `report.png` 已保存后，在服务器上运行下面的命令，关闭桌面联网。

```bash
sudo goldenhoop-desktop network "$WORKSPACE" --offline
```

Rust 的 `desktop.browser()` 和 TypeScript 的 `desktop.browser()` 提供相同的异步操作。选择器必须唯一。通过 `snapshot()` 获取页面摘要。CDP 只在虚机内通信。

<a name="预览回放和分叉"></a>
<a name="preview"></a>

## 在自己的电脑上预览沙箱里的网页

先在本机 Docker 沙箱里启动网页服务。打开控制台的 **更多 → 服务预览**，或在自己的电脑上运行 `goldenhoop preview "$SANDBOX"`。将 `SANDBOX` 设为对应的沙箱 ID，命令会列出沙箱用户正在监听的端口。

假设服务在 5173 端口运行，执行 `goldenhoop preview "$SANDBOX" --port 5173 --seconds 600`。在同一台电脑上，用 Edge 或 Chrome 打开命令返回的临时地址。预览支持 HTTP 和 WebSocket。按 Ctrl+C 可提前结束。沙箱终止、权限失效或链接到期时，预览也会结束。

要录下操作过程，请看[桌面录像和回放](desktop.zh-CN.md#replay)。控制台的「任务时间轴」显示审计记录，需要相应权限。

<a name="fork"></a>

## 从一份快照启动多组试验

把 `SNAPSHOT` 设为[已就绪的根磁盘快照](public-snapshot-api.zh-CN.md) ID，执行 `goldenhoop fork "$SNAPSHOT" --count 3 --key experiment-17`。这会启动三个独立沙箱，每个有效期 600 秒。为每组新试验换一个请求键。同一组中途断线时，沿用原来的键重试。

逐个检查返回的沙箱 ID 和错误信息。试验完成后，用 `goldenhoop delete ID` 逐个释放沙箱。Python、Rust 和 TypeScript 都可以用 `client.fork(snapshot, target, key)` 每次启动一个副本。要保留正在运行的进程，请改用[只能恢复一次的内存快照](public-snapshot-restoration.zh-CN.md)。

## TypeScript

在运行应用的电脑上准备 Node.js 22 或更高版本。使用[对应版本的 SDK 安装包](download.zh-CN.md#assets)。如果你用的是源码，在 `sdk/typescript` 目录依次运行 `npm ci`、`npm test` 和 `npm pack`。进入你的应用目录，用 `npm install /path/to/client.tgz` 安装，把路径换成实际文件名。

按[接入指南](clients.zh-CN.md)设置 `GOLDENHOOP_ENDPOINT`、`GOLDENHOOP_API_TOKEN`、`GOLDENHOOP_PROFILE` 和 `GOLDENHOOP_IMAGE`。选一个带 `/bin/cat` 的镜像。把下面的代码保存为 `hello.mjs`。这段 TypeScript 示例只用了标准 JavaScript 语法，可以直接运行 `node hello.mjs`。

```typescript
import { strict as assert } from "node:assert";
import { randomUUID } from "node:crypto";
import { Client } from "@goldenhoop/client";

const { GOLDENHOOP_ENDPOINT: endpoint, GOLDENHOOP_API_TOKEN: token,
  GOLDENHOOP_PROFILE: profile, GOLDENHOOP_IMAGE: image } = process.env;
assert.ok(endpoint && token && profile && image, "Check the four GoldenHoop variables");
const client = new Client(endpoint, token);
const box = await client.create({ profile, image, ttl_seconds: 300 }, randomUUID());
try {
  const message = Buffer.from("Hello from GoldenHoop\n");
  await client.writeFile(box.id, "hello.txt", message);
  const result = await client.run(box.id, { argv: ["/bin/cat", "/workspace/hello.txt"] });
  assert.equal(result.execution.state, "succeeded");
  assert.deepEqual(result.stdout, message);
  assert.deepEqual(await client.readFile(box.id, "hello.txt"), message);
  process.stdout.write(result.stdout);
} finally {
  const final = await client.terminate(box.id, randomUUID());
  assert.equal(final.state, "terminated");
  assert.equal(final.cleanup, "complete");
  console.log("Sandbox cleanup: complete");
}
```

正常情况下会依次看到 `Hello from GoldenHoop` 和 `Sandbox cleanup: complete`。如果执行中断，先根据保存的 ID 查找记录。

## 断线后继续观察命令

每次提交前保存请求键（幂等键）。没有收到结果时，用相同的参数和键重试。Python 的
`UncertainRequest.idempotency_key`、Rust 的 `Error::UncertainRequest(key)` 和
TypeScript 的 `UncertainRequest.idempotencyKey` 都能取回原键。

服务已受理命令后，保存执行 ID。连接中断时，SDK 会从最后确认的序号读取后续事件。
如果仍然失败，用异常中的执行 ID 重新读取完整输出。等待超时仅结束本次等待。
要停止服务器上的命令，请调用 `cancel`，再检查命令是否已经结束、`cleanup` 是否显示 `complete`。

| SDK | 恢复观察 | 等待超时 |
| --- | --- | --- |
| Python 同步或异步 | `client.observe(sandbox_id, execution_id, timeout=60)` | `WaitTimeout.identity` |
| Rust | `client.observe(sandbox_id, execution_id, Duration::from_secs(60), 4 * 1024 * 1024).await` | `Error::Timeout(id)` |
| TypeScript | `await client.observe(sandboxId, executionId, 60000)` | `WaitTimeout.identity` |

桌面的空闲时间和自动休眠设置见[休眠与恢复](desktop.zh-CN.md#resume)。更多调用方式见[接口索引](api-reference.zh-CN.md)。

## 批量评测

创建一个 `task.yaml`。每个模型、提示词和重复次数都会分配独立环境。

```yaml
name: total
task: 计算 6 × 7 并把纯数字写入 total.txt
template: python
timeout: 120
variants:
  - {model: baseline, prompt: 请检查结果}
  - {model: candidate, prompt: 直接计算}
verify:
  file_exists: total.txt
  expected_total: 42
```

```bash
goldenhoop eval task.yaml --agent ./adapter --repeat 2 --output results
```

`--agent` 可以重复指定，指向可信的客户端可执行文件。它从标准输入读取首行 JSON，包含任务、模型、提示词、ID 和工具清单。每次写一行工具请求并刷新，读取一行回复。例子中的参考解可发送 `{"name":"file_write","arguments":{"path":"total.txt","text":"42"}}`，收到成功回复后发送 `{"done":true}` 并以 0 退出。适配器自行连接模型。每次最多 512 次调用。

最终校验支持 `text_equals`、`sha256` 和 `expected_total`。对于 XLSX，验证首张表的缓存数值，可用 `cell: B12` 指定单元格，默认读取最后一个数值单元格。每次运行保存结果文件、轨迹与回收状态。用控制台“Agent 评测”打开 `results/report.json`，核对通过率、耗时、工具调用数和失败原因。

## 集群容量

多套独立服务之间可以用[多机网关](fleet.zh-CN.md)分配新任务。下面的操作在同一 Kubernetes 集群内进行。

```bash
goldenhoop capacity --context production --selector pool=agents
```

需要 kubectl、读取节点、跨命名空间列出 Pod 和读取 Metrics API 的权限。默认采样一次，按 1 CPU 和 1 GiB 估算空闲槽位，可用 `--cpu-millis` 和 `--memory-mib` 调整。逐项比较实测用量和 Pod 资源请求，按较大值扣减，计入初始化容器、常驻边车和 Pod 开销。封锁、未就绪、资源承压或带有禁止调度污点的节点计为零。

确认节点范围后，具备节点修改权限的管理员可定期写入调度偏好。

```bash
goldenhoop capacity --context production --selector pool=agents --apply \
  --watch-seconds 30 --reserve-cpu-millis 500 --reserve-memory-mib 512
```

以上命令每 30 秒刷新一次，每个节点预留 500 毫核和 512 MiB。刷新周期可选 15 至 90 秒。发布进程停止后，新建 Pod 和控制台会自动忽略超过两分钟的样本。已有 Pod 保留创建时的偏好。

还可添加以下选项。先去掉 `--apply` 查看估算，再决定是否写入节点标签。

- `--ephemeral-mib 512` 按每个任务需要 512 MiB 临时存储估算。会扣除已有 Pod 请求的空间，实际剩余磁盘容量还要结合节点监控检查。
- `--image-cache` 从节点报告的镜像中选取最多 32 个固定摘要。调度新 Pod 时优先选择缓存了所需镜像且有余量的节点。
- `--numa` 需要集群提供 NodeResourceTopology 和读取权限。用最近两分钟的同一 NUMA 区域内可用 CPU 与内存判断任务能否放在一起，缺少可信时间戳时跳过这项偏好。

这些偏好只影响候选顺序。节点范围、资源申请、隔离配置、镜像摘要和实际运行前检查仍由 Kubernetes 和运行环境执行。调度器继续执行原有的资源和放置约束，维护前仍应使用 cordon 封锁节点。

创建预热池时可选择五分钟预测，取最近一分钟领取数与五分钟每分钟均值向上取整后的较大值，受池上限约束。运行概览从最多 512 个成功操作样本统计创建与快照恢复耗时。
