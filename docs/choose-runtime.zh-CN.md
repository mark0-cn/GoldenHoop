# 选择运行时

[English](choose-runtime.md) · [文档](README.md)

根据任务和你能配置的主机或集群选运行时。Profile 是创建沙箱时传给
`goldenhoop create --profile` 或 API `profile` 字段的名称。管理员先在服务端配置好
运行时，客户端才能选择对应的 profile。

| 适用场景 | Profile | 必要条件 | 安装指南 |
| --- | --- | --- | --- |
| 用可信的本地任务试跑 API、命令行或 SDK | `local-runc-dev` | Linux x86-64 主机和 Docker Engine；显式启用 runc 开发模式 | [Docker 快速开始](quickstart.zh-CN.md) |
| 在单机上运行 gVisor 服务 | `local-gvisor` | Linux x86-64 主机、systemd 和 Docker Engine；在 Docker 中注册 `runsc` | [单机 gVisor](single-host-installation.md) |
| 在单机上运行原生微虚拟机 | `local-firecracker` | Linux x86-64 主机、KVM、cgroup v2、systemd 254 或更新版本；固定版本并校验 Firecracker、jailer 和 guest 文件 | [原生 Firecracker](firecracker-installation.md) |
| 在 Kubernetes 上用 Pod 运行 gVisor 沙箱 | `kubernetes-gvisor` | 目标节点已安装 gVisor；有获准的 RuntimeClass 和可信的 Agent、Guard | [Kubernetes 前置条件](kubernetes-installation.md#prerequisites) |
| 在 Kubernetes 上用 Kata 虚拟机运行 Pod | `kubernetes-kata` | 目标节点支持 KVM/QEMU；有获准的 Kata RuntimeClass、受支持的 detached CNI 和 Guard 配置 | [Kubernetes 前置条件](kubernetes-installation.md#prerequisites) |
| 在 Kubernetes 节点上运行原生 Firecracker 微虚拟机 | `kubernetes-firecracker` | 已注册的 KVM 节点池、固定且校验过的 guest 文件，以及可信的节点管理器 | [Kubernetes 前置条件](kubernetes-installation.md#prerequisites) |

Kubernetes 部署需要专用的工作负载命名空间、能执行 NetworkPolicy 的 CNI 和
PostgreSQL 调度日志。Firecracker 由节点管理器启动微虚拟机，这条路径不使用 RuntimeClass。

## 确认当前服务可用的运行时

配置好[命令行客户端](clients.md#cli)后，运行 `goldenhoop profiles`。确认目标 profile 的
`availability` 为 `available`。若不可用，查看 `reason` 字段和 Worker 配置。
GoldenHoop 不会降级到其他运行时。可选功能还需要通过各自的部署检查，详见[运行时能力表](runtime-capabilities.md)。

已发布的 [v0.1.0-alpha.2](releases/0.1.0-alpha.2.md)覆盖测试过的 Linux x86-64 配置，
不提供 GPU 支持。[`main` 上的 NVIDIA 接入](kubernetes-gpu.md)可供验证，尚未通过实机验收。
