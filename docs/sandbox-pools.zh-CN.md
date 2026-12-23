# 从预热池领取已经启动的沙箱

[English](sandbox-pools.md) · [手册首页](README.zh-CN.md)

如果每次请求都要用相同镜像和资源，可以让服务提前启动一批空闲沙箱。请求到达时领取一个，服务会再启动一个全新的沙箱补充库存。空闲和正在清理的沙箱都会占用配额。只需要一次并行跑几组任务时，可以[批量创建沙箱](sandbox-batches.zh-CN.md)。

在装有 `goldenhoop` 和 `jq` 的电脑上打开 Bash，[连接服务](clients.zh-CN.md#connect)。密钥需要覆盖整个实例的 `read` 和 `write` 权限，进入桌面或运行命令还需要 `execute`。执行 `goldenhoop profiles`，找到状态为 `available` 且包含 `warm_pool` 的运行环境。

| 想提前准备什么？ | 运行环境 | 镜像从哪里来？ |
| --- | --- | --- |
| 本机普通沙箱 | `local-gvisor` | 在 Docker 服务器上用 `docker image inspect --format '{{.Id}}' 镜像名` 取完整的 `sha256:…` 镜像 ID。 |
| 本机可信开发任务 | `local-runc-dev` | 需要管理员已明确启用开发模式。同样使用完整的 Docker 镜像 ID。 |
| 集群沙箱 | `kubernetes-gvisor` | 向管理员索取集群允许的完整镜像地址和摘要，以及节点的进程数上限。 |
| 可休眠桌面 | `local-firecracker` | 使用服务器上通过检查的桌面基础镜像。见[提前启动一台云电脑](#desktop)。 |

在控制台的 **预热池 → 新建预热池** 中选择运行环境，也可以按下文用命令行操作。每个沙箱都有独立的工作目录、身份和时限。领取过的沙箱永远不会回到池中。

<a name="create"></a>

## 准备两个空闲沙箱

把运行环境名称和镜像分别填入 `GOLDENHOOP_PROFILE` 和 `GOLDENHOOP_IMAGE`。下面的命令适用于 Docker 和集群 gVisor。每个沙箱使用 250 毫核 CPU、384 MiB 内存和 256 个任务名额。集群中请把 `pids` 改成节点配置的固定上限。预热模板使用默认网络，不能附加持久卷、子沙箱预算、功能上限或 GPU。领取时使用这份固定配置。

```bash
jq -n --arg profile "$GOLDENHOOP_PROFILE" --arg image "$GOLDENHOOP_IMAGE" '{
  idle_replicas:2, min_remaining_seconds:120,
  template:{
    profile:$profile, image:$image,
    resources:{cpu_millis:250, memory_bytes:402653184, pids:256},
    ttl_seconds:900, required_capabilities:["commands","files"]
  }
}' > pool.json
pool=$(goldenhoop pool create --request pool.json | jq -er '.id')
goldenhoop pool get "$pool" | jq '{id, ready, starting, collecting, claimed, refill_error}'
```

- `idle_replicas` 指定希望保留的空闲名额。原接口接收 1 到 8 个。统一工作台的 `POST /v1/workbench/sandbox-pools` 每池最多可申请 128 个，实际可预热数量还受[资源策略](agent-workspaces.zh-CN.md)和节点余量约束。`starting` 是还在启动的数量，`ready` 是此刻可以领取的数量。
- `ttl_seconds` 从预热沙箱创建时开始计时。`min_remaining_seconds` 要求领取时至少还剩多少秒，最低 15 秒。总时长至少要再多 15 秒。上例会提前替换不足 2 分钟就要到期的空闲沙箱。

<a name="adaptive"></a>

## 怎么按需求自动增减？

需要固定数量时，使用上面的示例即可。想在忙时多准备几个，可以在**创建前**把下面的内容放入 `template.metadata`。这样至少保留一台，最多补充到 `idle_replicas` 台。

```json
{
  "goldenhoop.pool.min_idle": "1",
  "goldenhoop.pool.forecast": "5m"
}
```

服务在最低数量上加最近一分钟的领取次数。启用 `5m` 后，还会比较最近五分钟平均每分钟的领取量，向上取整后选择较大值。补充最低数量以上的预热资源时，会为正常任务预留约 10% 的配额，各项至少留出一个模板所需的资源。真正启动前仍要检查可用配额。

集群管理员可以启用节点观察，再按[节点容量指南](agent-workspaces.zh-CN.md#集群容量)发布采样。worker 从 `GOLDENHOOP_NODE_OBSERVER_DIR` 读取凭据。使用 Helm 时，`observeNodes=true` 会给 API 和 worker 挂载只读凭据，只允许列出节点。

额外预热只计算最近两分钟内余量为中或高、可以调度、报告了 `runsc-loopback` 的健康节点。内存、磁盘和进程数这三项压力都要明确为 `False`。如果所有节点都不满足条件，或观察服务暂时不可用，预热目标就会回到最低值。未配置节点观察时，仍按需求和实例配额调节。

缩小时，系统先释放最早到期、尚未领取的沙箱。已领取的任务可以继续运行，正在清理的资源仍占用名额。固定数量模式不随采样变化。

<a name="claim"></a>

## 领取并查看实际到期时间

等 `ready` 大于 0 再领取。每次正常调用都领一个新沙箱。请记下沙箱 ID 和本次命令打印的 `idempotency_key`。

```bash
goldenhoop pool claim "$pool" > claim.json &&
  jq '.allocation.sandbox | {id, state, expires_at}' claim.json
```

拿到的沙箱沿用原来的容器、Pod 或虚拟机以及最初的到期时间。确认它仍在运行并且剩余时间足够后，持有 `execute` 权限的用户可以运行命令。

```bash
sandbox=$(jq -er '.allocation.sandbox.id' claim.json) &&
  goldenhoop exec "$sandbox" -- /bin/echo ready
```

- **响应丢失**，在原来的领取命令后加 `--idempotency-key` 和原值。即使服务重启或预热池关闭，重试这次已成功的请求仍会返回原分配结果。先检查到期时间。
- **HTTP 429**，目前没有符合条件的空闲沙箱。检查 `starting`、`collecting` 和 `refill_error`，等待补充或自行[创建普通沙箱](getting-started.zh-CN.md#first-sandbox)。
- **长时间没有可用沙箱**，检查运行环境状态、镜像摘要、原生资源限制和配额。用 `goldenhoop pool list` 找回池 ID。

<a name="desktop"></a>

## 提前启动一台云电脑

先确认本机 `local-firecracker` 环境同时有 `warm_pool` 和 `memory_snapshot`。在控制台创建预热池时选择它，建议先把最少和最多都设为 1。每台虚拟机都从管理员安装的干净基础镜像启动，领取后才启动图形界面并登记个人工作区。已休眠的桌面和用户磁盘都不能作为预热来源。

等「就绪」大于 0 后，点 **领取并打开云电脑**，再到 **云电脑** 列表里连接它。默认分辨率为 1024×768，空闲休眠和定时删除都关闭。要用其他设置，请走[普通创建流程](desktop.zh-CN.md)。

桌面预热模板固定为 1 核 CPU、512 MiB 内存、256 个任务名额和 1200 秒有效期，且需要 `memory_snapshot`。命令行创建时，`min_remaining_seconds` 至少填 120。控制台默认选 600，表示领取时至少还剩 10 分钟。请为图形服务留出启动时间，在沙箱到期前主动休眠。

使用 SDK 时，传入池 ID 和一个新的请求键。断线后沿用同一个池和键。池空时返回 HTTP 429，等待有空闲虚拟机后重试。

| 客户端 | 获取默认桌面 |
| --- | --- |
| Python | `client.create_workspace_desktop(key, pool_id=pool_id)`，异步版本在调用前加 `await`。也可使用 `Desktop.create(key=key, pool_id=pool_id)`。 |
| Rust | `client.claim_workspace_desktop(pool_id, key).await?` |
| TypeScript | `await client.createDesktop(key, {poolId})` |

预热中的虚拟机会占用主机容量。在只有一台虚拟机可用的服务器上，恢复旧工作区或创建普通桌面之前，请先停用预热池，等未领取的虚拟机都已释放。

<a name="cleanup"></a>

## 用完后停止补充

在 **预热池** 页面点 **停用**，只会回收未领取的沙箱。等回收完成，记录会移入 **已停用**。累计领取次数包括已结束的任务。已经领取的沙箱由使用者单独删除，或者在原到期时间自动回收。先保存任务结果，再删除上面的测试沙箱并关闭示例池。

```bash
goldenhoop delete "$sandbox"
goldenhoop pool retire "$pool"
goldenhoop pool get "$pool" | jq '{retired_at, ready, starting, collecting, claimed}'
```

确认 `retired_at` 已有时间，`ready`、`starting` 和 `collecting` 都降为 0。`claimed` 统计累计领取次数，无需等它归零。
