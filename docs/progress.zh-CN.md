# 哪些功能已经验证过？

[English](progress.md) · [部署前检查支持的功能](runtime-capabilities.zh-CN.md) · [查看发布计划](roadmap.zh-CN.md)

准备安装时，先在[发布页](https://github.com/mark0-cn/GoldenHoop/releases)找到你的版本，查看随包提供的说明和验证结果。如果已经有服务地址，可以用 `goldenhoop profiles` 查看这台服务器当前提供的运行环境。

## 如何查一次改动的测试结果

- **正在评审的改动**。打开对应的拉取请求（PR），进入 **Checks**，查看 **GoldenHoop PR gate**。展开失败的任务，可以看到停在哪一步。
- **主分支**。在 [Acceptance](https://github.com/mark0-cn/GoldenHoop/actions/workflows/stage-acceptance.yml) 中查找 **Daily regression**，核对运行时使用的提交。每日检查覆盖运行环境、集群、安装包和安装过程。
- **某个发布版本**。从发布页下载 `GOLDENHOOP-RELEASE.json`，按[发布手册](development/release.zh-CN.md#what-release-acceptance-verifies)核对源码版本、安装包和验收记录。早期 Alpha 安装包已下架。

## 过去的测试覆盖了什么

下表用于追溯各阶段首次验证的范围。当前版本的部署条件以所用版本的手册为准。

| 阶段 | 当时验证过的环境和任务 |
| --- | --- |
| [M3 单机](https://github.com/mark0-cn/GoldenHoop/blob/dd52799debc599c98d040f22080080a898cf4158/docs/evidence/m3-native-45839996451-archive.json) | 在 Linux 上测试 Docker 的可信开发模式、gVisor、网络访问限制、凭据和兼容 S3 的存储。 |
| [M4 虚拟机](https://github.com/mark0-cn/GoldenHoop/blob/dd52799debc599c98d040f22080080a898cf4158/docs/evidence/m4-stage-46451195398-report.json) | 在 KVM 上运行 Firecracker，验证镜像、快照、模板、卷和异常恢复，同时复测已有单机功能。 |
| [M5 集群](../tests/fixtures/milestone-receipts/m5-stage-46636319506-verified.json) | 在 Kubernetes 上验证指定配置下的 gVisor、Kata 和 Firecracker，检查任务执行和资源释放。 |
| [M6 安装和升级](https://github.com/mark0-cn/GoldenHoop/actions/runs/46806726710) | 对当时的 Alpha 2 候选版本执行全新安装、升级和 SDK 兼容性测试。 |

稳定版从 `1.0.0` 起还须通过 NVIDIA 实机验收，该项尚待完成。可以继续查看[各阶段测试报告](development/verification.zh-CN.md#retained-acceptance-by-milestone)和[早期开发日志](https://github.com/mark0-cn/GoldenHoop/blob/58dfad8ad6e9c6534d7e318b14255edef8170556/docs/progress.md)。
