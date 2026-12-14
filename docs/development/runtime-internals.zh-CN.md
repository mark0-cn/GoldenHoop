# 深入运行时：驱动、隔离与扩展

[English](runtime-internals.md) · [架构总览](../design.zh-CN.md)

在 Kata 节点上读取 `hello.txt`，请求到底发给谁？驱动明明实现了磁盘快照，为什么安装好的服务仍可能拒绝创建？两个问题都要先看请求选中的 profile：它既规定资源在哪里运行，也规定用什么机制隔离。派发、恢复和删除都要沿用这个选择。

## 一个沙箱，两组接口

worker 按已配置的 profile 注册驱动。[活动资源由 `RuntimeDriver` 管理](../../crates/runtime/src/lib.rs)：`probe` 探测实际安装，`create` 返回 `RuntimeHandle`，`inspect` 观察资源，`discover` 查找本安装拥有的资源，`remove` 只有在确认资源已经不存在后才能成功。句柄把沙箱 ID、profile 和后端资源引用绑在一起。在 Kubernetes 上，预留记录就能产生句柄；此时来宾系统不一定就绪，还需要单独观察。

[`AgentTransport`](../../crates/runtime/src/lib.rs) 用这个句柄发送私有的 [`AgentRequest` 并接收 `AgentReply`](../../crates/protocol/src/agent.rs)。创建虚拟机和在虚拟机里执行命令，是两个独立操作。agent 明确拒绝写文件，说明它收到了请求并作了答复；发出请求后连接中断，则写入结果未知。`rpc_reply` 要保留这个区别，传输层不能据此断定操作没有执行。

## worker 通过哪条通道找到 agent？

[![从 worker 到 agent 有四条路径：Docker exec 与 Unix 套接字；原生管理器与 vsock；Kubernetes 节点路由与 CRI exec；或经 Kubernetes 节点路由转给原生虚拟机管理器。](../site/runtime-routes.svg#zh)](../site/runtime-routes.svg#zh)

[查看原尺寸通道图（SVG）](../site/runtime-routes.svg#zh)

| Profile | 谁启动工作负载？agent 怎样收到请求？ |
| --- | --- |
| `local-runc-dev`、`local-gvisor` | [Docker 驱动](../../crates/docker/src/lib.rs)选择 runc（仅供显式启用的可信开发环境）或 runsc。驱动检查容器属于本安装，再以 root 身份在该容器中执行固定的 agent 桥接命令，通过私有 Unix 套接字联系 supervisor。worker 同时检查桥接进程的退出状态和有大小上限的答复。工作负载拿不到这些权限和 Docker 套接字。 |
| `local-firecracker` | [主机管理器](../../crates/firecracker/src/lifecycle/manager.rs)管理 jailer 隔离的 VMM 和来宾系统。[来宾通信实现](../../crates/firecracker/src/agent.rs)先核对 VMM 身份和 virtio-vsock 连接，再发出请求。这条通道不依赖来宾网卡。 |
| `kubernetes-gvisor`、`kubernetes-kata` | [网关](../../crates/kubernetes/src/gateway.rs)根据原预留记录推进状态，Pod 使用获准的 RuntimeClass。[节点路由](../../crates/kubernetes/src/node_route/agent.rs)核对分配记录和 Pod 身份，经可信节点通过 CRI exec 联系容器中的 agent。GoldenHoop 不按 Pod IP 寻址；同名的新 Pod 不能接收旧请求。 |
| `kubernetes-firecracker` | 预留 Pod 用于[选节点](../kubernetes-firecracker.zh-CN.md)，**虚拟机并不运行在这个 Pod 里**。[网关](../../crates/kubernetes/src/gateway/firecracker.rs)将请求发往已登记的 KVM 节点；[节点 worker](../../crates/kubernetes/src/node_vm/native.rs)核对原始绑定，再调用原生 Firecracker 管理器和来宾通信通道。 |

以读取 `hello.txt` 为例，每条路径最终都由 [agent 的工作区文件模块](../../crates/agent/src/filesystem.rs)作答。请求可以访问工作区路径，不能借此访问任意宿主机路径。受保护的 Docker 网络另有[宿主机控制接口](../../crates/control/src/worker/driver/protected_network.rs)：[启动过程](../../crates/control/src/worker/network_bootstrap.rs)先持久化隔离容器的实际句柄，**再启动容器**，随后绑定网络来源身份并施加保护。这份记录如果不完整，不能改走普通的容器启动路径。

## 从“代码实现了”到“这次请求可以用”

1. **驱动配置。** [`RuntimeOperations`](../../crates/runtime/src/operations.rs)有六组可选操作：托管卷、rootfs 固定、rootfs 捕获、rootfs 恢复、内存捕获和内存恢复。驱动返回某组接口，就要完整实现这组方法。固定是保留已有内容，捕获是新建快照，恢复是用快照创建独立目标；仅实现捕获，不能据此允许恢复。
2. **实际探测。** [worker 根据探测结果登记 profile](../../crates/control/src/worker/mod.rs)。例如，[CSI 卷探针](../../crates/kubernetes/src/gateway/volumes/probe.rs)先分配卷，经可写挂载写入文件，再检查只读挂载能读到原字节、拒绝写入，最后回收探测资源。因此，配置里存在 CSI 后端不代表一定可以公布 `ManagedVolumes`。有些能力还依赖其他服务：例如要公布 `Artifacts`，既需要可用且支持 `Files` 的 profile，也需要通过对象存储探测。
3. **本次请求准入。** [`GET /v1/profiles`](../../crates/control/src/api.rs)返回 worker 登记的结果。[创建校验](../../crates/core/src/lib.rs)检查指定 profile 的可用性、请求所需能力、资源限额和网络策略。缺少能力不会把请求改派给别的运行时。[完整能力矩阵](../runtime-capabilities.zh-CN.md)区分了已测试的配置和需要按安装探测的能力；其中 Kubernetes NVIDIA 候选路径仍未完成物理硬件验收。

## 快照答复丢失，为什么不能重新捕获？

以单机 Firecracker 的 rootfs 快照为例：原生管理器可能已经接下捕获任务，worker 却恰好在收到答复之前断线。此时该新发一次捕获，还是查询前一次捕获？重启后的 worker 查的是数据库里的派发记录，而不是上次连接有没有成功返回。

[![rootfs 快照先持久化派发记录。只有首次派发发起捕获；重启后观察同一个捕获。返回的快照和源句柄均需核对，一致后才能登记结果或回收。](../site/rootfs-dispatch.svg#zh)](../site/rootfs-dispatch.svg#zh)

[查看原尺寸派发与恢复图（SVG）](../site/rootfs-dispatch.svg#zh)

[rootfs 快照调度代码](../../crates/control/src/worker/snapshots/rootfs.rs)先对未派发的请求做预检，不修改源沙箱。`begin_snapshot_capture` 为快照 ID 和原始源句柄登记派发。只有第一个调用者会执行 `capture_rootfs`，后续各轮只调用 `inspect_rootfs_capture`。即使观察到了成功，只要返回的快照 ID 或源句柄不匹配，worker 就不能把它算作本次请求的结果。

图中列出三种常见结果。快照就绪且已解除对源的限制，才可以公布清单和内容引用；结果不确定则保留记录，等待下次观察。失败后回收的是原捕获任务及其资源，不会为此终止仍在运行的源沙箱。代码还单独处理明确拒绝、内容已回收两种情况。如果原提供方临时不可用，缺少对应操作并不能证明东西已经删除；待回收记录和未释放的配额仍保留在原提供方名下。

## 修改或新增后端，从哪里入手？

| 想改什么 | 从哪里改起 | 评审时要看到什么证据 |
| --- | --- | --- |
| 新增一种部署位置或隔离方式 | 实现[生命周期与 agent 通信接口](../../crates/runtime/src/lib.rs)，接入 [worker 初始化和注册](../../crates/control/src/worker/mod.rs)。先确定重启后凭哪个不可变标识认回资源，再写 `discover`。 | 在实际后端创建沙箱，联系原 agent，执行命令，读写文件并删除。重启后认回原资源，同名的其他资源不受影响。 |
| 增加一项可选能力 | 完整实现对应的[操作组](../../crates/runtime/src/operations.rs)。worker 区分派发和观察，探测通过才公布。可对照 [Firecracker 操作组](../../crates/firecracker/src/lifecycle/manager.rs)与 [Kubernetes 托管卷](../../crates/kubernetes/src/gateway/volumes.rs)。 | 派发前能拒绝不受支持的请求；答复丢失后检查实际启动次数、原资源身份和最终回收结果。提供方消失时，回收仍待确认。 |
| 修改一条 agent 消息或通信方式 | 核对[协议](../../crates/protocol/src/agent.rs)、[agent 处理函数](../../crates/agent/src/service.rs)以及上文受影响的每条通道。保留“agent 拒绝”和“连接失败”的区别。 | 分别验证成功答复、明确拒绝和答复丢失。命令既要核对终态，也要核对输出；桥接进程正常退出还不能证明命令成功。 |

[worker 重启测试](../../crates/control/src/worker/snapshots/rootfs/tests.rs)使用真实 SQLite，但运行时观察是模拟的，它能验证派发决策，不能证明 KVM 可用。[Firecracker 公共 rootfs 合同](../../tests/firecracker_rootfs_public_contract.py)则在真实来宾系统上覆盖公开路径。按[验收指南](verification.zh-CN.md)挑选对应的后端用例；涉及 VM 实例归属、来宾冻结或恢复时，再看 [Firecracker 生命周期与恢复](firecracker.zh-CN.md)。
