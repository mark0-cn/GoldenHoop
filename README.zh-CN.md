# GoldenHoop

[English](README.md) · [快速开始](docs/quickstart.zh-CN.md) · [文档](docs/README.md) · [发布版本](https://github.com/mark0-cn/GoldenHoop/releases)

GoldenHoop 是一个可自托管的 AI Agent 沙箱。它给 Agent 分配独立的 Linux
工作环境，让 Agent 通过 HTTP API、命令行或 Rust／Python SDK 执行命令、读写文件。

每个沙箱都可以设置资源上限和有效期。默认配置下，沙箱没有网络访问权限。
实际可用功能取决于所选运行时及其配置。

## 跑第一条命令

按 [Docker 快速开始](docs/quickstart.zh-CN.md)在 Linux 主机上启动演示。服务启动后，
创建一个沙箱、执行命令，再删除它：

```bash
sandbox_id=$(goldenhoop create --profile local-runc-dev --image debian:bookworm-slim --ttl 300 | jq -er '.sandbox.id')
goldenhoop exec "$sandbox_id" -- /bin/echo 'Hello from GoldenHoop'
goldenhoop delete "$sandbox_id"
```

命令会输出 `Hello from GoldenHoop`。Docker 开发模式用于运行本机的可信任务。

## 接入已有服务

有服务地址和 API 令牌后，可通过[命令行](docs/clients.md#cli)、
[Python SDK](docs/clients.md#python)、[Rust SDK](docs/clients.md#rust)
或 [HTTP API](docs/control.md#rest-surface)接入。

## 部署 GoldenHoop

[按环境和隔离需求选择运行时](docs/choose-runtime.zh-CN.md)。选型页会带你前往对应的安装指南：
单机 Docker 配合 gVisor、KVM 主机上的 Firecracker，或 Kubernetes 集群。

已发布的 [Alpha 版](https://github.com/mark0-cn/GoldenHoop/releases/tag/v0.1.0-alpha.1)
面向 Linux x86-64 执行主机，不提供 GPU 支持。`main` 上的 NVIDIA 接入尚未通过实机验收。

## 参与贡献

开发验证见[贡献指南](CONTRIBUTING.md)，漏洞请按[安全政策](SECURITY.md)私下报告。
GoldenHoop 使用 Rust 开发，以 [Apache-2.0](LICENSE) 协议开源，提供独立的 API 和 SDK。
