# 给沙箱拍快照

[English](public-snapshot-api.md) · [使用桌面时直接休眠](desktop.zh-CN.md#resume) · [只保存一个文件](artifacts.zh-CN.md)

如果你已经准备好了一套环境，希望两组测试从相同的文件开始，选 `rootfs`。每组测试都有自己的沙箱，互相改不到对方的文件。如果程序跑到一半要换个沙箱接着跑，请选[内存与磁盘快照](public-snapshot-restoration.zh-CN.md)。

下面的示例需要一台支持快照的 Firecracker 服务器。先[检查它能保存什么](#check-the-source)，再[创建一份副本](#clients-and-cli)。

| 想保留什么 | `kind` | 恢复后得到什么 |
| --- | --- | --- |
| 根磁盘里的文件 | `rootfs` | 新启动的沙箱，有一份独立可写的根磁盘。容量允许时，同一快照可启动多个沙箱。 |
| 已挂载托管卷里的数据 | `volumes` | 新沙箱和新的卷 ID。挂载名、容量、只读设置沿用原卷。请求里不要指定 `target.volumes`，卷由服务创建。见[持久数据卷](managed-volumes.zh-CN.md)。 |
| 内存、磁盘和运行中的命令 | `memory_and_disk` | 在一个新沙箱里接着运行，只能接续一次。快照会占住原沙箱，必须先回收原沙箱才能恢复。 |

如果只是想在沙箱删除后下载一份结果，用[产物](artifacts.zh-CN.md)保存文件即可，取回时不用再启动沙箱。

<a name="check-the-source"></a>

## 确认当前服务能拍哪种快照

运行 `goldenhoop profiles`。找到 `local-firecracker`，确认 `availability` 为 `available`，再看 `capabilities` 里有没有所需的 `rootfs_snapshot`、`volume_snapshot` 或 `memory_snapshot`。卷快照还要求 `managed_volumes`，并且源沙箱已经挂载托管卷。如果虚拟机挂载了托管数据卷，原生后端会拒绝根磁盘快照和内存快照，因为它还不能把这些状态和数据卷一起拍下来。三种能力在本机[分别探测](runtime-capabilities.zh-CN.md)，有一种不代表有另外两种。Docker 快速开始用的 profile 不提供快照。

源沙箱必须正在运行，创建时设置的能力范围也要允许拍快照。如果还有活动会话、代码上下文或隔离子沙箱，服务会拒绝拍摄，不会略过它们生成一份看似完整的快照。命令还在派发或取消时，等操作结束再试。

<a name="clients-and-cli"></a>

## 复制工作区，再从副本读回文件

准备一个可删除、没有挂载卷的 Firecracker 沙箱。把它的 ID 放进 `SOURCE`，把**当初创建沙箱的请求 JSON 文件的路径**放进 `SPEC`；`goldenhoop get` 返回的是状态记录，不能拿来当创建参数。镜像值和主机要求见 [Firecracker 安装指南](firecracker-installation.zh-CN.md)。以下命令在同一个 shell 中运行，需要已配置好的 CLI、`jq` 和可以读写所有资源的令牌。最后会删除源沙箱和本次恢复的沙箱。

先写一个本次运行特有的标记，再拍快照。这样从新沙箱读到标记时，才知道拿到的不是镜像里原有的文件。

```bash
set -eu
: "${SOURCE:?set SOURCE to the disposable sandbox ID}"
: "${SPEC:?set SPEC to its saved CreateSandbox JSON file}"
demo=$(mktemp -d)
run=${demo##*/}
printf '%s\n' "$run" > "$demo/marker"
goldenhoop file-put "$SOURCE" "$demo/marker" "$run.txt"

goldenhoop snapshots create "$SOURCE" --kind rootfs \
  --idempotency-key "capture-$run" > "$demo/snapshot.json"
snapshot=$(jq -er 'select(.state == "ready") | .id' "$demo/snapshot.json")
```

CLI 默认等到快照变为 `ready`，才把快照 JSON 写到标准输出。等待之前，它已经把快照 ID 和操作 ID 打到标准错误；如果此时超时，先按下文的方法查原操作。

把创建请求包在 `target` 字段里。恢复命令会等到新沙箱进入 `running`。用**新沙箱 ID** 下载文件；两份内容相同，`cmp` 会安静地退出。

```bash
jq '{target: .}' "$SPEC" > "$demo/restore.json"
goldenhoop snapshots restore "$snapshot" --request "$demo/restore.json" \
  --idempotency-key "restore-$run" > "$demo/target.json"
target=$(jq -er 'select(.sandbox.state == "running") | .sandbox.id' "$demo/target.json")
goldenhoop file-get "$target" "$run.txt" "$demo/from-target"
cmp "$demo/marker" "$demo/from-target"
```

需要第二份独立副本时，在快照仍为 `ready` 时用**新的**幂等键再恢复一次。只是查询第一次是否成功，就沿用原键；服务会返回第一次分配的沙箱。

<a name="source-safe-deletion"></a>

## 删除快照，副本还能读吗？

根磁盘复制完成后，删除快照不会删除新沙箱的磁盘，也不会终止原沙箱。下面先删快照，再从副本里读一次标记，最后分别回收两个沙箱：

```bash
goldenhoop snapshots delete "$snapshot" --idempotency-key "drop-$run"
goldenhoop file-get "$target" "$run.txt" "$demo/after-delete"
cmp "$demo/marker" "$demo/after-delete"

goldenhoop delete "$target" --idempotency-key "stop-target-$run"
goldenhoop delete "$SOURCE" --idempotency-key "stop-source-$run"
rm -- "$demo/marker" "$demo/snapshot.json" "$demo/restore.json" \
  "$demo/target.json" "$demo/from-target" "$demo/after-delete"
rmdir -- "$demo"
```

卷快照恢复出的卷也独立存在：先回收目标沙箱释放挂载，再按需删除新卷。内存接续不同，目标运行时还需要快照里的数据，要[先回收目标沙箱](public-snapshot-restoration.zh-CN.md#release-the-target-and-its-backing)。快照如果仍被磁盘复制操作或[模板版本](template-management.zh-CN.md)引用，也不能直接删；换个幂等键没有用。

<a name="verification-boundary"></a>

## 请求断了，从哪一步接上？

重发同一个拍摄或恢复命令：源沙箱或快照 ID、请求内容和 `--idempotency-key` 都保持不变。即使 worker 已重启，服务也会先找上次登记的操作。同一键对应的请求内容变了会得到冲突。如果还有操作 ID，直接用 `goldenhoop operation ID` 查状态。希望提交后马上拿到 ID，可以用 `--no-wait`。

快照被删除后，`snapshots get` 仍可能查到记录。看 `state: collected` 和 `cleanup: complete`：这两个值说明快照内容已回收。ID 和清单可留下来供后续重试核对。操作失败、`cleanup: unknown` 或连接断开都不能说明已删干净。

## HTTP 与 SDK

| 操作 | HTTP 请求 | 令牌的权限范围 |
| --- | --- | --- |
| 拍快照 | `POST /v1/sandboxes/{source}/snapshots`，正文 `{"kind":"rootfs"}` | 源沙箱的 Write |
| 查看或列举 | `GET /v1/snapshots/{id}` 或 `GET /v1/snapshots?sandbox_id={source}` | 源沙箱的 Read；不指定沙箱时需要覆盖所有资源 |
| 恢复 | `POST /v1/snapshots/{id}/restore`，正文 `{"target": …}` | 覆盖所有资源的 Write，原请求重试也一样 |
| 查看恢复结果 | `GET /v1/sandboxes/{target}/restoration` | 目标沙箱的 Read |
| 删除快照 | `DELETE /v1/snapshots/{id}` | 源沙箱的 Write |
| 查操作状态 | `GET /v1/operations/{id}` | 拍摄和删除查源沙箱的 Read，恢复查目标沙箱的 Read |

HTTP 拍摄、恢复和删除请求都要带 `Idempotency-Key`，受理后返回 202。列表的 `limit` 为 1–1000，默认 100；把本页的 `next_cursor` 作为下页的 `after`，直到它是 null。令牌只授权指定沙箱时，列表查询也必须填写获准的 `sandbox_id`。

[Rust 和 Python 客户端](clients.zh-CN.md)提供 `create_snapshot`、`snapshot`、`list_snapshots`、`restore_snapshot`、`snapshot_restoration` 和 `delete_snapshot`。需要查 JSON 字段时，在 [OpenAPI 的模型定义](../spec/domain.openapi.json)里找 `CreateSnapshot` 或 `SnapshotRestored`；快照路由见上表。
