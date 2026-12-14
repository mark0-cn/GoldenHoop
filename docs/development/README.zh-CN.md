# 参与 GoldenHoop 开发

[English](README.md) · [中文手册](../README.zh-CN.md) · [贡献指南](../../CONTRIBUTING.md)

如果你要安装或使用沙箱，从[第一次使用](../getting-started.zh-CN.md)开始。准备修改代码时，先看[系统架构](../design.zh-CN.md)，再根据要改的功能选择下一篇。

| 想了解什么 | 从哪里开始 |
| --- | --- |
| 请求怎样执行，服务重启后怎样继续 | [请求与恢复](control-flow.zh-CN.md) |
| 沙箱在哪台机器上运行、怎样启动和停止 | [运行环境的实现](runtime-internals.zh-CN.md) |
| 虚拟机怎样恢复、节点怎样选择 | [Firecracker 启动和恢复](firecracker.zh-CN.md) · [集群虚拟机](../kubernetes-firecracker.zh-CN.md) · [Pod 调度](../kubernetes-reservation.zh-CN.md) |
| 命令、终端和代码怎样在沙箱里运行 | [任务执行与恢复](workloads.zh-CN.md) · [沙箱内的 Agent](../agent.zh-CN.md) |
| 如何限制网络访问，怎样使用凭据 | [网络与凭据](network.zh-CN.md) |
| 文件、快照和模板在哪里保存 | [存储与模板](storage.zh-CN.md) |
| 数据库或节点重启后怎样恢复工作 | [服务数据](../store.zh-CN.md) · [卷挂载与释放](../kubernetes-managed-volumes.zh-CN.md) |
| 怎样准备镜像和验证模板 | [准备镜像](../image-preparation.zh-CN.md) · [启动用的磁盘镜像](../native-images.zh-CN.md) · [模板分配](../template-allocations.zh-CN.md) |
| 怎样修改手册与示例 | [文档写作规范](writing.zh-CN.md) |
| 怎样在本地验证、提交检查和发布版本 | [验证指南](verification.zh-CN.md) · [发布手册](release.zh-CN.md) |

查看[开发进度](../progress.zh-CN.md)和[发布条件](../roadmap.zh-CN.md)。需要复现性能数据时，参阅[单机性能测试](../lifecycle-benchmark.zh-CN.md)。
