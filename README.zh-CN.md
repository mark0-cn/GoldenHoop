# GoldenHoop

[English](README.md) · [快速开始](docs/quickstart.zh-CN.md) · [文档](docs/README.md) · [发布版本](https://github.com/mark0-cn/GoldenHoop/releases)

GoldenHoop 是一个可自托管的 AI Agent 沙箱。它给 Agent 分配独立的 Linux
工作环境，让 Agent 通过 HTTP API、命令行或 Rust／Python SDK 执行命令、读写文件。

每个沙箱都可以设置资源上限和有效期。默认配置下，沙箱没有网络访问权限。
实际可用功能取决于所选运行时及其配置。

## 跑第一条命令

按[快速开始](docs/quickstart.zh-CN.md)启动本机 Docker 演示。服务启动后，
创建一个沙箱、执行命令，再删除它：

```bash
sandbox_id=$(goldenhoop create --profile local-runc-dev --image debian:bookworm-slim --ttl 300 | jq -er '.sandbox.id')
goldenhoop exec "$sandbox_id" -- /bin/echo 'Hello from GoldenHoop'
goldenhoop delete "$sandbox_id"
```

命令会输出 `Hello from GoldenHoop`。Docker 开发模式用于运行本机的可信任务。

## 部署 GoldenHoop

- **单台 Linux 主机**：[使用 Docker 和 gVisor 安装](docs/single-host-installation.md)，或在支持 KVM 的主机上[部署 Firecracker](docs/firecracker-installation.md)。
- **集群**：[部署到 Kubernetes](docs/kubernetes-installation.md)。已验证的 gVisor、Kata 和 Firecracker 配置见[运行时能力表](docs/runtime-capabilities.md)。
- **已有 GoldenHoop 服务**：查看 [Python、Rust 和命令行示例](docs/clients.md)或 [HTTP API](docs/control.md#rest-surface)。

当前[发布版](https://github.com/mark0-cn/GoldenHoop/releases/tag/v0.1.0-alpha.1)
是面向 Linux x86-64 执行主机的 Alpha 版本。**NVIDIA GPU 实机尚未验收。**

## 参与贡献

开发验证见[贡献指南](CONTRIBUTING.md)，漏洞请按[安全政策](SECURITY.md)私下报告。
GoldenHoop 使用 Rust 开发，以 [Apache-2.0](LICENSE) 协议开源，提供独立的 API 和 SDK。
