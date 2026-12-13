# GoldenHoop 用户手册

[English](README.md) · [下载](download.zh-CN.md) · [遇到问题](troubleshooting.zh-CN.md)

GoldenHoop 让程序在独立的 Linux 环境里运行。你可以在网页上操作，也可以通过代码给 AI 助手分配工作区。

## 快速开始

| 我现在想做什么？ | 下一步 |
| --- | --- |
| 第一次安装，在网页里跑一条命令 | [安装单机沙箱](getting-started.zh-CN.md#install) → [打开控制台](getting-started.zh-CN.md#console) → [创建、使用和删除沙箱](getting-started.zh-CN.md#first-sandbox) |
| 已有服务地址和令牌 | [打开控制台](getting-started.zh-CN.md#console) 或 [在程序里接入](clients.zh-CN.md) |
| 想从 Windows 远程操作一台 Linux 桌面 | [连接桌面，休眠后继续工作](desktop.zh-CN.md) |
| 想看已经安装的服务，或者需要升级 | [打开管理中心](operations.zh-CN.md#manage) |
| 出现报错，或者菜单和手册不同 | [按现象排查](troubleshooting.zh-CN.md) |

<a name="部署"></a>

## 安装与部署

- **单机** · [检查服务器条件](interactive-installation.zh-CN.md#requirements) · [安装单机沙箱](interactive-installation.zh-CN.md#single-host) · [安装可休眠桌面](interactive-installation.zh-CN.md#desktop)
- **集群** · [新建 K3s](interactive-installation.zh-CN.md#cluster) · [接入已有 Kubernetes](interactive-installation.zh-CN.md#existing-cluster) · [添加工作节点](interactive-installation.zh-CN.md#join-node) · [同时安装单机和集群](interactive-installation.zh-CN.md#both)
- **特殊环境** · [离线安装](interactive-installation.zh-CN.md#offline) · [自选组件](interactive-installation.zh-CN.md#custom) · [批量安装](interactive-installation.zh-CN.md#batch)
- **手动配置** · [选择运行时](choose-runtime.zh-CN.md) · [单机 systemd](single-host-installation.zh-CN.md) · [集群组件](kubernetes-installation.zh-CN.md) · [Helm 部署](helm.zh-CN.md) · [多台服务器分担任务](fleet.zh-CN.md)

<a name="保留任务结果"></a>

## 使用沙箱

- [运行命令和下载文件](getting-started.zh-CN.md#first-sandbox) · [连续运行多段 Python](clients.zh-CN.md#python-code-contexts) · [终端会话](sessions.zh-CN.md) · [查看更多例子](examples.zh-CN.md)
- [删除沙箱后保留文件](artifacts.zh-CN.md) · [从相同的初始文件启动多份沙箱](public-snapshot-api.zh-CN.md) · [让原来的命令接着运行](public-snapshot-restoration.zh-CN.md)
- [准备常用软件模板](agent-workspaces.zh-CN.md#准备环境模板) · [发布环境模板](template-management.zh-CN.md) · [预览沙箱中的网页](agent-workspaces.zh-CN.md#preview) · [设置网络访问范围](network-policy.zh-CN.md)
- [挂载持久数据卷](managed-volumes.zh-CN.md) · [批量创建沙箱](sandbox-batches.zh-CN.md) · [提前准备一批可用沙箱](sandbox-pools.zh-CN.md)

## 使用云桌面

[从 Windows 连接](desktop.zh-CN.md#windows) · [使用鼠标和键盘](desktop.zh-CN.md#controls) · [允许桌面联网](agent-workspaces.zh-CN.md#桌面联网和浏览器) · [休眠和恢复](desktop.zh-CN.md#resume) · [录像与回放](desktop.zh-CN.md#replay)

<a name="接入已有服务"></a>

## 接入 AI 助手和应用

- [配置 MCP](agent-workspaces.zh-CN.md#接入-mcp) · [批量评测](agent-workspaces.zh-CN.md#批量评测) · [断线后找回执行结果](clients.zh-CN.md#outcomes-retries-and-observation)
- [Python](quickstart.zh-CN.md) · [Rust](quickstart-rust.zh-CN.md) · [TypeScript](agent-workspaces.zh-CN.md#typescript) · [命令行](clients.zh-CN.md#cli) · [HTTP](clients.zh-CN.md#http) · [API 参考](api-reference.zh-CN.md) · [接口调用步骤](control.zh-CN.md)

<a name="参考与维护"></a>

## 管理与维护

- [查地址和重启服务](operations.zh-CN.md#manage) · [分发和撤销密钥](operations.zh-CN.md#tokens) · [调整配额](operations.zh-CN.md#quota) · [维护工作节点](operations.zh-CN.md#nodes)
- [监控容量和服务状态](operations.zh-CN.md#monitoring) · [诊断与告警](diagnostics.zh-CN.md) · [备份和恢复演练](operations.zh-CN.md#backup) · [升级和回退](operations.zh-CN.md#upgrade) · [卸载](operations.zh-CN.md#remove)

## 常见问题

[控制台打不开](troubleshooting.zh-CN.md#connection) · [沙箱创建失败](troubleshooting.zh-CN.md#runtime) · [桌面连接失败](troubleshooting.zh-CN.md#desktop) · [集群任务失败](troubleshooting.zh-CN.md#cluster) · [删除后名额没恢复](troubleshooting.zh-CN.md#cleanup) · [查看日志](troubleshooting.zh-CN.md#logs)

<a name="系统架构"></a>

## 开发者文档

[系统架构](design.zh-CN.md) · [OpenAPI 文件](../spec/domain.openapi.json) · [性能基准](performance.zh-CN.md) · [运行时能力表](runtime-capabilities.zh-CN.md) · [开发和发布流程](development/README.zh-CN.md) · [GitHub Releases](https://github.com/mark0-cn/GoldenHoop/releases)
