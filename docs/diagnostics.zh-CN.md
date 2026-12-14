# 检查服务状态和资源用量

[English](diagnostics.md) · [按错误现象排查](troubleshooting.zh-CN.md) · [管理服务](operations.zh-CN.md)

如果只想知道某个沙箱为什么没启动，先查[这一条任务](#check-an-installation)。负责维护服务的管理员，可以把下面的检查接入监控。

<a name="probe-the-service"></a>

## 确认服务能否接收任务

| 检查 | 需要的权限 | 怎么看结果 |
| --- | --- | --- |
| `GET /livez` | 无 | `204` 表示 API 进程能响应。这个请求只检查进程本身。 |
| `GET /readyz` | 读取 | `204` 表示数据库能访问，执行任务的后台服务（worker）已就绪。`503` 时请看[服务日志](troubleshooting.zh-CN.md#logs)。 |
| `GET /metrics` | 整个实例的读取权限 | 返回 Prometheus 格式的指标，供监控系统采集。 |

之后再运行 `goldenhoop profiles`，确认你要用的运行环境显示 `available`。如果你的服务版本没有这些检查接口，可以用带令牌的 `/healthz` 和 `goldenhoop doctor`。

<a name="check-an-installation"></a>

## 查找一条失败的任务

在运行[命令行客户端](clients.zh-CN.md#connect)的电脑上操作。把 `SANDBOX_ID` 和 `OPERATION_ID` 换成出错时记录的沙箱 ID 和操作 ID。第一条命令需要可列出沙箱的只读密钥。如果密钥只允许访问指定沙箱，可以直接执行第二条。

```bash
goldenhoop doctor
goldenhoop doctor --sandbox SANDBOX_ID --operation OPERATION_ID
goldenhoop diagnostics SANDBOX_ID
```

`doctor` 只读取状态，结果包括 worker 注册情况、这次检查的沙箱数量和下一页的位置。先看操作状态和错误代码。重试同一个请求时使用原来的请求键。看到第一页为空时，检查是否还有下一页。

| 看到的字段 | 表示什么 |
| --- | --- |
| `cleanup_unknown` | 系统还要连接原来的运行环境，确认资源是否已释放。请保留 worker 和原数据库。 |
| `cleanup_observation_stale` | 距上次检查资源的时间超过阈值，默认 300 秒，可用 `--stale-seconds` 修改。这个数字表示多久没查到新状态。 |
| `runtime: null` | worker 刚核对过，已找不到属于该沙箱的运行环境。 |
| `BackendUnavailable` | worker 无法联系或心跳已过期。恢复连接后再查资源是否仍在运行。 |
| `usage: null` | 运行环境已暂停、已停止，或未能取得用量。若有 `usage_error`，先读错误信息。 |

`diagnostics` 会向 worker 获取当前状态。也可以用 Python 或 Rust 的 `diagnostics(id)`，或请求 `GET /v1/sandboxes/{id}/diagnostics`。所选运行环境要支持 `diagnostics`。

用量包括累计 CPU 时间（纳秒）、cgroup 内存（字节）和服务器上的任务数，包含运行时自身的开销。内存值没有扣除缓存。服务器任务数和虚拟机里看到的进程数可能不同。状态和用量的采集时间各自记录。退出码在确认退出后才有值，Docker 的 `OOM` 标记可帮助判断内存压力。完整原因还要看沙箱的 `reason` 和相关日志。

<a name="monitor-operations"></a>

## 接入 Prometheus 和 Grafana

为监控签发一个只能读取整个实例的密钥，存进只有采集进程能读取的文件。每套服务采集一个正在工作的地址。使用主备部署时，可以采集网关。把下面的服务地址和密钥文件路径替换为你的配置。

```yaml
scrape_configs:
  - job_name: goldenhoop
    scheme: https
    scrape_interval: 30s
    scrape_timeout: 8s
    authorization:
      credentials_file: /run/secrets/goldenhoop-monitor
    static_configs:
      - targets: [lab-gh.control.svc.cluster.local:443]
```

在 Prometheus 加载[告警规则](../packaging/monitoring/alerts.yaml)，把[面板配置](../packaging/monitoring/grafana.json)导入 Grafana，选择对应的数据源。示例规则使用上面的 `goldenhoop` 任务名。先观察正常负载，再调整阈值。

| 指标（省略 `goldenhoop_` 前缀） | 用来回答什么问题 |
| --- | --- |
| `lifecycle_seconds` | 从提交到真正完成，创建、删除、快照和恢复各花了多久？按操作和最终结果统计。 |
| `operations_pending`、`executions_pending`、`oldest_cleanup_seconds` | 有多少操作或命令还在排队或执行？最早一条待处理的删除请求等了多久？ |
| `execution_stream_connections`、`execution_stream_executions` | 有多少条命令和终端事件流？它们正在查看多少个不同的任务？ |
| `execution_stream_cache_hits_total`、`execution_stream_refreshes_total` | 多少次读取直接用了共享的事件？有多少次重新查库？一次刷新可能执行多条 SQL。 |
| `file_transfers_active` | API 的 8 个文件传输名额用了几个？正在中止的传输也占名额。每个工作区最多同时传输 4 个文件。 |
| `worker_action_seconds`、`worker_action_failures_total` | 耗时来自后台处理、集群调度还是对象存储？ |
| `cleanup_failures_total`、`artifact_residues_total` | 哪些删除尝试失败了？是否发现后来才写入的残留文件？同一个文件可能被多次发现。 |
| `quota_*_available` | 扣除已占用资源后还剩多少配额？ |
| `nodes_sampled`、`nodes_cpu_millis`、`nodes_memory_bytes`、`nodes_*_utilization_ratio` | 哪些节点有近期采样，使用量和可分配资源的比例是多少？见[节点容量](agent-workspaces.zh-CN.md#集群容量)。 |
| `checkpoint_disk_available_bytes`、`checkpoint_limit_bytes` | Firecracker 快照所在磁盘还剩多少空间？配置上限是多少？ |
| `disk_used_bytes`、`disk_available_bytes` | API 进程所在根文件系统的用量和可用空间是多少？ |

下面的查询显示最近 5 分钟成功创建沙箱所用时间的第 95 百分位。只测 API 收到请求到接受请求的耗时，会漏掉真正启动沙箱所用的时间。

```promql
histogram_quantile(0.95, sum by (le) (rate(goldenhoop_lifecycle_seconds_bucket{operation="create", outcome="succeeded"}[5m])))
```

进程重启或主备切换后，部分计数器会重新开始。worker 或节点接口不可达时，相关指标可能缺失。不同的清理状态指标可能重复统计同一沙箱，请分开查看。

## 跟踪一次请求

在 API 和 worker 设置 `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT`，指向支持 OTLP/HTTP JSON 的收集器，例如 `https://collector.example/v1/traces`。只有连接本机回环地址时才可使用明文 HTTP。

服务沿用 W3C 的 `traceparent`，可串起 API 与 worker 的请求。记录包括路由模板、时间和状态码。负载过高时队列可能丢弃部分记录。要看异步操作从提交到完成的总耗时，使用上面的 `lifecycle_seconds`。
