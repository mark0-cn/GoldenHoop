# 哪些运行环境支持我需要的功能？

[English](runtime-capabilities.md) · [选择安装方式](choose-runtime.zh-CN.md) · [排查沙箱创建失败](troubleshooting.zh-CN.md#runtime)

如果只想运行命令和读写文件，单机沙箱就能满足需求。想从上次停下的进程继续工作，需要启用内存快照的本机 Firecracker。需要在集群中提前准备一批随时可用的沙箱，可以选择 Kubernetes 上的 gVisor。

## 先查你正在使用的服务

在自己电脑上按[客户端指南](clients.zh-CN.md#connect)设置服务地址和令牌。用有读取权限的密钥运行下面的命令。

```bash
goldenhoop profiles
```

| 字段 | 怎么用 |
| --- | --- |
| `id` | 创建沙箱时填入 `--profile` 或请求中的 `profile`，例如 `local-gvisor`。 |
| `availability`、`reason` | 看到 `available` 表示这个运行环境可以接收请求。否则先读 `reason`。 |
| `capabilities` | 当前服务实际支持的功能。要在同一个终端连续执行命令，请找 `shell_sessions`。 |
| `code_languages` | 可以保留变量的解释器语言。使用前还需确认用户镜像内包含对应的内核。 |
| `max_resources`、`max_ttl_seconds` | 单个沙箱的资源上限和最长运行秒数。实例或集群的剩余资源还可能限制创建数量。 |

只有 HTTP 客户端时，使用 `GET /v1/profiles`。如果应用一定要用某项功能，创建时传入 `required_capabilities`，例如 `["commands","files","artifacts"]`。CLI 对应写法是 `--require commands,files,artifacts`。缺少所需功能时，创建会失败，系统不会替你换成其他隔离方式。

## 各种运行环境可以做什么？

**基础**表示运行环境通过常规检查后提供。**可选**表示还需要单独配置或验证。**—** 表示该组合当前没有可用支持。安装前可以查表判断适用范围，安装后以自己服务的 `capabilities` 为准。

表中的「本机 Docker」包括 `local-gvisor` 和仅用于可信开发代码的 `local-runc-dev`。「集群」指 Kubernetes 部署。

| 任务和接口字段 | 本机 Docker | 本机 Firecracker | 集群 gVisor | 集群 Kata | 集群 Firecracker | 使用条件 |
| --- | --- | --- | --- | --- | --- | --- |
| 执行命令 `commands` | 基础 | 基础 | 基础 | 基础 | 基础 | 核对退出码和输出，见[运行命令](getting-started.zh-CN.md#first-sandbox)。 |
| 读写文件 `files` | 基础 | 基础 | 基础 | 基础 | 基础 | 文件接口访问沙箱工作区。 |
| 终端会话 `shell_sessions` | 可选 | — | — | — | — | 需要通过[交互会话检查](sessions.zh-CN.md)。 |
| 伪终端 `pty` | 可选 | — | — | — | — | 还要确认可以接收按键和调整[终端大小](sessions.zh-CN.md#actual-terminals)。 |
| 代码上下文 `code_contexts` | 可选 | — | — | — | — | 需要已准备好的内核镜像，逐项检查[支持的语言](code-languages.zh-CN.md)。 |
| 子沙箱 `isolated_sessions` | 可选 | — | — | — | — | 需要预留资源并通过[独立沙箱检查](isolated-sessions.zh-CN.md)。 |
| 暂停和继续 `pause` | 基础 | 基础 | — | — | — | 暂停时仍会计算有效期。 |
| 根磁盘快照 `rootfs_snapshot` | — | 可选 | — | — | — | 可从[同一份文件](public-snapshot-api.zh-CN.md)启动多份独立沙箱。 |
| 持久数据卷 `managed_volumes` | — | 可选 | 可选 | — | — | 本机使用[独立数据卷](managed-volumes.zh-CN.md)，集群使用获准的 CSI 存储。 |
| 数据卷快照 `volume_snapshot` | — | 可选 | — | — | — | 本机需要快照存储，先确认卷挂载状态。 |
| 内存和磁盘快照 `memory_snapshot` | — | 可选 | — | — | — | 需要兼容的主机和内核，确认[恢复原来的进程](public-snapshot-restoration.zh-CN.md)。 |
| 网络隔离 `network_isolation` | 基础 | 基础 | 基础 | 基础 | 基础 | 本机默认隔离，集群需要对应的命名空间和网络策略。 |
| 设置出站规则 `network_policy` | 可选 | — | — | — | — | 由管理员配置并[验证网络控制器](network-policy.zh-CN.md)。 |
| 代加外部凭据 `secret_injection` | 可选 | — | — | — | — | 需要[凭据服务](credentials.zh-CN.md#configure-the-worker)和真实的 HTTP、HTTPS 请求检查。 |
| GPU `gpu` | — | — | — | — | — | [硬件验证状态（英文）](kubernetes-gpu.md)仍为待验证。 |
| 保留结果文件 `artifacts` | 可选 | 可选 | 可选 | 可选 | 可选 | 需要[结果文件存储](artifacts.zh-CN.md)通过读写检查。 |
| 沙箱资源诊断 `diagnostics` | 可选 | — | — | — | — | 查看[实际的 CPU、内存和任务数](diagnostics.zh-CN.md#check-an-installation)。 |
| 从模板启动 `template_startup` | — | 可选 | — | — | — | 需要[已发布的模板版本](template-management.zh-CN.md)和通过验证的启动方式。 |
| 预热池 `warm_pool` | 基础 | 可选 | 基础 | — | — | [预热新沙箱](sandbox-pools.zh-CN.md)。本机 Firecracker 仅限已通过内存快照检查的桌面配置。 |

集群 gVisor 还支持[批量创建和停止任务](sandbox-batches.zh-CN.md)。本机 Firecracker 的可休眠桌面需要专用桌面镜像，详见[安装和使用云桌面](desktop.zh-CN.md)。普通的命令沙箱只提供自己运行环境中已启用的功能。

## 项目测试使用了哪些配置？

下面列出项目实际测试时用过的版本，便于复现问题时核对。各项服务运行在 Linux x86-64 上。Windows 和 macOS 可以作为客户端或开发机。

| 运行环境名称 | 测试环境和安装条件 | 测试记录 |
| --- | --- | --- |
| `local-gvisor` | [本机 Docker](docker.zh-CN.md) 注册 `runsc`。已安装服务的测试使用 Ubuntu 24.04、Docker 28.0.4 和 runsc `release-20261123.2`。 | [运行验证](https://github.com/mark0-cn/GoldenHoop/blob/dd52799debc599c98d040f22080080a898cf4158/docs/evidence/m3-native-45839996451-archive.json) · [安装验证](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m6-installed-gvisor-46633913057.json) |
| `local-runc-dev` | Docker Engine，明确启用开发模式。需要支持对应的进程隔离和资源控制。 | [运行验证](https://github.com/mark0-cn/GoldenHoop/blob/dd52799debc599c98d040f22080080a898cf4158/docs/evidence/m3-native-45839996451-archive.json) |
| `local-firecracker` | [KVM、jailer、cgroup v2、systemd 254 或更新版本](firecracker-installation.zh-CN.md)。测试使用 Firecracker 1.18.0 和虚拟机内核 Linux 6.18.62。 | [运行验证](https://github.com/mark0-cn/GoldenHoop/blob/dd52799debc599c98d040f22080080a898cf4158/docs/evidence/m4-stage-46451195398-report.json) · [安装验证](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m6-kvm-upgrade-46670765393-verified.json) |
| `kubernetes-gvisor` | [独立的工作负载命名空间](kubernetes-installation.zh-CN.md#prerequisites)、gVisor RuntimeClass、受信任的 Agent 和 Guard、可执行策略的网络插件及 PostgreSQL。测试包使用 runsc `release-20261123.2`。 | [运行验证](../tests/fixtures/milestone-receipts/m5-stage-46636319506-verified.json) · [安装验证](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m6-packaged-kube-46659753176-runtime-verified.json) |
| `kubernetes-kata` | [Kata RuntimeClass](kubernetes-installation.zh-CN.md#runtimeclass-for-gvisor-and-kata)、PostgreSQL、Kata 4.4.0、KVM/QEMU、`kata-qemu-runtime-rs` 和隔离的网络插件。 | [运行验证](../tests/fixtures/milestone-receipts/m5-stage-46636319506-verified.json) · [安装验证](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m6-packaged-kube-46659753176-runtime-verified.json) |
| `kubernetes-firecracker` | [登记的 KVM 节点池](kubernetes-installation.zh-CN.md#firecracker-kvm-node-pool)、受信任的节点身份、PostgreSQL 分配记录以及已校验的 Firecracker、jailer 和虚拟机镜像。 | [运行验证](../tests/fixtures/milestone-receipts/m5-stage-46636319506-verified.json) · [安装验证](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m6-packaged-kube-46659753176-runtime-verified.json) |

## 表里写着支持，我的服务为什么看不到？

1. 核对连接的是哪一套服务。同时安装了本机和集群时，两边用不同的地址和令牌。
2. 用 `goldenhoop doctor` 查看后台服务（worker）能否正常工作。需要某项可选功能时，请按表格最后一列检查相应配置。
3. 检查镜像是否已在执行任务的节点上准备好。已启用代码上下文的机器，也可能缺少你要用的语言或依赖。
4. 如果刚安装或重启，等后台检查结束再查询。检查失败后，打开[服务日志](troubleshooting.zh-CN.md#logs)查原因。提交求助信息时，附上版本、运行环境名称和错误信息，隐去令牌和私有地址。
