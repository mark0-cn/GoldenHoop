# 服务重启后，怎样查找原来的任务和资源？

[English](store.md) · [检查服务状态](diagnostics.zh-CN.md) · [备份和恢复](operations.zh-CN.md#backup)

GoldenHoop 会把每个沙箱的 ID、创建请求、任务进度和到期时间保存在控制数据库里。服务重启或客户端断线后，先用原来的 ID 查进度。如果又用新请求键提交了一遍，可能会多建一个沙箱或重复执行一次任务。

<a name="recovering-lifecycle-acknowledgements"></a>

## 删除请求超时，沙箱还占名额吗？

在装有 `goldenhoop` 和 `jq` 的电脑上[连接原来的服务](clients.zh-CN.md#connect)。需要目标沙箱的读取权限。下面的 ID 都取自第一次操作的输出。只有沙箱 ID 时，先执行前两行。

```bash
read -rp 'Sandbox ID: ' sandbox
goldenhoop get "$sandbox" | jq '{id, desired_state, state, cleanup, expires_at, observed_at, reason}'
read -rp 'Operation ID: ' operation
goldenhoop operation "$operation" | jq '{id, kind, state, error}'
goldenhoop doctor --sandbox "$sandbox" --operation "$operation"
```

| 你看到的状态 | 如何判断和处理 |
| --- | --- |
| `desired_state=terminated`，`state=stopping` | 服务已记下停止请求，执行任务的后台服务（worker）还在处理。留意 `observed_at` 是否继续更新。 |
| `state=failed`，`cleanup=pending` 或 `unknown` | 系统还没确认资源已释放，这个沙箱仍占名额。恢复 worker 与原运行环境的连接，检查[服务日志](troubleshooting.zh-CN.md#logs)。 |
| `state=terminated` 或 `failed`，`cleanup=complete`，停止操作还在 `pending` 或 `running` | 资源已释放，操作结果还没写完。worker 恢复后会继续核对原操作。重复删除会指向同一个待处理操作。 |
| 停止操作为 `succeeded`，沙箱已结束且 `cleanup=complete` | 停止和资源回收都已确认。若总名额仍不足，检查其他沙箱、预热池和正在清理的子任务。 |

API 先保存目标状态，worker 再执行并报告观测结果。两次写入之间可能正好发生重启。到期时间 `expires_at` 是固定的 UTC 时间，暂停、断线和重启都不会给正在计时的沙箱续期。若连原操作 ID 都没收到，按[相同请求和原请求键重试](control.zh-CN.md#execution-and-recovery)。

<a name="quota"></a>

## 哪些资源还占用配额？

支持在线配额管理的版本可以用整个实例的只读密钥执行下面的命令。先核对 `installation_id`，防止连到了另一套服务。

```bash
goldenhoop quota get | jq '{installation_id, revision, limits, used, available}'
```

- 新实例默认上限为 16 个沙箱、16 核 CPU、32 GiB 内存和 4096 个进程。`used` 和 `available` 中的 CPU 用毫核、内存用字节。单个沙箱最长运行 24 小时，可以保存最多 256 次命令和会话执行记录。运行环境还可以设置更低的上限。[在线调整配额](operations.zh-CN.md#quota)
- [预热池](sandbox-pools.zh-CN.md)的空闲沙箱也占名额。父沙箱申请的子任务预算会提前预留。创建[子沙箱](control.zh-CN.md#isolated-child-sandboxes)时会占一个沙箱名额，CPU、内存和进程数从父级预算扣除。父级终止会逐级清理子任务，全部释放后才会确认父级清理完成。
- 每个实例最多保留 256 份尚在使用或等待清理的[结果文件](artifacts.zh-CN.md)。即使业务状态已经是 `deleted`，若后台又发现残留文件，清理状态可能重新变成 `unknown`。按文件 ID 查进度，等存储端确认清除。

<a name="execution-and-recovery"></a>

## 断线后怎样判断命令是否成功

| 场景 | 应查看的结果 |
| --- | --- |
| 普通命令 | 用 `goldenhoop execution` 加执行 ID 查看结果。成功应有 `state=succeeded`、退出码 0 和 `cleanup=complete`。输出流断开后，从上次收到的事件序号接着读。 |
| [交互式会话](sessions.zh-CN.md#input-control) | 输入回执 `applied` 表示字节已送达。用会话的执行结果核对退出码。回执为 `unknown` 时，程序可能已处理了部分输入，先检查结果再决定是否取消。 |
| [连续运行的代码](clients.zh-CN.md#python-code-contexts) | 从原运行记录的 `events_after` 继续读取。已派发的任务若暂时查不到，服务会继续查原执行。取消、超时和运行环境丢失都需要核对实际清理情况。 |
| [网络策略](network-policy.zh-CN.md#api-and-clients) | 读取策略可以看到保存的目标版本。还应检查更新操作的结果和运行环境当前的可用性。 |

每个沙箱最多同时保留 4 个还未释放的代码上下文，历史上限 16 个。每个上下文最多排队 8 次、累计运行 64 次，整个沙箱累计最多 128 次。读取历史时每页最多 256 条，序列化后总计最多 16 MiB，翻页请使用返回的游标。

<a name="storage-and-recovery"></a>

## 管理员恢复服务前要核对什么

1. **连接原数据库。** 单机模式下 API 和 worker 共用同一个 SQLite 文件，采用 WAL 日志和完整同步。Unix 上新建的数据库文件权限是 `0600`，新建父目录是 `0700`，Windows 由目录访问权限控制。数据库含有 worker 内部地址和认证信息，状态目录只给服务账号使用。
2. **确认后端和版本。** 使用 [PostgreSQL](control.zh-CN.md#postgresql-metadata) 时，两个进程要指向同一控制库，远端连接验证服务器证书。SQLite 和 PostgreSQL 各有自己的数据结构版本。遇到版本不支持的报错，先核对二进制版本和备份，再按[升级与回退说明](operations.zh-CN.md#upgrade)处理。
3. **把文件存储一起恢复。** 控制库绑定本地存储根目录，或 S3 的端点、桶和区域。轮换密钥可以沿用原存储位置，改变存储位置则需要迁移数据。按[完整备份与还原步骤](operations.zh-CN.md#full-backup)在隔离目录先验证一次。
4. **核对恢复结果。** 确认安装 ID 与备份前一致，检查 worker 已恢复心跳、目标运行环境显示 `available`，再查原沙箱、原操作和清理状态。保留原 ID 和错误代码，方便继续[诊断](diagnostics.zh-CN.md#check-an-installation)。
