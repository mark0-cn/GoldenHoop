# 让 Kubernetes 为 Firecracker 微虚拟机选择节点

[English](kubernetes-firecracker.md) · [Kubernetes 安装步骤](kubernetes-installation.zh-CN.md#firecracker-kvm-node-pool) · [单机 Firecracker](firecracker-installation.zh-CN.md)

如果你有一组带 KVM 的 Linux x86-64 服务器，希望通过同一套 API 运行微虚拟机，可以配置 `kubernetes-firecracker`。集群管理员负责登记节点、设置权限，节点管理员负责配置 Firecracker、jailer 和来宾文件。已经完成部署的读者可以直接[验证一次沙箱任务](kubernetes-installation.zh-CN.md#verify-the-installation)。

**Kubernetes 只负责选节点和预留资源。** 调度器看到的是一个占位 Pod。真正的微虚拟机由选中节点上的 Firecracker 管理器启动，管理器负责宿主机配额、来宾进程和到期回收。Pod 进入 `Ready` 后，仍要等来宾中的 agent 回复，才能确认沙箱可以执行命令。

## 1. 准备专用命名空间和节点池

1. 在集群启用 Node authorizer 和 NodeRestriction。由管理员给已准备好的 KVM 节点设置受保护的池标签，并记录节点名和 UID。用[节点池检查命令](kubernetes-installation.zh-CN.md#firecracker-kvm-node-pool)确认实际成员。
2. 给本次安装分配独立的命名空间。通过 RBAC 将预留 Pod 的创建权交给对应的可信写入账号，直接绑定 Pod 的权限只交给受信任的集群组件。
3. 准备安装范围文件（scope）。`installation` 填 API 对应的安装 UUID，`namespace` 和 `namespaceUid` 填命名空间的名称和实际 UID，`pool` 填节点池，`eligibleNodes` 是节点名到 UID 的映射。更换同名节点后，原登记记录会失效。

这里有两个容易混淆的镜像字段。

| 字段 | 指向什么 | 谁使用它 |
| --- | --- | --- |
| `reservationImage` | 管理员按摘要固定的占位镜像 | Kubernetes 用它创建预留 Pod。该 Pod 没有来宾输入、主机挂载、服务账号令牌或特权 |
| `image` | 固定的来宾根磁盘摘要 | 节点管理器用它启动微虚拟机。创建沙箱时客户端也要提交相同的摘要 |

预留 Pod 的 CPU 和内存包含运行时开销。硬性节点亲和性把调度范围限制在登记过的池成员内。读取调度结果时，控制器逐项核对原命名空间和 Pod 的 UID、宿主机资源请求、调度与就绪状态，以及节点的 UID 和启动 ID。`Pending` 的 Pod 暂时不能用来启动虚拟机。[节点隔离说明](https://kubernetes.io/docs/concepts/scheduling-eviction/assign-pod-node/#node-isolation-restriction)

## 2. 配置分配日志和节点服务

在启动任何写入进程之前，由数据库管理员在本安装专用、可写的 PostgreSQL 分配库中执行包内的 `sql/node-vm-journal-v1.sql`。源码位置见[节点虚拟机日志表](../crates/kubernetes/src/node_vm/native/journal-v1.sql)。日志会保存首次有效的调度结果、唯一的提交标识、管理器配置和私有数据目录的身份。

使用发行包时直接使用包内的节点程序。从源码构建时，在仓库根目录运行以下命令。

```bash
cargo build -p goldenhoop-kubernetes --features node-firecracker --bin goldenhoop-kube-firecracker-node
```

在每台登记过的服务器上运行 `goldenhoop-kube-firecracker-node`。可先用 `--help` 查看参数，再交给服务管理器长期运行。

| 参数 | 需要准备的值 |
| --- | --- |
| `--node`、`--node-uid`、`--scope` | 集群中这个节点的实际名称和 UID，以及同一份安装范围文件 |
| `--kubernetes-reader-kubeconfig`、`--firecracker-config` | 只读的 Kubernetes 身份和本机固定的原生管理器配置 |
| `--postgres-url-file` | 连接分配日志库的私有文件。远程 PostgreSQL 连接使用 `sslmode=verify-full` 校验证书和主机名 |
| `--listen`、`--controller-ca`、`--controller-certificate-sha256` | 私有网络监听地址、控制端 CA 和获准访问的控制端叶证书指纹 |
| `--certificate`、`--key` | 当前节点的证书和私钥 |

节点私钥和 PostgreSQL URL 文件应归 root 所有，权限可设为 `0600`。凭据只留在可信控制端和节点上。双方使用双向 TLS，控制端从原分配日志确定目的地，验证节点 DNS 名和证书指纹。节点则核对控制端证书、原调度结果、本机 Linux 启动 ID 和实际 KVM 可用性。全部匹配后，才把请求交给原生管理器。该连接只接受规定的生命周期操作和来宾 RPC。[节点程序参数](../crates/kubernetes/src/bin/firecracker_node.rs)

<a name="public-worker"></a>

## 3. 让 API 对外提供运行环境

API 和后台服务（worker）连接同一套 PostgreSQL 元数据库。`journalUrlFile` 另行指定上一步的分配日志库。为每个 `eligibleNodes` 成员配置一条路由，保存为 JSON 数组。每条填写 `node`、`address`、`tlsName` 和 `certificateSha256`，格式可参照[节点路由示例](kubernetes-reservation.zh-CN.md#private-node-routing)。

写入和只读 kubeconfig 使用不同的身份，指向同一台验证过证书的 API 服务器。

- 写入账号可对指定命名空间执行 `get`，并在其中对 Pod 执行 `get`、`create`、`delete`、`patch`。
- 只读账号只需对该命名空间、其中的 Pod 和已注册的 Node 执行 `get`。

下面是 worker 的配置示例。路径都要换成本机绝对路径，`image` 里的占位内容换成根磁盘 SHA-256 的 64 位小写十六进制值。资源上限和 TTL 必须在所有已登记管理器的支持范围内。

```json
{
  "isolation": "firecracker",
  "scope": "/etc/goldenhoop/firecracker-scope.json",
  "writerKubeconfig": "/etc/goldenhoop/reservation-writer.conf",
  "readerKubeconfig": "/etc/goldenhoop/node-reader.conf",
  "journalUrlFile": "/etc/goldenhoop/private/journal.url",
  "routes": "/etc/goldenhoop/firecracker-nodes.json",
  "nodeCa": "/etc/goldenhoop/nodes-ca.pem",
  "certificate": "/etc/goldenhoop/worker.pem",
  "key": "/etc/goldenhoop/private/worker.key",
  "image": "sha256:<fixed root disk digest>",
  "maxResources": {"cpu_millis": 1000, "memory_bytes": 402653184, "pids": 128},
  "maxTtlSeconds": 480
}
```

从源码构建 `goldenhoopd` 时启用 `kubernetes` 功能。按[集群服务配置](kubernetes-installation.zh-CN.md#installer-service-role)准备 API、分配日志和对象存储。将 `worker_metadata_url_file` 和 `worker_config` 分别设为元数据库连接文件与上面配置文件的绝对路径。以下命令假定安装包中的程序已在 `PATH` 中。

```bash
goldenhoopd --postgres-url-file "$worker_metadata_url_file" worker \
  --runtime kubernetes --kubernetes-config "$worker_config"
```

运行 `goldenhoop profiles`，等 `kubernetes-firecracker` 显示 `available`。这表示 worker 已通过私有通道收到来宾的探测回复，并确认探测实例已回收。创建时使用固定的磁盘摘要，内存按整 MiB 指定。到期时间在受理时确定，重启不会延长它。

该环境提供命令和文件操作，来宾仅可使用回环网络。保留[任务结果文件](artifacts.zh-CN.md)还需要已验证的存储。当前不支持修改网络策略、预热池、虚拟机快照或托管卷。更改运行环境、作用范围或节点身份前，先排空原有工作负载。

## 请求中断或删除卡住时，应该查什么？

控制器先记下镜像、资源和绝对到期时间，再授权一次 Pod 创建。首次绑定和取消共用一把数据库锁。遇到下列现象时，先查询原提交。

| 现象 | 后续处理 |
| --- | --- |
| 创建回复丢失 | 按提交标识生成的固定名称查找 Pod，核对预留规格。记录了原 UID 后，同名的新 Pod 不能接替它。[Kubernetes 对象身份](https://kubernetes.io/docs/concepts/overview/working-with-objects/names/) |
| 在创建获准前取消 | 撤销请求。即使准备请求迟到，也不能重新开启这一代实例 |
| 已授权创建，但暂时看不到 Pod | 保留未决状态。如果取消后原 Pod 才出现，释放这个 Pod，避免建立新的虚拟机启动记录 |
| 已绑定原节点，启动回复丢失 | 原节点凭同一提交标识恢复启动记录和虚拟机。禁止换节点补建或重放命令 |
| 已请求停止，Pod 已消失 | 仍需节点核实原管理记录和物理资源已释放。若从未启动，管理器须在同一把启动锁下持久化禁止后续启动的决定，再出具回执 |

节点回收证明写入 PostgreSQL 后，控制器才能移除预留 Pod 的终结器（finalizer）。写入时要同时核对原 Pod UID 和最新的 `resourceVersion`。再读一次 API，确认原 UID 已经不存在，才算释放完成。同名的替代 Pod 应保留。[单机管理器恢复机制](development/firecracker.zh-CN.md#installation-and-generation-identity)

## 在隔离的测试集群上复现

以下步骤会修改两台测试节点的调度状态并创建命名空间。准备可销毁的双节点 kind 集群，命名为 `gh-m5-vm-<唯一后缀>`。两台节点都要预载同一份按摘要固定的占位镜像。测试结束后，无论成功或失败，都要删除本次创建的集群、专用 kubeconfig 和临时数据库。

**只验证调度。** 将 `GH_VM_FIXTURE_CONTEXT` 设为对应的 `kind-gh-m5-vm-<唯一后缀>`，`GH_VM_FIXTURE_KUBECONFIG` 指向该集群的专用配置，`GH_VM_FIXTURE_HOLDER_IMAGE` 填预载镜像的摘要引用。在仓库根目录执行以下命令，检查只有登记过的节点能接收预留。[调度验证记录](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m5-kubernetes-firecracker-placement-kind.json)

```bash
cargo test -p goldenhoop-kubernetes --lib real_kind_places_only_on_the_registered_node -- --ignored --nocapture
```

**验证丢失的创建回复。** 另备一套只监听回环地址、数据库名为 `goldenhoop_fixture` 的临时 PostgreSQL，把连接 URL 写入私有文件，设置 `GH_VM_FIXTURE_DATABASE_FILE` 指向它。此项验证 Kubernetes 调度记录和日志恢复，过程中不会启动虚拟机。[恢复验证记录](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m5-kubernetes-firecracker-create-kind.json)

```bash
cargo test -p goldenhoop-kubernetes --features node-firecracker --lib real_kind_firecracker_reservation_recovers_lost_post -- --ignored --nocapture
```

**验证真实 KVM。** 在[集群验收](development/verification.zh-CN.md#what-acceptance-covers)中查看两项任务。合并还要求[组合验收](development/verification.zh-CN.md#retained-acceptance-by-milestone)通过。

- `kubernetes-firecracker` 检查调度、日志、KVM、命令和文件、原进程恢复，以及显式删除和到期回收。提交 `7854a60` 的记录也确认了原生资源、kind 集群和测试后端已清理。[查看记录](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m5-kubernetes-firecracker-46597135198.json)
- `kubernetes-firecracker-public` 还会重启 API 和 worker，确认原虚拟机和命令只运行一次，核对网络边界、结果文件保留及两种回收方式。[提交 `bd3a8bf` 的记录](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m5-kubernetes-firecracker-public-46600573336.json)
