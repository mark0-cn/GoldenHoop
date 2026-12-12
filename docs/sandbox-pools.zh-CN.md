# 从预热池领取已经启动的沙箱

[English](sandbox-pools.md) · [手册首页](README.zh-CN.md)

如果每次请求都要用相同镜像和资源，可以让服务提前启动一批空闲沙箱。请求到达时领取一个，服务会再启动一个全新的沙箱补充库存。空闲和正在清理的沙箱都会占用配额。只需要一次并行跑几组任务时，可以[批量创建沙箱](sandbox-batches.zh-CN.md)。

在装好 `goldenhoop` 和 `jq` 的电脑上打开 Bash，[连接集群服务](clients.zh-CN.md#connect)。令牌需要覆盖整个服务的 `read` 和 `write` 权限。用 `goldenhoop profiles` 确认 `kubernetes-gvisor` 的状态为 `available`，能力包含 `warm_pool`。向管理员索取集群批准的完整镜像地址和摘要，作为 `GOLDENHOOP_IMAGE`。

<a name="create"></a>

## 准备两个空闲沙箱

下例假设集群允许每个沙箱使用 250 毫核 CPU、384 MiB 内存和 256 个进程。请按集群批准的规格调整。预热模板使用默认网络，不能附加持久卷、子沙箱预算、功能上限或 GPU。领取时使用这份固定配置。

```bash
jq -n --arg image "$GOLDENHOOP_IMAGE" '{
  idle_replicas:2, min_remaining_seconds:120,
  template:{
    profile:"kubernetes-gvisor", image:$image,
    resources:{cpu_millis:250, memory_bytes:402653184, pids:256},
    ttl_seconds:900, required_capabilities:["commands","files"]
  }
}' > pool.json
pool=$(goldenhoop pool create --request pool.json | jq -er '.id')
goldenhoop pool get "$pool" | jq '{id, ready, starting, collecting, claimed, refill_error}'
```

- `idle_replicas` 指定 1 到 8 个空闲名额。`starting` 是还在启动的数量，`ready` 是此刻可以领取的数量。
- `ttl_seconds` 从预热沙箱创建时开始计时。`min_remaining_seconds` 要求领取时至少还剩多少秒，最低 15 秒。总时长至少要再多 15 秒。上例会提前替换不足 2 分钟就要到期的空闲沙箱。
- 如果要按需补充，在 `template.metadata` 中把 `goldenhoop.pool.min_idle` 设为字符串，如 `"1"`。服务会在这个下限上加上过去一分钟的领取次数，最多保留 `idle_replicas` 个。开发版可再设置 `"goldenhoop.pool.forecast":"5m"`，取最近一分钟和五分钟平均每分钟领取量向上取整后的较大值。

<a name="claim"></a>

## 领取并查看实际到期时间

等 `ready` 大于 0 再领取。每次正常调用都领一个新沙箱。请记下沙箱 ID 和本次命令打印的 `idempotency_key`。

```bash
goldenhoop pool claim "$pool" > claim.json &&
  jq '.allocation.sandbox | {id, state, expires_at}' claim.json
```

拿到的沙箱沿用原来的 Pod 和到期时间。确认它仍在运行并且剩余时间足够后，持有 `execute` 权限的用户可以运行命令。

```bash
sandbox=$(jq -er '.allocation.sandbox.id' claim.json) &&
  goldenhoop exec "$sandbox" -- /bin/echo ready
```

- **响应丢失**，在原来的领取命令后加 `--idempotency-key` 和原值。即使服务重启或预热池关闭，重试这次已成功的请求仍会返回原分配结果。先检查到期时间。
- **HTTP 429**，目前没有符合条件的空闲沙箱。检查 `starting`、`collecting` 和 `refill_error`，等待补充或自行[创建普通沙箱](getting-started.zh-CN.md#first-sandbox)。
- **长时间没有可用沙箱**，检查运行环境状态、镜像摘要、原生资源限制和配额。用 `goldenhoop pool list` 找回池 ID。

<a name="cleanup"></a>

## 用完后停止补充

关闭预热池只回收未领取的沙箱。已经领取的沙箱由使用者单独删除，或者在原到期时间自动回收。先保存任务结果，再删除上面的测试沙箱并关闭示例池。

```bash
goldenhoop delete "$sandbox"
goldenhoop pool retire "$pool"
goldenhoop pool get "$pool" | jq '{retired_at, ready, starting, collecting, claimed}'
```

确认 `retired_at` 已有时间，`ready`、`starting` 和 `collecting` 都降为 0。`claimed` 统计累计领取次数，无需等它归零。
