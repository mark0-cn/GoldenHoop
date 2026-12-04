# 选择运行时

[English](choose-runtime.md) · [文档](README.zh-CN.md)

根据任务和你能配置的主机或集群选运行时。Profile 是创建沙箱时传给
`goldenhoop create --profile` 或 API `profile` 字段的名称。管理员先在服务端配置好
运行时，客户端才能选择对应的 profile。

| 适用场景 | Profile | 必要条件 | 安装指南 |
| --- | --- | --- | --- |
| 用可信的本地任务试跑 API、命令行或 SDK | `local-runc-dev` | Linux x86-64 主机和 Docker Engine；显式启用 runc 开发模式 | [Docker 快速开始](quickstart.zh-CN.md) |
| 在单机上运行 gVisor 服务 | `local-gvisor` | Linux x86-64 主机、systemd 和 Docker Engine；在 Docker 中注册 `runsc` | [单机 gVisor（英文）](single-host-installation.md) |
| 在单机上运行原生微虚拟机 | `local-firecracker` | Linux x86-64 主机、KVM、cgroup v2、systemd 254 或更新版本；固定版本并校验 Firecracker、jailer 和 guest 文件 | [原生 Firecracker（英文）](firecracker-installation.md) |
| 在 Kubernetes 上用 Pod 运行 gVisor 沙箱 | `kubernetes-gvisor` | 目标节点已安装 gVisor；有获准的 RuntimeClass 和可信的 Agent、Guard | [配置 gVisor RuntimeClass](kubernetes-installation.zh-CN.md#runtimeclass-for-gvisor-and-kata) |
| 在 Kubernetes 上用 Kata 虚拟机运行 Pod | `kubernetes-kata` | 目标节点支持 KVM/QEMU；有获准的 Kata RuntimeClass、受支持的 detached CNI 和 Guard 配置 | [配置 Kata RuntimeClass](kubernetes-installation.zh-CN.md#runtimeclass-for-gvisor-and-kata) |
| 在 Kubernetes 节点上运行原生 Firecracker 微虚拟机 | `kubernetes-firecracker` | 已注册的 KVM 节点池、固定且校验过的 guest 文件，以及可信的节点管理器 | [配置 Firecracker KVM 节点池](kubernetes-installation.zh-CN.md#firecracker-kvm-node-pool) |

Kubernetes 部署需要专用的工作负载命名空间、能执行 NetworkPolicy 的 CNI 和
PostgreSQL 调度日志。Firecracker 由节点管理器启动微虚拟机，这条路径不使用 RuntimeClass。
开始前请先阅读 [Kubernetes 公共前置条件](kubernetes-installation.zh-CN.md#prerequisites)。

## 确认当前服务可用的运行时

配置好[命令行客户端](clients.zh-CN.md#cli)后，运行 `goldenhoop profiles`。确认目标 profile 的
`availability` 为 `available`。若不可用，查看 `reason` 字段和 Worker 配置。
GoldenHoop 不会降级到其他运行时。可选功能还需要通过各自的部署检查，详见[运行时能力表（英文）](runtime-capabilities.md)。

已测试的 Linux x86-64 配置见[运行时能力矩阵（英文）](runtime-capabilities.md)。`main` 的 NVIDIA 路径尚未通过
实机验收；验证状态见 [Kubernetes GPU（英文）](kubernetes-gpu.md)。
