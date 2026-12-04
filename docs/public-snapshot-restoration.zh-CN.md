# 换一个沙箱，让原来的命令接着跑

[English](public-snapshot-restoration.md)

命令已经写了一半结果，这时重跑，会把前半段工作再做一遍。`memory_and_disk` 快照可以把正在运行的命令连同内存和磁盘一起交给一个新的 Firecracker 沙箱。拍完快照，原沙箱不再接受普通任务，同一份进程不会在两个地方同时运行。想从相同文件开两个独立工作区，应选[根文件系统快照](public-snapshot-api.zh-CN.md)。

仓库的[真实 KVM 用例](../tests/firecracker_memory_public_contract.py)给出了一个能区分“接着跑”和“重跑”的验证办法：进程在内存里生成随机值，把 `once` 追加进文件，打印随机值后等待。恢复以后，它打印 `resumed:` 和**同一个**随机值。文件里也只有一个 `once`。只验证文件还在，看不出进程是否重启过。

## 先拍快照，再回收源沙箱

准备一个可以删除、正在运行的 `local-firecracker` 沙箱，不能挂载托管数据卷：原生后端暂时不能把内存和额外的数据卷一起拍下来。在 `goldenhoop profiles` 的结果里确认状态是 `available`，能力里有 `memory_snapshot`。当前主机只有[实际恢复过进程并回收过测试资源](development/firecracker.md#memory-restoration-and-collection)，才会公布这项能力。可以使用主机配置中的镜像，也可以使用[符合条件的已制备镜像](../tests/firecracker_memory_prepared_contract.py)；目标需要与源相同的镜像及兼容的主机、来宾和 VMM 配置。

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

等待超时时，用**同一个快照、同一份请求文件、同一个幂等键**再调一次。worker 重启也不会改变已经分配的目标和操作。用同一键改请求会冲突；换键也不能从这份内存快照再恢复第二个目标，即使第一次恢复失败、或第一个目标已经回收。知道目标 ID 时，`goldenhoop snapshots restoration "$target"` 可以直接查原绑定。

恢复会创建一个新沙箱，所以仅授权源沙箱的令牌不能恢复，原请求重试也需要覆盖所有资源的 Write。拿到目标 ID 后，授权这个目标的令牌有 Read 就能查询状态和读取事件；要取消进程则需要目标的 Execute。旧沙箱的令牌不能越过这个边界。

## 断开前后的输出，分别从哪里读？

```bash
new_exec=$(jq -er --arg old "$OLD_EXEC" \
  '.executions[] | select(.source_execution_id == $old) | .execution.id' "$move_dir/target.json")
goldenhoop execution "$new_exec"
printf 'Authorization: Bearer %s\n' "$GOLDENHOOP_API_TOKEN" |
  curl --fail --silent --show-error --no-buffer --noproxy '*' --header @- \
    "${GOLDENHOOP_ENDPOINT%/}/v1/executions/$new_exec/events?after=0"
```

**新执行 ID** 的事件从 `after=0` 开始读，第一条公开事件序号是 1；事件内容从拍快照时已记录的来宾游标往后接。已经在旧执行 ID 下落库的输出不会重复出现在新流里，客户端之前没读完，可以回到旧 ID 下补读。不要把旧流的 `Last-Event-ID` 传给新流。新流中途断开，用新 ID 和它自己的最后序号重连，不要重发命令。

连接关闭不等于命令正常退出。确认收到 `completed` 事件，再看新执行的终态和退出码。恢复后 `started_at` 可能早于新沙箱的创建时间，因为这个进程确实是在原来的来宾里启动的。如果恢复时找不到应当保留的进程，恢复操作会失败，worker 不会偷偷启动一条替代命令。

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

[存储架构](development/storage.zh-CN.md)解释 worker 怎样判断还有谁在使用快照；[验证指南（英文）](development/verification.md#retained-acceptance-by-milestone)列出了这些路径对应的 KVM 验收。部署时仍以你要使用的那台主机实际公布的能力为准。
