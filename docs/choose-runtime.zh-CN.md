# 我该选哪种安装方式？

[English](choose-runtime.md) · [下载与启动](download.zh-CN.md) · [安装向导](interactive-installation.zh-CN.md#start-installer)

**第一次用，想跑命令或处理文件**，先选[单机沙箱](interactive-installation.zh-CN.md#single-host)。一台 Linux 服务器就够了。要继续上次没做完的桌面工作，请选[可休眠桌面](desktop.zh-CN.md)。两种方式都能从 Windows 连接。

- **希望多台机器一起分担任务**。可以[新建 K3s](interactive-installation.zh-CN.md#cluster)，或[部署到已有集群](interactive-installation.zh-CN.md#existing-cluster)。
- **只有一台服务器，想同时用容器和虚拟机**。在[自定义安装](interactive-installation.zh-CN.md#custom)里选「双运行时」。创建沙箱时再决定这次用哪一种。
- **想在同一台机器上分别测试本机和集群服务**。选[单机和集群同时安装](interactive-installation.zh-CN.md#both)。两套服务分别登录，独立保存数据。
- **已有服务地址和令牌**。直接[连接服务](clients.zh-CN.md)。管理员已经决定了可用的运行环境。

<a name="选择运行时"></a>
<a name="profiles"></a>

## 创建沙箱时，运行时一栏填什么？

运行时决定沙箱怎样隔离你的程序。下表的名称要原样填写到 `goldenhoop create --profile` 或 API 的 `profile` 字段。想看当前服务提供哪些选项，请在[配置好客户端](clients.zh-CN.md#connect)后运行 `goldenhoop profiles`。

| 适用场景 | Profile | 必要条件 | 安装指南 |
| --- | --- | --- | --- |
| 在单机上运行 gVisor 服务 | `local-gvisor` | Linux x86-64 主机、systemd 和 Docker Engine；在 Docker 中注册 `runsc` | [单机 gVisor](single-host-installation.zh-CN.md) |
| 在单机上运行原生微虚拟机 | `local-firecracker` | Linux x86-64 主机、KVM、cgroup v2、systemd 254 或更新版本；固定版本并校验 Firecracker、jailer 和 guest 文件 | [原生 Firecracker](firecracker-installation.zh-CN.md) |
| 在 Kubernetes 上用 Pod 运行 gVisor 沙箱 | `kubernetes-gvisor` | 目标节点已安装 gVisor；有获准的 RuntimeClass 和可信的 Agent、Guard | [配置 gVisor RuntimeClass](kubernetes-installation.zh-CN.md#runtimeclass-for-gvisor-and-kata) |
| 在 Kubernetes 上用 Kata 虚拟机运行 Pod | `kubernetes-kata` | 目标节点支持 KVM/QEMU；有获准的 Kata RuntimeClass、受支持的 detached CNI 和 Guard 配置 | [配置 Kata RuntimeClass](kubernetes-installation.zh-CN.md#runtimeclass-for-gvisor-and-kata) |
| 在 Kubernetes 节点上运行原生 Firecracker 微虚拟机 | `kubernetes-firecracker` | 已注册的 KVM 节点池、固定且校验过的 guest 文件，以及可信的节点管理器 | [配置 Firecracker KVM 节点池](kubernetes-installation.zh-CN.md#firecracker-kvm-node-pool) |
| 用可信的本地任务试跑 API、命令行或 SDK | `local-runc-dev` | Linux x86-64 主机和 Docker Engine；显式启用 runc 开发模式 | [Docker 快速开始](quickstart.zh-CN.md#docker-compose) |

Kubernetes 部署需要独立的工作负载命名空间、能执行 NetworkPolicy 的网络插件和记录任务分配的 PostgreSQL 数据库。选用 Firecracker 时，节点服务直接启动虚拟机。开始前先看[集群安装要求](kubernetes-installation.zh-CN.md#prerequisites)。

## 确认当前服务可用的运行时

找到想用的名称，检查 `availability` 是否为 `available`。如果不可用，先看 `reason`，再按[运行时排查步骤](troubleshooting.zh-CN.md#runtime)检查后台服务。系统只会使用你指定的隔离方式。要拍快照、保留文件或调整网络，还要查看 `capabilities` 里的对应功能。

已测试的 Linux x86-64 配置见[运行时能力矩阵](runtime-capabilities.zh-CN.md)。`main` 的 NVIDIA 路径尚未通过
实机验收；验证状态见 [Kubernetes GPU（英文）](kubernetes-gpu.md)。
