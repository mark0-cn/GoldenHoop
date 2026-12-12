# 用 HTTP API 操作沙箱

[English](control.md) · [查询接口和参数](api-reference.zh-CN.md) · [用 SDK 接入](clients.zh-CN.md)

如果你在自己的程序里直接发送 HTTP 请求，先向管理员获取服务地址、令牌、可用的运行环境名称和镜像。下文说明先调哪个接口、要记住哪个 ID，以及怎么判断任务已经完成。完整请求字段可查 [OpenAPI 文件](../spec/domain.openapi.json)。

<a name="rest-surface"></a>

## 从连接服务到完成第一条命令

在运行应用的电脑上按[接入步骤](clients.zh-CN.md#connect)设置环境变量。用 Bash 执行下面的只读请求。令牌通过管道传给 curl。

```bash
printf 'Authorization: Bearer %s\n' "$GOLDENHOOP_API_TOKEN" |
  curl --silent --show-error --fail-with-body --noproxy '*' --header @- \
    "${GOLDENHOOP_ENDPOINT%/}/healthz"
```

核对 `installation_id` 和版本，等待 `worker_ready` 变为 `true`。worker 就是负责执行任务的后台服务。除了公开的存活检查 `/livez`，这里的请求都要带 `Authorization: Bearer <token>`。发送 JSON 时还要带 `Content-Type: application/json`。

| 步骤 | 接口 | 成功时要看什么 |
| --- | --- | --- |
| 找到可用环境 | `GET /v1/profiles` | 你要使用的运行环境显示 `availability: available`，且支持命令和文件。 |
| 创建沙箱 | `POST /v1/sandboxes` | 填写 `profile`、`image` 和 `ttl_seconds`。保存返回的 `sandbox.id` 和 `operation.id`。 |
| 等待沙箱启动 | `GET /v1/operations/{id}` | 用上一步的操作 ID 查询。等状态为 `succeeded`，再用 `GET /v1/sandboxes/{id}` 和沙箱 ID 确认 `running`。 |
| 运行命令 | `POST /v1/sandboxes/{id}/commands` | 请求体用 `{"argv":["/bin/echo","ready"]}`。记下返回的执行 ID。镜像需要包含 `/bin/echo`。 |
| 读取结果 | `GET /v1/executions/{id}/events` 和 `GET /v1/executions/{id}` | 使用执行 ID。输出按 Base64 编码，解码后应看到 `ready`。检查完成事件、`state: succeeded` 和退出码 0。 |
| 删除试用沙箱 | `DELETE /v1/sandboxes/{id}` | 即使命令失败，也要用沙箱 ID 删除。等删除操作完成后再查沙箱，`state: terminated` 且 `cleanup: complete` 表示资源已释放。 |

创建沙箱、提交命令和删除沙箱时，**分别**发送新的 `Idempotency-Key` 请求头。这是给一次操作设置的唯一编号。建议在发送前保存它和完整请求。收到 HTTP `202` 只表示服务器接到请求，需要继续查询执行结果。

<a name="execution-and-recovery"></a>

## 请求超时，怎样避免重复运行？

- **还没收到 ID**。重发完全相同的请求并沿用原来的 `Idempotency-Key`。同一个键带不同内容会冲突，换新键可能把命令执行两次。
- **已经有执行 ID**。用它查询原命令。事件流断开时，使用 `Last-Event-ID` 或 `?after=序号` 从已处理的事件后继续。事件 ID 的格式是 `执行UUID:序号`。连接中断时命令仍可能继续运行。
- **需要主动停止**。调用 `POST /v1/executions/{id}/cancel`，然后查询命令结果。后台服务会尝试确认进程已经停止。如果仍有子进程没有清理干净，可能需要终止整个沙箱。
- **后台服务暂时不可用**。过去 10 秒内没有新心跳时，需要访问运行环境的操作会失败。仍可读取历史记录和提交终止请求。沙箱暂停或 API 暂时停机期间，有效期仍在倒计时。

更多示例见[SDK 重试与结果查询](clients.zh-CN.md#outcomes-retries-and-observation)。若创建或删除一直没有完成，按[诊断步骤](diagnostics.zh-CN.md#check-an-installation)检查原沙箱。

## 上传文件、保存结果和使用终端

| 任务 | 应用怎样调用 |
| --- | --- |
| 上传或替换文件 | `PUT /v1/sandboxes/{id}/files`，请求体包含相对工作区的 `path` 和 Base64 编码的 `data_base64`。 |
| 读文件或列出目录 | `GET /v1/sandboxes/{id}/files?path=…&max_bytes=…`，列目录用 `GET /v1/sandboxes/{id}/directories?path=…`。 |
| 沙箱删除后仍要文件 | [保存结果](artifacts.zh-CN.md)。上传完成后记下文件的独立 ID，以后通过 `GET /v1/artifacts/{id}/content` 下载。 |
| 多次向同一个终端输入 | `POST /v1/sandboxes/{id}/sessions` 创建会话。输入按序号发送，送达后还要检查程序输出和执行结果。见[终端会话](sessions.zh-CN.md)。 |
| 让多段 Python 使用同一份变量 | [创建代码上下文](clients.zh-CN.md#python-code-contexts)。每次执行都有自己的运行 ID，输出来自同一个上下文事件流。 |
| 诊断 CPU、内存和任务数 | `GET /v1/sandboxes/{id}/diagnostics`。见[资源用量说明](diagnostics.zh-CN.md)。 |

会话创建、代码上下文的创建和关闭、提交代码、保存和删除结果文件也需要请求键。代码上下文是可选功能。管理员要用 `--kernel-probe-image` 或 `GOLDENHOOP_KERNEL_PROBE_IMAGE` 指向本地已准备的镜像，实际执行任务的镜像也必须带有所需解释器。

<a name="desktop-workspace-bindings"></a>

## 连接和恢复云桌面

先用 `GET /v1/workspaces?limit=30` 查找已有桌面。用 `GET /v1/workspaces/{id}/desktop` 读取该工作区正在使用的 `sandbox_id` 和 `generation`。第一次创建时 `generation` 为 1，以后每次恢复都会增加。要长期保存的是工作区 ID。

- **浏览器连接**。调用 SDK 的 `desktop_viewer_link`，在 60 秒内打开一次性链接。恢复以后重新获取链接。查看信息需要读取权限，发送键鼠输入还需要执行权限。限定使用范围的密钥要同时覆盖最初的沙箱和当前的沙箱。
- **桌面尺寸**。可选 `1024x768`、`1280x720` 或 `1600x900`。默认使用第一种。
- **空闲时休眠**。创建时设置 `desktop.policy=v1` 和 `desktop.idle_seconds`，范围为 30 至 1080 秒。默认总时限是 1200 秒，其中预留了启动和保存快照的时间。查看器连接、前台操作和新输入都会打断空闲计时。worker 重启会重新计时。
- **自动删除快照**。设置 `desktop.retention_seconds`，最小 3600 秒。从桌面休眠时开始计时，到期永久删除。两项自动策略默认都关闭。

只想使用桌面请看[浏览器教程](desktop.zh-CN.md)。手动部署查看器时，在 API 服务器的源码目录执行以下命令，把示例地址换成实际提供 API 的 HTTPS 地址。

```sh
python3 scripts/install_desktop_viewer.py /var/lib/goldenhoop/novnc-1.7.0.json
export GOLDENHOOP_DESKTOP_ASSETS=/var/lib/goldenhoop/novnc-1.7.0.json
export GOLDENHOOP_DESKTOP_ORIGIN=https://sandbox.example.org
```

把两个环境变量写入 API 服务的配置并重启。离线时可以给安装脚本传 `--archive /path/to/noVNC-1.7.0.tar.gz`。反向代理要保留原始 Origin、WebSocket Upgrade 头，并在改写路径前缀时同步调整响应里的 Cookie 路径。worker 配置还需在 `desktop_rootfs_sha256` 固定桌面镜像摘要，并启用内存快照。

<a name="run-locally"></a>

## 在服务器上运行 API 和 worker

想在一台机器上使用，请看[单机安装](interactive-installation.zh-CN.md#single-host)或[手动配置 systemd](single-host-installation.zh-CN.md)。API 处理身份验证和请求记录，worker 操作沙箱，两者使用同一个私有数据库。默认的 SQLite 模式通过文件锁确保只有一个 worker 可以管理它。

API 只在本机地址上监听。管理员设置的初始令牌应在 32 到 512 字节之间。其他电脑可以经 HTTPS 反向代理或 SSH 转发访问。API 和 worker 之间使用单独的凭据。请把这两类凭据都保存在沙箱之外。

<a name="postgresql-metadata"></a>

## 使用 PostgreSQL 管理服务数据

从源码构建时，运行 `cargo build -p goldenhoop-control --features postgres-metadata --bin goldenhoopd`。API 和 worker 都要配置 `--postgres-url-file FILE` 或 `GOLDENHOOP_POSTGRES_URL_FILE`。把连接地址写进仅服务账号可读的文件，在 Unix 上设为 `0600`。远端数据库要求 `sslmode=verify-full`。同时删除服务启动配置中原来用于选择 SQLite 的 `--database` 或 `GOLDENHOOP_DATABASE` 设置。

为服务单独准备数据库，在 worker 上配置 [S3 文件存储](artifacts.zh-CN.md#configuration)。使用直连或固定会话的连接池。一个 worker 持有写入锁，另一个连接检查该锁。worker 丢失锁，或连续 5 秒无法确认自己持有锁时会退出。准备主备部署请看 [Helm 指南](helm.zh-CN.md)。本机 Firecracker 的镜像管理仍需 SQLite。

<a name="isolated-child-sandboxes"></a>

## 给一个子任务分配单独的沙箱

在父沙箱创建时预留 `child_budget`。再用 `POST /v1/sandboxes/{parent}/isolated-sessions` 和单独的请求键创建子沙箱。它有独立工作区，运行环境沿用父沙箱，结束时间最迟与父沙箱相同。用 `GET /v1/sandboxes/{id}/scope` 查看层级和剩余资源。

父沙箱暂停时，子沙箱也会暂停。单独暂停过的子沙箱需要单独恢复。父沙箱终止或到期时，系统会一并清理子沙箱。等所有相关资源都已释放，父沙箱的清理状态才会显示完成。[子沙箱资源说明](isolated-sessions.zh-CN.md)

<a name="actual-test"></a>

开发者可以查询[英文协议细节和实测命令](control.md#actual-test)，以及[接口索引和请求字段](api-reference.zh-CN.md)。
