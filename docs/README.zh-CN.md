# GoldenHoop 中文文档

[English](README.md)

## 快速开始

第一次试用，在 Linux x86-64 主机[下载预编译程序并拉取 Docker agent 镜像](quickstart.zh-CN.md#start-local-service)。选 [Rust](quickstart-rust.zh-CN.md)
或 [Python / CLI](quickstart.zh-CN.md)，跑完后确认沙箱已回收。[场景示例](examples.zh-CN.md)介绍一次性任务、保留产物和 Python 会话。

## 接入已有服务

向管理员取得服务 URL 和 API 令牌。客户端可以使用本机回环 HTTP 地址或远程 HTTPS 地址；
把地址和令牌分别放进 `GOLDENHOOP_ENDPOINT`、`GOLDENHOOP_API_TOKEN`，不要把令牌写入示例源码。

1. 用 pip 安装 [PyPI 上的 Python SDK](https://pypi.org/project/goldenhoop/)，或用 Cargo 添加 [crates.io 上的 Rust SDK](https://crates.io/crates/goldenhoop-client)，版本与服务匹配。也可用主机包里的 CLI，或直接调用 HTTP。见[客户端指南（英文）](clients.md)。
2. 用 `goldenhoop profiles` 查看服务提供的 profile，选择显示 `available` 的运行时，并使用管理员批准的镜像。

## 部署

从[运行时选型](choose-runtime.zh-CN.md)开始，选择单机 Docker、原生 Firecracker 或 Kubernetes。
各安装指南都有验证和排错步骤。[运行时能力和测试平台（英文）](runtime-capabilities.md)列出了可选能力的适用条件。

## 系统架构

[阅读开发者架构指南](design.zh-CN.md)：从一次沙箱请求了解各组件的分工，并找到对应的 Rust crate。

## 参考与维护

- [性能基准](performance.zh-CN.md)：查看单机沙箱的启动延迟、任务吞吐和 CPU 火焰图。
- [HTTP 接口（英文）](control.md#rest-surface) · [OpenAPI 描述](../spec/domain.openapi.json)
- [开发与维护（英文）](development/README.md) · [GitHub Releases](https://github.com/mark0-cn/GoldenHoop/releases)
