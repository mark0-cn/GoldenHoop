# 换一个沙箱，让原来的命令接着跑

[English](public-snapshot-restoration.md) · [休眠整个桌面](desktop.zh-CN.md#resume) · [复制文件环境](public-snapshot-api.zh-CN.md)

如果一个程序已经处理了一半数据，重新运行可能会把前半段再做一遍。用 `memory_and_disk` 快照，可以让进程带着当前内存和磁盘状态，在新的 Firecracker 沙箱里继续运行。

**普通恢复只有一个目标。管理员可以在恢复原机前先创建多个独立副本。** 拍完以后，原沙箱会停止接收普通任务。先准备好恢复所需的配置，再删除原沙箱。恢复后用新的执行 ID 查询后续输出。

仓库的[真实 KVM 用例](../tests/firecracker_memory_public_contract.py)给出了一个能区分“接着跑”和“重跑”的验证办法：进程在内存里生成随机值，把 `once` 追加进文件，打印随机值后等待。恢复以后，它打印 `resumed:` 和**同一个**随机值。文件里也只有一个 `once`。只验证文件还在，看不出进程是否重启过。

<a name="requests-and-durable-identity"></a>
<a name="clients"></a>

## 先拍快照，再回收源沙箱

准备一个可以删除、正在运行的 `local-firecracker` 沙箱，不能挂载托管数据卷：原生后端暂时不能把内存和额外的数据卷一起拍下来。在 `goldenhoop profiles` 的结果里确认状态是 `available`，能力里有 `memory_snapshot`。当前主机只有[实际恢复过进程并回收过测试资源](development/firecracker.zh-CN.md#memory-restoration-and-collection)，才会公布这项能力。可以使用主机配置中的镜像，也可以使用[符合条件的已制备镜像](../tests/firecracker_memory_prepared_contract.py)；目标需要与源相同的镜像及兼容的主机、来宾和 VMM 配置。

把沙箱 ID 放进 `SOURCE`；把当初创建它的 `CreateSandbox` JSON 文件路径放进 `SPEC`。要跟踪某条命令，再把它的执行 ID 放进 `OLD_EXEC`。用 `goldenhoop execution "$OLD_EXEC"` 确认命令是 `running`，而且已有 `started_at`。命令还在派发或取消时，先等操作结束。下面用到已配置的 CLI、`jq` 和能读写所有资源的令牌，在同一 shell 里运行。

**先准备恢复请求，再删除源沙箱。** 保留原 profile、镜像、资源限额和允许使用的能力范围。目标使用默认拒绝的网络策略，不能预留子沙箱资源；有效期和元数据可以重新指定。例子只把目标有效期改成十分钟。

```bash
set -eu
: "${SOURCE:?set SOURCE to the sandbox to move}"
: "${SPEC:?set SPEC to its saved CreateSandbox JSON file}"
move_dir=$(mktemp -d)
move_id=${move_dir##*/}
jq '{target: (. + {ttl_seconds: 600})}' "$SPEC" > "$move_dir/restore.json"
goldenhoop snapshots create "$SOURCE" --kind memory_and_disk \
  --idempotency-key "capture-$move_id" > "$move_dir/snapshot.json"
snapshot=$(jq -er 'select(.state == "ready") | .id' "$move_dir/snapshot.json")

goldenhoop delete "$SOURCE" --idempotency-key "stop-source-$move_id"
goldenhoop get "$SOURCE" | jq -e '.cleanup == "complete"'
```

这一步会结束原沙箱，只在确实要迁走任务时执行。快照会占住原来的进程，避免两个虚拟机各自继续执行。即使快照已经 `ready`，原沙箱还活着就去恢复，也会收到 `invalid_state`。删除源沙箱不会删除快照；确认源沙箱 `cleanup` 是 `complete` 后再继续。

## 从同一份内存快照创建多个副本

云电脑休眠后，打开 **快照 → 创建内存副本**，选择数量。每台副本有自己的桌面和可写磁盘，原机仍会保持休眠。命令沙箱需要先确认源沙箱已经回收。操作前请确认任务允许重复执行，副本会继承程序内存里的密钥、随机值、登录状态和待办任务。仅支持可信的离线 Firecracker 快照，不能带有外部网络、挂载卷、注入凭据、子沙箱预算或 GPU。

以下命令用管理员权限创建两台副本。每台副本使用不同的幂等键，同一台因断线重试时沿用原键。

```bash
for copy in first second; do
  goldenhoop snapshots fork-memory "$snapshot" --acknowledge-private-state \
    --ttl-seconds 600 --idempotency-key "experiment-17-$copy"
done
```

也可以向 `POST /v1/snapshots/{id}/fork` 发送 `{"acknowledge_private_state":true,"ttl_seconds":600}`，请求头带上 `Idempotency-Key`。Python 和 Rust 使用 `fork_memory`，TypeScript 使用 `forkMemory`。逐台等待操作成功，核实新沙箱已运行。每台都会占用配额，一份快照累计最多接受 64 次独立分叉。删除快照前先回收全部副本和普通恢复目标。

运行时，Firecracker 按访问需要将内存页调入虚拟机。运行中的多个副本可以共享校验过的只读内存页，写入时各自复制。启动前仍会读取快照做完整性校验，第一次恢复还需要准备内存文件，请为磁盘读写和每台副本的内存上限留足空间。

## 恢复后去哪里找原来的命令？

```bash
goldenhoop snapshots restore "$snapshot" --request "$move_dir/restore.json" \
  --idempotency-key "restore-$move_id" > "$move_dir/target.json"
target=$(jq -er 'select(.sandbox.state == "running") | .sandbox.id' "$move_dir/target.json")
goldenhoop snapshots restoration "$target" | jq '.executions[] | {
  old: .source_execution_id, new: .execution.id, state: .execution.state
}'
```

恢复操作属于新沙箱。操作成功说明服务确实观察到目标已运行，并在来宾里找到了保留下来的进程。它不保证命令也执行成功了：命令可能还在等输入，或者稍后才会失败。要找某条命令，就按 `source_execution_id` 在 `executions` 里匹配，不能默认取第一项。

等待超时时，用**同一个快照、同一份请求文件、同一个幂等键**再调一次。worker 重启也不会改变已经分配的目标和操作。用同一键改请求会冲突；换键也不能为这份快照再申请第二次普通恢复，即使第一次恢复失败、或第一个目标已经回收。知道目标 ID 时，`goldenhoop snapshots restoration "$target"` 可以直接查原绑定。

恢复会创建一个新沙箱，所以仅授权源沙箱的令牌不能恢复，原请求重试也需要覆盖所有资源的 Write。拿到目标 ID 后，授权这个目标的令牌有 Read 就能查询状态和读取事件；要取消进程则需要目标的 Execute。旧沙箱的令牌不能越过这个边界。

<a name="retained-execution-and-events"></a>

## 断开前后的输出，分别从哪里读？

```bash
new_exec=$(jq -er --arg old "$OLD_EXEC" \
  '.executions[] | select(.source_execution_id == $old) | .execution.id' "$move_dir/target.json")
goldenhoop execution "$new_exec"
printf 'Authorization: Bearer %s\n' "$GOLDENHOOP_API_TOKEN" |
  curl --fail --silent --show-error --no-buffer --noproxy '*' --header @- \
    "${GOLDENHOOP_ENDPOINT%/}/v1/executions/$new_exec/events?after=0"
```

从 `after=0` 开始读取**新执行 ID** 的输出。第一条事件的序号是 1，内容接在快照前已保存的输出之后。想补看之前的输出，用旧执行 ID 查询。拉取新输出时，请使用新执行 ID 自己的序号。中途断线，用同一个 ID 和最后读到的序号继续读取。

收到 `completed` 事件后，核对命令的最终状态和退出码。新记录的 `started_at` 可能早于新沙箱的创建时间，因为进程在原来的虚拟机里就已经启动了。如果恢复时找不到这个进程，系统会报告恢复失败。

<a name="release-the-target-and-its-backing"></a>

## 最后回收哪几个资源？

目标沙箱还在使用快照里的内存数据，先删快照会被拒绝。完成任务后，**先回收目标，再删除快照**：

```bash
goldenhoop delete "$target" --idempotency-key "stop-target-$move_id"
goldenhoop snapshots delete "$snapshot" --idempotency-key "drop-$move_id"
goldenhoop snapshots get "$snapshot" | jq -e '.state == "collected" and .cleanup == "complete"'
rm -- "$move_dir/restore.json" "$move_dir/snapshot.json" "$move_dir/target.json"
rmdir -- "$move_dir"
```

中途断线时，保留目标 ID、快照 ID 和幂等键。恢复失败或删除调用超时都不能说明资源已经回收。查看原资源和操作；如果 `cleanup` 仍是 `pending` 或 `unknown`，就不能认定虚拟机和快照内容都已删除。快照内容回收后，仍可能查到这次快照的记录。

[存储架构](development/storage.zh-CN.md)解释 worker 怎样判断还有谁在使用快照；[验证指南](development/verification.zh-CN.md#retained-acceptance-by-milestone)列出了这些路径对应的 KVM 验收。部署时仍以你要使用的那台主机实际公布的能力为准。
