# GoldenHoop

使用 Rust 实现的 Agent 沙箱平台：统一运行时接口、显式能力声明、独立 API，以及可审查的执行证据。

M0–M6 已在实测 Linux 配置下通过[阶段检查](docs/roadmap.md)，包括本地 Docker、Firecracker/KVM、Kubernetes 上的 gVisor、Kata 与 Firecracker，以及安装包的部署和升级。已验证的功能范围见[运行时能力矩阵](docs/runtime-capabilities.md)。

**NVIDIA GPU 实机尚未验收。** Kubernetes GPU 实现合入 `main` 供验证；[v1.0 稳定版发布](docs/m6-release-gate.md)仍须提供签名的实机验收报告。

[Firecracker 本地运行时](docs/m4-delivery.md)须显式启用，并在真实部署探测通过后才发布相应能力。[M4 验收报告](docs/evidence/m4-stage-46451195398-report.json)记录了本地 KVM、来宾执行、恢复、镜像、快照、模板及原资源回收的验证范围。

[公开原生模板启动](docs/template-startup.md)已在 a2ce7f7 通过 19 组实际 KVM 验收及 1079 项 Rust、86 项 SDK CI 检查，并合入主分支。覆盖原执行身份、失败／取消／绝对过期、普通任务并行、未确认启动恢复、源数据与 pin 回收后的独立实例，以及保留原内存状态的延续、强杀恢复和失败回收；16 个 VM 代际及相关引用、磁盘和检查点全部确认回收。每次部署仍须通过当前独立任务和完整启动配置探测，才能声明 TemplateStartup。

项目面向个人或小团队自托管，Linux x86_64 执行端优先，提供 Rust 与 Python SDK。默认断网，分阶段实现和提交。

详见 [设计](docs/design.md)、[路线图](docs/roadmap.md) 和 [实现进度](docs/progress.md)。

启动方式见 [API 与 worker](docs/control.md)。

调用方式见 [Rust/Python SDK 与 CLI](docs/clients.md)。

资源采样与退出信息见 [运行诊断](docs/diagnostics.md)。

制品保留、下载、恢复与清理语义见 [制品说明](docs/artifacts.md)。

持久 shell、真实 PTY、终端重连与输入确认见 [会话说明](docs/sessions.md)，其公开接口和四个客户端已通过实际 runc/gVisor 与 S3 兼容后端 CI。Python 代码上下文现已接入持久化公开 API、Rust SDK、Python 同步／异步 SDK 和 CLI，公开调用和四个客户端已通过实际 runc/gVisor 与 S3 兼容后端 CI，并验证重启恢复和清理。启用时须显式配置缓存的内核探测镜像。[隔离子沙箱](docs/isolated-sessions.md)已通过实际运行时与客户端契约；各语言能力仍须显式配置并通过实际部署探测，语义见 [代码上下文](docs/code-contexts.md)。

网络与凭证启用方式见 [M3 交付](docs/m3-delivery.md)。默认不发布网络与凭证注入能力；管理员配置后仍须通过真实部署探测并确认探测资源回收。[验收汇总](docs/evidence/m3-stage-acceptance-final-summary.json)记录本次准确范围与清理例外。
