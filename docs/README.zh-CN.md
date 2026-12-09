# GoldenHoop 中文文档

[English](README.md)

## 快速开始

要配置单机、已有集群或两者并行，先看[交互安装向导](interactive-installation.zh-CN.md)。

第一次试用，在 Linux x86-64 主机[用 Docker Compose 启动预装好的服务](quickstart.zh-CN.md#docker-compose)。选 [Rust](quickstart-rust.zh-CN.md)
或 [Python / CLI](quickstart.zh-CN.md)，跑完后确认沙箱已回收。[场景示例](examples.zh-CN.md)介绍一次性任务、保留产物和 Python 会话。

## 接入已有服务

已有服务地址和 API 令牌，就不用在开发机上再装一套服务。[客户端指南](clients.zh-CN.md)从验证连接开始，给出 [Rust](clients.zh-CN.md#rust)、[Python](clients.zh-CN.md#python) 和 [CLI](clients.zh-CN.md#cli) 的接入步骤，也说明了命令提交后断线，怎样找回那次执行。

## 保留任务结果

- 只取回一个输出文件：趁沙箱还在运行，[把文件保存为产物](artifacts.zh-CN.md)。源沙箱删掉后仍能下载。
- 下次需要磁盘或虚拟机状态：[选择并创建快照](public-snapshot-api.zh-CN.md)。如果要继续运行内存里的命令，看[从内存快照恢复](public-snapshot-restoration.zh-CN.md)，用恢复返回的新执行 ID 读取后续输出。

## 部署

从[运行时选型](choose-runtime.zh-CN.md)开始，选择单机 Docker、原生 Firecracker 或 Kubernetes。
在 Kubernetes 上部署时，直接看[安装指南](kubernetes-installation.zh-CN.md)：gVisor 和 Kata 用 RuntimeClass，原生 Firecracker 需要 KVM 节点池。[运行时能力和测试平台（英文）](runtime-capabilities.md)列出了可选能力的适用条件。

## 系统架构

[阅读开发者架构指南](design.zh-CN.md)：从一次沙箱请求了解各组件的分工，并找到对应的 Rust crate。

## 参考与维护

- [性能基准](performance.zh-CN.md)：查看单机沙箱的启动延迟、任务吞吐和 CPU 火焰图。
- [HTTP 接口（英文）](control.md#rest-surface) · [OpenAPI 描述](../spec/domain.openapi.json)
- [开发与维护（英文）](development/README.md) · [GitHub Releases](https://github.com/mark0-cn/GoldenHoop/releases)
