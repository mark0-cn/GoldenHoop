# Agent 工作区

[English](agent-workspaces.md)

以下入口要求服务、CLI、Agent 和 SDK 都来自包含这些功能的同一版本。先按[接入指南](clients.zh-CN.md)配置 `GOLDENHOOP_ENDPOINT` 和 `GOLDENHOOP_API_TOKEN`。本机 Docker 指执行主机，Windows 可以作为客户端。

## 接入 MCP

安装向导第 12 项使用 Kubernetes 归档中静态链接的 `bin/goldenhoop`。在 Ubuntu 22.04 上单独安装 CLI 时也请取这个文件。单机原生服务包要求 glibc 2.38 及以上。

在客户端安装同版 `goldenhoop`，让 MCP 客户端进程继承令牌。运行以下命令，第一条输出可导入的配置，第二条访问当前 API 并列出工具。

```bash
goldenhoop mcp --config
goldenhoop mcp --check
goldenhoop mcp --clients
```

`goldenhoop mcp` 使用标准输入输出。每个客户端启动一个进程。客户端列表只显示当前操作系统用户在本机登记的连接。安装向导 **12 → 1 至 4** 也提供这些入口和限时密钥。通过 sudo 运行时，列表属于 root。限定到已有沙箱的密钥适合文件与执行工具。创建新沙箱需要覆盖整个实例的相应权限。

先调用 `profiles`，再按需调用 `sandbox_create`、`sandbox_exec`、`file_write`、`file_read` 和 `sandbox_destroy`。每次新操作分配独立的 `key`，请求结果不明时用相同参数和原键重试。桌面工具使用固定的 `workspace_id`。

## 准备环境模板

在 Linux Docker 执行主机运行向导 **12 → 5**，或执行以下命令。模板使用 `local-gvisor`，镜像必须已在目标 Docker 引擎中。构建会运行模板自检。

```bash
goldenhoop catalog list
goldenhoop catalog build python
goldenhoop catalog export python python.tar
```

可选模板有 `python`、`nodejs`、`rust`、`browser`、`office`、`ai-coding`、`data-analysis` 和 `vscode`。浏览器模板可在 Playwright 启动参数中指定 `executable_path="/usr/bin/chromium"`。可休眠的 `desktop` 由安装向导 **1** 单独部署。

在离线主机选择 **12 → 6**，用可信渠道取得导出时打印的归档 SHA-256 和完整镜像 ID。也可以运行 `goldenhoop catalog import python python.tar "$ARCHIVE_SHA256" "$IMAGE_ID"`。使用 `goldenhoop catalog build python --context ./custom` 从自有 Dockerfile 构建，会更新本机同名标签。需要固定内容时用构建输出的镜像 ID。

在控制台“镜像与模板”选择环境，或在应用中用 Python 的 `CreateSandbox.from_template("python")`、Rust 的 `goldenhoop_client::environment("python")?`、TypeScript 的 `environment("python")` 创建请求。

## 桌面联网和浏览器

桌面默认离线。在本机向导 **12 → 7** 输入活动工作区 ID，选择完全离线、指定域名、指定内网服务或代理。每个目标填写一个精确的 `域名=IPv4:端口`，私网模式只接受 RFC 1918 地址。代理使用 CONNECT，HTTPS 代理还需要证书域名。授权会替换该工作区原有目标，恢复桌面后需要重新授权。

```bash
sudo goldenhoop-desktop network "$WORKSPACE" --allow "reports.internal=10.20.0.5:443" --private
sudo goldenhoop-desktop network "$WORKSPACE" --offline
```

上面第二条撤销授权。Worker 每秒重新读取授权文件，日志中的 `desktop_egress` 记录目标和连接结果。Chromium、Firefox 使用虚机内的 SOCKS5 代理，其他应用需显式配置 `socks5h://127.0.0.1:1080`。宿主机按名称匹配后连接固定 IP 和端口。该授权允许 TCP 字节流，同 IP 的站点和 URL 路径需要由上游代理进一步约束。

```python
from goldenhoop import Desktop

with Desktop.connect(workspace_id, auto_resume=True) as desktop:
    browser = desktop.browser()
    browser.goto("https://reports.internal/")
    browser.fill("#query", "sales")
    browser.click("#search")
    print(browser.text("#result"))
    browser.screenshot("report.png")
```

例子假设目标已为当前代次授权且网页具有对应元素。Rust 的 `desktop.browser()` 和 TypeScript 的 `desktop.browser()` 提供相同的异步操作。选择器必须唯一。通过 `snapshot()` 获取页面摘要。CDP 只在虚机内通信。

## 预览、回放和分叉

- 在本机 Docker 沙箱内启动一个服务。控制台选择“服务预览”，或运行 `goldenhoop preview "$SANDBOX"` 查看工作负载用户监听的端口。执行 `goldenhoop preview "$SANDBOX" --port 5173 --seconds 600` 后，在同一台客户端的 Edge 或 Chrome 打开输出的随机 localhost 地址。支持 HTTP 和 WebSocket。按 Ctrl+C 撤销。沙箱终止、权限失效或链接过期会关闭通道。
- 连接桌面后点击“开始录像”。点击“遮挡画面”可暂时录制黑屏。停止后可在时间轴上跳转、保存 WebM 和事件 JSON 或删除。每段上限约 10 分钟或 128 MiB。回放保留在当前页面 15 分钟，关闭页面即清除。下载的文件由用户管理。“任务时间轴”读取实例审计记录，需要审计权限。
- 对已就绪的根文件系统快照执行 `goldenhoop fork "$SNAPSHOT" --count 3 --key experiment-17`。每个分支独立启动，有效期 600 秒。中断后保留原键重试，逐个检查分支 ID 和失败信息。用 `goldenhoop delete ID` 回收无需保留的分支。三个 SDK 的 `client.fork(snapshot, target, key)` 每次返回一个运行中的分支。内存快照仍只允许一次接续。

## TypeScript

在源码的 `sdk/typescript` 目录用 Node.js 22 或更高版本运行 `npm ci`、`npm test`、`npm pack`。在应用目录用 `npm install` 安装生成的 tgz。

```ts
import { Client, environment } from "@goldenhoop/client";
import { randomUUID } from "node:crypto";

const client = new Client(process.env.GOLDENHOOP_ENDPOINT!, process.env.GOLDENHOOP_API_TOKEN!);
const box = await client.create(environment("python"), randomUUID());
try {
  const result = await client.run(box.id, {argv:["python3","--version"]});
  if (result.execution.state !== "succeeded") throw Error("Python failed");
  console.log(result.stdout.toString());
} finally {
  await client.terminate(box.id, randomUUID());
}
```

## 断线后继续观察命令

每次提交前保存幂等键。命令结果不确定时，使用原参数和原键重试。Python 的
`UncertainRequest.idempotency_key`、Rust 的 `Error::UncertainRequest(key)` 和
TypeScript 的 `UncertainRequest.idempotencyKey` 都能取回原键。

服务已受理命令后，保存执行 ID。连接中断时，SDK 会从最后确认的序号读取后续事件。
如果仍然失败，用异常中的执行 ID 重新读取完整输出。等待超时仅结束本次等待。
要停止远端命令，请调用 `cancel`，再确认终态和 `cleanup=complete`。

| SDK | 恢复观察 | 等待超时 |
| --- | --- | --- |
| Python 同步或异步 | `client.observe(sandbox_id, execution_id, timeout=60)` | `WaitTimeout.identity` |
| Rust | `client.observe(sandbox_id, execution_id, Duration::from_secs(60), 4 * 1024 * 1024).await` | `Error::Timeout(id)` |
| TypeScript | `await client.observe(sandboxId, executionId, 60000)` | `WaitTimeout.identity` |

新桌面的空闲休眠范围为 30 至 1080 秒。默认总时限 1200 秒，为启动和快照各留出 60 秒。
查看器连接、前台任务和新的输入会重置空闲计时。查看[接口索引](api-reference.zh-CN.md)。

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

```bash
goldenhoop capacity --context production --selector pool=agents
```

需要 kubectl、读取节点、跨命名空间列出 Pod 和读取 Metrics API 的权限。默认采样一次，按 1 CPU 和 1 GiB 估算空闲槽位，可用 `--cpu-millis` 和 `--memory-mib` 调整。逐项比较实测用量和 Pod 资源请求，按较大值扣减，计入初始化容器、常驻边车和 Pod 开销。封锁、未就绪、资源承压或带有禁止调度污点的节点计为零。

确认节点范围后，具备节点修改权限的管理员可定期写入调度偏好。

```bash
goldenhoop capacity --context production --selector pool=agents --apply \
  --watch-seconds 30 --reserve-cpu-millis 500 --reserve-memory-mib 512
```

以上命令每 30 秒刷新一次，每个节点预留 500 毫核和 512 MiB。刷新周期可选 15 至 90 秒。发布进程停止后，新建 Pod 和控制台会自动忽略超过两分钟的样本。已有 Pod 保留创建时的偏好。调度器继续执行原有的资源和放置约束，维护前仍应使用 cordon 封锁节点。

创建预热池时可选择五分钟预测，取最近一分钟领取数与五分钟每分钟均值向上取整后的较大值，受池上限约束。运行概览从最多 512 个成功操作样本统计创建与快照恢复耗时。
