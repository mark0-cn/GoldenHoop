# 沙箱生命周期、命令输出与故障恢复

[English](control-flow.md) · [系统架构总览](../design.zh-CN.md)

假设 SDK 执行 `/bin/cat /workspace/hello.txt` 时连接断开。此时重新申请沙箱、重新发一条命令，都有可能让已经做过的事再发生一次。排查时先分清三个 ID：**沙箱 ID** 找到工作区，**操作 ID** 用来查询一次创建、暂停或删除请求，**执行 ID** 用来查询一条命令及其输出。三者的完成条件不同。

## 从创建请求到确认回收

[![六个时间点对比沙箱从创建、暂停到删除时的 desired_state、state 和 cleanup。](../site/sandbox-lifecycle.svg#zh)](../site/sandbox-lifecycle.svg#zh)

[查看原尺寸生命周期图（SVG）](../site/sandbox-lifecycle.svg#zh)

图中举的是「暂停后删除」这条路径。第 04 行同时出现 `desired_state: terminated` 和 `state: paused`，这并不矛盾：API 已接受删除，worker 尚未移除运行时。三个字段分别回答三个问题：

- **`desired_state`：接下来要做什么？** API 可以在一次运行时检查尚未返回时改变目标状态。worker 随后写回观察结果时，必须保留这期间收到的终止请求，以及创建时定下的绝对到期时间 `expires_at`。
- **`state`：已经进展到哪一步？** 常见启动路径为 `pending → starting → running`。有些后端在返回句柄后还需另行观察就绪状态，此时仍是 `starting`。暂停和恢复分别经过 `pausing` 和 `resuming`。[状态转换函数](../../crates/core/src/lib.rs)列出了允许的转换，包括哪些状态能从 `unknown` 恢复。
- **`cleanup`：给这个沙箱预留的资源收回了吗？** 正常运行的沙箱也是 `cleanup: pending`。工作负载失败可以是定局，但资源仍待回收，或回收结果未知。配额统计仍计入所有 `cleanup` 未完成的沙箱。

**创建事务做到哪里。** 对普通根沙箱，[`create_root` 事务](../../crates/store/src/lifecycle.rs)把幂等键绑定到请求指纹，检查资源预算，写入沙箱、绝对到期时间、创建操作以及请求中的卷挂载计划。[HTTP 处理函数](../../crates/control/src/api.rs)随后返回 202 和沙箱、操作两个 ID。回复丢失时，相同请求携相同幂等键可取回原 ID；相同键配上不同请求内容会发生冲突。这笔事务并没有创建容器、Pod 或虚拟机。

**运行时何时介入。** [`Worker::run`](../../crates/control/src/worker/scheduler.rs)取得并发名额和该沙箱的锁后，才调度 [`reconcile`](../../crates/control/src/worker/lifecycle.rs)。它按既定 profile 选择驱动，使用库中的句柄检查运行时。没有保存句柄时，则让该驱动按沙箱 ID 寻找原运行时。确认运行过的沙箱不会因为重启或观察失败而被重新创建。若原运行时已消失，worker 先核对终止请求和到期时间，再判定是正常关闭还是故障。对于从未确认就绪的沙箱，则按后端的启动和资源发现规则决定是否继续创建。

**为什么删除可以持续多轮。** `DELETE /v1/sandboxes/{id}` 写入终止意图。worker 先处理可能仍在进行的创建，再移除确认归属的运行时；若未找到句柄，由后端处理未开启的资源，例如 Kubernetes 需要收回未决的创建。随后按实际配置收尾挂载、子沙箱和网络资源，最后写入回收结果。尚不能确认移除时，留待下一轮。正常删除结束于 `terminated / complete`，失败的工作负载则可以结束于 `failed / complete`。工作扫描也包含尚未结束的操作：若 worker 已记下回收完成，却在确认删除操作之前崩溃，继任 worker 仍能补完原操作，无需再启动工作负载。

## 新任务怎样唤醒后台进程

请求写入数据库后，API 会唤醒调度器。SQLite 部署使用本机认证请求，PostgreSQL 部署使用数据库通知。清理、命令、创建与状态切换、巡检、结果文件各有自己的队列。调度器只读取一小批待处理的 ID，任务结束后立即补位。通知合并或丢失时，后台会从上次读到的位置继续检查。服务重启时也会从数据库找回待办。

PostgreSQL 的主进程用固定连接持有服务锁，另一条连接核对原进程的 PID、启动时间和锁归属。不同执行和代码上下文的事件可以通过业务连接池并行写入。写入时先取得实例共享锁和当前事件流的专用锁，再核对原主进程。配额、资源创建、状态切换和接管要取得实例独占锁，等之前的写入结束。多个独立实例可通过[多机网关](../fleet.zh-CN.md)分配新任务。

## 从命令受理到最后一批输出

[命令接口](../../crates/control/src/api.rs)接收 `CommandSpec`，幂等键的作用范围是当前沙箱的命令请求。[执行事务](../../crates/store/src/executions.rs)检查资源是否允许接收工作，把执行记为待处理。202 不表示进程已启动。对比一下读文件：这条请求直接转给 worker 的私有文件接口，在沙箱锁下检查权限，向原 agent 发请求并返回答复。一次文件读取没有执行 ID，也没有可重放的命令事件流。

[执行命令的 worker](../../crates/control/src/worker/executions.rs)先对原执行 ID 发 `Inspect`，再决定是否发 `Start`。[Agent](../../crates/agent/src/service.rs)把 ID 与进程规格绑定：同一个 agent 上，相同 ID、相同规格会返回已有记录；规格不同则拒绝。对于已派发的模板启动命令、从内存快照保留的命令，约束更严：找不到原任务就拒绝重新启动。这些行为依赖原运行时身份，不能据此声称命令对外部系统造成的副作用在任何故障下都只会发生一次。

[![worker 先原子提交事件、终态、游标及待确认记录，提交成功后才向 agent 确认可以释放最后一批输出。](../site/execution-commit.svg#zh)](../site/execution-commit.svg#zh)

[查看原尺寸命令时序图（SVG）](../site/execution-commit.svg#zh)

1. **读取。** 假设库中最后一个序号是 `k`，worker 向 agent 发 `Events { id, after: k }`。agent 释放序号不大于 `k` 的缓冲，并返回下一批。即使 `Inspect` 已报告进程退出，最后一批输出也可能还没读到；匹配的 `Completed` 事件到达前，对外的执行仍不是终态。
2. **提交。** 存储层拒绝跳号、同序号不同内容和归属其他执行的事件；已提交事件按原样重放则不重复写入。首次收到真实终态时，在同一笔事务里保存事件、执行结果、游标 `n` 和一条 `execution_output_acks` 待办。成功结果必须有零退出码、结束时间、已确认的清理状态，以及唯一且匹配的完成事件。控制端自行生成的终态不会登记释放 agent 缓冲的待办。
3. **释放。** 事务成功后，worker 才发 `Events { id, after: n }`；收到空数组后删除待办。如果回复丢失，或 worker 在这里重启，只需重发确认。终态仍可读取，也不会重新运行命令。[内存快照采集](../../crates/control/src/worker/snapshots.rs)在复制来宾内存前清完这些待办。[从快照恢复的执行](../../crates/store/src/executions.rs)用原 agent 执行 ID，私有请求游标为「公开游标 + `event_offset`」。
4. **向客户端重放。** 公开 SSE 读取的是**数据库中的历史**，不依赖 agent 内存缓冲。用 `Last-Event-ID: <execution-uuid>:<sequence>` 或 `?after=<sequence>` 重连 `GET /v1/executions/{id}/events`。其他执行的 ID、超过持久化历史的游标、互相矛盾的请求头和查询参数都会被拒绝。客户端应检查完成事件和执行结果；断流既不会取消命令，也不能用来判成功。

## 故障排查：先找哪条记录

| 现象 | 从哪里查、为什么 |
| --- | --- |
| 创建已经返回 202，SDK 还在等待 | 分别读取创建操作和沙箱的 `state`、`reason`、`observed_at`、`expires_at`。沿用原句柄检查[初次启动与状态核对](../../crates/control/src/worker/lifecycle.rs)。换新幂等键再次创建会申请另一个沙箱。 |
| 客户端掉线，运行时仍存在 | 以原执行 ID 取回结果，从客户端最后消费的事件继续。排查派发延迟时，设置 `GOLDENHOOP_TRACE_EXECUTION_DISPATCH=1`，[worker](../../crates/control/src/worker/executions.rs) 会记录带沙箱 ID 和执行 ID 的各阶段时间。 |
| 命令成功，但日志里有 `execution_output_ack_deferred` | 结果已经提交。检查通往原 agent 的连接，以及待办中记录的最后游标。这时发送新命令，解决不了旧输出释放的问题。 |
| 有状态解释器出现 `context_event_commit_deferred` | [上下文事件的存储错误](../../crates/store/src/contexts/events.rs)不能证明来宾返回了无效事件。[上下文 worker](../../crates/control/src/worker/contexts.rs)结束本轮，从已提交游标继续；若证实事件身份不对应或序号冲突，才走保护性停止路径。 |
| PostgreSQL worker 报 `worker_ownership_unverified` | [只读观察连接](../../crates/store/src/postgres/worker.rs)核对原写会话的 PID、启动时间、数据库和 advisory lock。忙于写事务不等于丢锁。暂时不能确认时暂停新派发；[锁监视器](../../crates/control/src/metadata.rs)在确认丢锁或超过验证时限后停止 worker。新会话不能直接顶替原持锁会话。 |
| 删除已受理，配额仍未释放 | 除操作记录外，还要看 `cleanup`。顺着原运行时、挂载、子沙箱、网络资源逐项找尚未确认的回收。[存储层](../../crates/store/src/lifecycle.rs)拒绝将仍活跃的沙箱记为已回收。暂停期间照常计时，到期也不代表宿主资源此刻已经消失。 |

## 改动前值得读的测试

- [存储耐久性测试](../../crates/store/tests/durability.rs)覆盖并发幂等、旧观察不能覆盖删除意图，以及终态和完成事件原子提交。本地可运行 `cargo test -p goldenhoop-store --test durability`。
- [恢复执行的测试](../../crates/control/src/worker/restorations/tests.rs)和[快照测试](../../crates/control/src/worker/snapshots/tests.rs)分别模拟 worker 重启、确认回复丢失，以及采集前排空待办。这些是受控故障用例，与真实后端验收分开。
- [HTTP 运行时合同](../../tests/api_contract.py)和[解释器上下文合同](../../tests/api_context_contract.py)会在真实沙箱中核对 worker 重启后的命令副作用，以及事件提交失败后解释器状态是否保留。按[验证指南](verification.zh-CN.md)选择对应的运行时测试环境。
