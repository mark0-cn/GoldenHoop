# 沙箱性能基准

[English](performance.md)

新建的沙箱多久可以读写文件？任务持续到达时，每秒真正能完成多少个？这组基准通过公开 API 测量单台 Linux 主机上的 `local-gvisor` 和 SQLite。测试开始前已加载镜像；这些结果只说明该配置的表现，不能作为生产容量上限。

## 测量结果

<!-- benchmark-results -->

[线上性能页](https://mark0-cn.github.io/GoldenHoop/docs/performance.zh-CN.html)展示最近 90 天内最多 12 次成功的手动基准。趋势固定取 4 并发：每次运行测五轮，分别取各轮就绪 p95 和完整任务吞吐的中位数。机器或运行时条件不同的点之间不连线。点运行编号可下载原始 JSON，查看每次尝试和回收结果。

## 手动运行

打开 [Checks and documentation](https://github.com/mark0-cn/GoldenHoop/actions/workflows/ci.yml)，点 **Run workflow**，选择 `main`。想在 Actions 看本次结果就选 **quick**，要更新公开基准就选 **baseline**。每次只安装一套服务。普通 PR、定时验收和发版都不会启动这套压测。

| 场景 | Quick | Baseline |
| --- | --- | --- |
| 成批创建与回收 | 1、2、4 并发，每档 40 次 | 1、2、4、8 并发，每档 5 轮 × 40 次 |
| 持续到达的任务 | 每秒 1 个，持续 60 秒 | 每秒 1、2、4 个，各持续 5 分钟 |
| 离线 Agent 任务 | 10 个独立会话，每个 10 步 | 50 个独立会话，每个执行相同的 10 步 |

就绪计时直到实际写入并读回文件。延迟百分位数只统计成功的样本，要结合失败数和未确认回收数阅读。成批测试的吞吐是每秒成功执行并完成回收的任务数；持续到达时，吞吐只计投放窗口内完成的任务，客户端满载时标记为**未投放**。收尾阶段完成的任务计入最终成功数。Agent 的十步在同一沙箱里完成，包括改代码和跑测试，整个会话计作一个任务。

## 测 API、命令和文件传输

在上面的手动工作流勾选 **matrix**。如需持续创建、执行命令、删除并确认资源释放，把 **soak_seconds** 设为 1 到 3600。常规测量结束后，在 **Artifacts → performance-matrix-…** 下载 `matrix.json`。先看 `result` 是否为 `passed`、`cleanup` 是否为 `complete`。标为 `unmeasured` 的项目会注明缺少的条件。

| 你想了解什么 | 看哪一项 |
| --- | --- |
| API 能处理多少请求 | `api` 记录并发查询运行中沙箱的 QPS 和 p50、p95、p99。每次都重新连接，包含客户端和网络开销。 |
| 用户要等多久 | `cold` 从请求新建计到沙箱运行，镜像已在本机。`pool` 从领取预热实例计到核对成功。两组都执行命令验证结果。 |
| 命令何时有输出 | `commands` 从提交开始计时，分别记录收到第一段标准输出、确认命令成功并清理的时刻。 |
| 文件性能 | `files` 记录每个并发客户端上传再下载 4 MiB 文件的耗时、双向总吞吐、API 和 worker 的 CPU 秒数与每 50 毫秒采样的内存峰值。每份文件都核对长度和 SHA-256。 |
| 任务在哪里排队 | `metrics` 保存测试时的服务指标。看 `operations_pending`、`executions_pending` 了解数据库待办数。调度器的 `queue_depth` 只统计已取出、等待执行的 ID。查看 `create_dispatch` 和 `command_dispatch` 衡量从创建记录到派发的等待时间。 |

也可在源码目录用 Python 3.11 以上测试自己的实例。先按[连接服务](clients.zh-CN.md)设置 `GOLDENHOOP_ENDPOINT` 和 `GOLDENHOOP_API_TOKEN`。下面的命令会创建临时沙箱和预热池，结束时逐项确认回收。将 `AGENT_IMAGE_ID` 设为该服务器已批准的完整镜像 ID（`sha256:` 加 64 位小写十六进制字符）。本机 Linux 测试可加 `--api-pid` 和 `--worker-pid` 采样进程。

```bash
python3 -B tests/performance_matrix.py --image "$AGENT_IMAGE_ID" \
  --concurrency 4 --samples 6 --file-mib 4 --soak-seconds 60 --output matrix.json
```

再次运行时，使用新的输出文件名，加 `--baseline matrix.json`。先核对主机、运行环境和服务配置一致，再看 `change_percent`。延迟为正表示变慢，吞吐为正表示变快。专用主机可用 `--soak-seconds 259200` 持续运行 72 小时。在本机指定 `--api-pid` 和 `--worker-pid` 后，报告的 `soak.processes` 会记录进程开始、结束和采样峰值的常驻内存，以及累计 CPU 时间。长稳测试每 5 秒采样一次。

- 在支持根磁盘快照的主机上，指定 `--profile local-firecracker --snapshot`，并用 `--resources` 传入适用的资源配置 JSON。脚本会创建快照、恢复到新沙箱并核对原文件。
- 测桌面时，在已启用桌面的 Firecracker 实例上安装当前[Python SDK](clients.zh-CN.md)，加 `--desktop`。脚本使用服务器默认桌面镜像，测首次截图、休眠和恢复后重新截图。
- 测多节点时，指定 `--profile kubernetes-gvisor --kube-context 集群上下文 --namespace 沙箱命名空间`，并使用该集群批准的镜像和资源配置。脚本通过 `kubectl` 核对 Pod 和节点。只有本批任务实际分布到至少两个就绪节点时，才分别统计各节点的命令耗时。

## 查看真实环境中的桌面、集群和故障恢复耗时

在已运行对应验收的 GitHub Actions 页面打开 **Artifacts**。每份性能文件名都带有运行编号和尝试次数，里面的 `acceptance_sha256` 对应同一次运行中原始验收 JSON 的 SHA-256。只在验收成功、资源回收已确认后上传。

| 下载哪一份 | 计时范围 |
| --- | --- |
| `performance-desktop-…` | KVM 桌面首次连接和两次恢复后的连接，共三次。记录打开查看器到看到有效桌面画面、开始点击和输入到画面变化、来宾确认文字已写入的耗时。另有两次休眠和恢复耗时。 |
| `performance-helm-…` | Helm 升级失败后的回退、原主 Pod 退出到新主接管、原沙箱可再次访问、节点服务重启到原命令成功、工作负载清理。 |
| `performance-multinode-…` | 两台私网 K3s 虚拟机上的加入、重启、维护、退出耗时，以及指定节点创建沙箱、重新运行安装向导、命令读回文件和删除沙箱的耗时。 |

桌面的 `received_bytes_per_second` 和 `sent_bytes_per_second` 是从打开查看器到输入后首次确认画面变化之间的平均 WebSocket 二进制载荷速率，单位是字节每秒。输入计时包括鼠标、键盘逐字输入和浏览器截图。它与命令行测试中的 SDK 首次截图计时不同。

故障恢复数据包含等待服务状态和轮询的时间。双节点测试会保留另一台机器上已有的进程，并确认它在测试后仍在运行。若要比较实际承接任务的多个节点，请使用上面的 `--kube-context` 测试。普通手动基准只运行本机测量。Helm 和双节点数据来自完整审计或发版验收。

## 请求过多时，服务如何恢复

每个 API 进程默认同时处理 64 个普通请求，另有 64 个先进先出的排队名额。队列已满或等待超过 100 毫秒，会返回 HTTP 429。看到 `retryable: true` 时，按 `Retry-After` 等待，用原请求内容和原幂等键重试。若收到 408，先查客户端上传进度。每次等待下一块数据最多 25 秒，接收请求体时累计等待客户端的时间最多 300 秒。

可在 API 进程的环境变量中设置 `GOLDENHOOP_API_CONCURRENCY`（1 到 4096），重启后生效。清理请求和健康检查各自预留普通并发上限的八分之一，最少 1 个，最多 16 个。按默认配置，即使普通请求达到 64 个，仍有 8 个清理名额和 8 个管理名额。

从[监控面板](../packaging/monitoring/grafana.json)查看 `goldenhoop_api_queued` 和 `goldenhoop_api_rejected_total`。如果 `goldenhoop_scheduler_pressure` 持续为 1，先查主机内存、磁盘 I/O 和数据库查询耗时。此时 worker 会降低新任务并发、暂停补充预热实例，并且保留两条清理任务的并发名额。压力解除后会自动恢复。持续拒绝请求、慢上传及调度降速都有对应的[告警规则](../packaging/monitoring/alerts.yaml)。

## 对比历史与定位 CPU 热点

同条件历史数据达到三次后，以最近三次的中位数为参照。就绪 p95 同时增加至少 20% 和 50 ms，或吞吐下降至少 20%，页面会提示复核，不会阻止合并。若要判断版本之间的性能差异，应使用等价硬件做对照；共享 runner 上的变化本身不足以归因于一次提交。

要定位某个场景，在手动触发时选择对应的火焰图。正式测量结束后，CI 重放这个场景，最多 120 秒；API、worker 的 CPU 分开采样。图中一帧的宽度是它占该进程用户态 CPU 样本的比例，不代表等待 Docker 或 SQLite 的时间。图只对应本次提交和运行，采样不可用不改变正式测量结果。[发布验收的生命周期基准](lifecycle-benchmark.zh-CN.md)使用独立的测量口径。

第一次检查持续负载的热点，可在 `main` 手动选 **quick + steady**。结束后看 Actions 摘要的 **CPU profile**，从同次运行的 **Artifacts → benchmark-quick-…** 下载 `api.svg`、`worker.svg` 中实际生成的图。需要把结果展示在中英文性能页时才选 **baseline**。

两张图分别判断质量：例如 API 的未知栈顶超过一半，worker 达标时仍能查看 worker 图。摘要会说明哪个进程没有出图；下载同包的 `report.json`，在 `profiling.diagnostics` 可区分空栈、未映射地址、有映射但无函数名等原因。如果进程或二进制身份不符，整次采样作废。原始 CPU 栈不上传，旧运行无法补画。
