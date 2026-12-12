# GoldenHoop 系统架构

[English](design.md)

API 记录调用方希望发生什么；独立运行的 worker 调用运行时，确认实际发生了什么，再把结果写回数据库。沙箱里的受信 agent 负责执行命令和读写工作区。客户端可以用同一个幂等键重试创建请求，断线后从游标续读事件，也能查到资源是否真的回收了。

## 按开发任务阅读

| 你想弄清楚什么 | 对应章节 |
| --- | --- |
| SDK 已经拿到 ID，为什么沙箱或命令还没就绪？worker 中途重启怎么办？ | [请求、执行与恢复](development/control-flow.zh-CN.md)：跟踪数据库事务、运行时调用和事件确认。 |
| 为什么同一个 SDK 能在容器和微虚拟机上运行？给驱动增加能力要改哪里？ | [运行时内部设计](development/runtime-internals.zh-CN.md)：从 profile 探测走到驱动、私有传输和 agent。 |
| 删除沙箱后哪些数据还在？上传时断线、删除快照时仍有引用分别怎么办？ | [存储、快照与模板](development/storage.zh-CN.md)：区分记录、实际内容、持有者和回收凭据。 |
| 目标服务已经可达，为什么 HTTPS 请求仍可能不携带凭据？ | [网络与凭据](development/network.zh-CN.md)：跟随请求穿过工作负载边界，读懂代理实际观察到了什么。 |

第一次读建议先看下面的组件图，再跟一遍 `hello.txt`；已经在排查问题，可以直接从上表进入。

## 组件与职责

每套安装服务于一个租户，沙箱执行主机为 Linux x86-64。Rust SDK、Python SDK 和 CLI 使用同一套公共 HTTP API；客户端不直接连接容器、虚拟机或 Kubernetes 节点。

[![SDK 和 CLI 连接 API；API 与 worker 共享元数据库；worker 管理运行时并与沙箱内的 agent 通信。](site/api-worker.svg#zh)](site/api-worker.svg#zh)

[查看原尺寸组件图（SVG）](site/api-worker.svg#zh)

| 组件 | 负责什么 | 源码入口 |
| --- | --- | --- |
| 客户端 | SDK 调用公共 HTTP API；CLI 通过 Rust 客户端访问同一组接口。 | [Rust SDK](../crates/client/src/lib.rs) · [Python SDK](../sdk/python/src/goldenhoop/client.py) · [CLI](../crates/cli/src/main.rs) |
| 公共 API（`goldenhoopd api`） | 验证调用方身份、检查请求、记录操作意图，从元数据库读取操作状态和执行事件。 | [HTTP 路由](../crates/control/src/api.rs) · [公共 Rust 类型](../crates/protocol/src/models.rs) |
| 元数据存储 | 持久化沙箱 ID、期望状态与观测状态、预留配额、幂等键和事件游标，供进程重启后恢复。 | [沙箱事务](../crates/store/src/lifecycle.rs) · [执行事务](../crates/store/src/executions.rs) |
| Worker（`goldenhoopd worker`） | 探测 profile，对照期望状态和实际观测调用运行时，回收过期的资源。 | [主循环](../crates/control/src/worker/mod.rs) · [沙箱生命周期](../crates/control/src/worker/lifecycle.rs) |
| 运行时驱动 | 在选定后端创建、检查和移除资源，并提供通向 agent 的私有通信通道。 | [`RuntimeDriver` 与 `AgentTransport`](../crates/runtime/src/lib.rs) |
| 沙箱 agent | 在沙箱内接收私有 agent 请求，执行命令和读写工作区文件。 | [agent 协议](../crates/protocol/src/agent.rs) · [请求处理](../crates/agent/src/service.rs) |

API 与 worker 共用私有元数据库，并通过同一回环接口通信；主机外的客户端经 TLS 反向代理接入。单机默认使用 SQLite，通过文件锁保证同一时刻只有一个活动 worker。使用 PostgreSQL 时由数据库会话持锁。需要保留的产物存放在配置的本地目录或兼容 S3 的存储中，元数据库只保存产物记录。详见[服务配置](control.zh-CN.md)和[产物存储](artifacts.zh-CN.md#configuration)。

## 跟一个沙箱走完全程

[Rust](quickstart-rust.zh-CN.md) 和 [Python](quickstart.zh-CN.md) 快速开始做的是同一件事。下面沿着示例，看每一步由谁负责：

1. **创建。** 客户端通过 `POST /v1/sandboxes` 指定 profile。API 保存请求，返回 HTTP 202、沙箱 ID 和创建操作。用相同幂等键重试同一请求，会得到原来的 ID。worker 在选定的运行时上创建或核实这个沙箱；客户端等沙箱就绪后才提交任务。
2. **写文件。** SDK 写入 `hello.txt`。这一步与创建不同：需要运行中的沙箱实际应答。API 将限定为文件操作的私有请求转给 worker，[agent 的文件处理模块](../crates/agent/src/filesystem.rs)在 `/workspace` 下解析路径并替换文件。
3. **执行并读取。** `POST /v1/sandboxes/{id}/commands` 登记命令并返回执行 ID。[worker](../crates/control/src/worker/executions.rs) 让 agent 运行 `/bin/cat /workspace/hello.txt`。它先提交输出事件、游标和终态结果，再向 agent 确认最后一批输出。客户端断开后可以[从游标续读](control.zh-CN.md#execution-and-recovery)；连接结束本身不能证明执行成功。快速开始既检查命令结果，也会单独读回文件。
4. **销毁。** `DELETE /v1/sandboxes/{id}` 记录终止意图并返回操作。worker 清理属于该沙箱的资源，客户端检查 `state: terminated` 和 `cleanup: complete`。worker 失联或运行时不可用时，不能据此认定清理成功，未确认回收的资源仍占配额。API 离线或沙箱暂停时，worker 依旧按原到期时间回收。

## 运行时抽象

Profile 同时决定沙箱**在哪里运行**、**靠什么隔离**。在单机上，[Docker 驱动](../crates/docker/src/lib.rs)支持显式启用的可信开发环境 runc，也支持用 gVisor 运行 `local-gvisor`；[原生 Firecracker 驱动](../crates/firecracker/src/lifecycle/driver.rs)通过 KVM 启动微虚拟机。在 Kubernetes 上，[gVisor 和 Kata](kubernetes-reservation.zh-CN.md) 使用已批准的 Pod RuntimeClass；[Kubernetes Firecracker](kubernetes-firecracker.zh-CN.md) 则在已注册的 KVM 节点上运行微虚拟机。

扩展驱动时，要区分“实现了方法”和“当前环境可用”。例如，[可选能力接口](../crates/runtime/src/operations.rs)把 rootfs 捕获和恢复分成两组；实现捕获并不代表能恢复。worker 会先探测已安装的运行时，再通过 `GET /v1/profiles` 公布可用能力。所选 profile 不可用时不能降级；若已派发的操作失去相应能力，必须保留资源预留，直到能确认原资源已回收。[能力矩阵](runtime-capabilities.zh-CN.md)列出了各 profile 的差异，包括尚未通过实机验收的 NVIDIA 路径。

## 隔离边界与资源默认值

- 工作负载拿不到 API 凭据或宿主机运行时的管理套接字。默认禁止联网；若启用受保护的出站访问，策略执行和凭据处理都在工作负载之外。详见[网络与凭据设计](development/network.zh-CN.md)。
- 工作区文件随沙箱清理，需要在销毁后继续读取的结果应存为[保留产物](artifacts.zh-CN.md)。磁盘、卷与内存快照也各有独立的归属和恢复规则，详见[存储设计](development/storage.zh-CN.md)和 [Firecracker 客体边界](development/firecracker.zh-CN.md#guest-authority-and-capture)。

一个请求默认申请 1 核 CPU、1 GiB 内存、256 个任务的预算和 30 分钟生命周期。这些是[请求默认值](../crates/protocol/src/models.rs)，准入上限由 profile 决定。[API 契约测试](../tests/api_contract.py)用真实后端检查命令执行、断线续读和资源回收。可以按[开发验证指南](development/verification.zh-CN.md)为自己的改动选择测试；调整对外接口时，请同时核对 [HTTP 契约和 OpenAPI 描述](control.zh-CN.md#rest-surface)。
