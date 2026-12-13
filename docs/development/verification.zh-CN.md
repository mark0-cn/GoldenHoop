# 怎样检查一次改动是否通过测试

[English](verification.md) · [参与开发](README.zh-CN.md) · [发布版本](release.zh-CN.md)

<a name="choose-a-ci-run"></a>
<a name="how-checks-run"></a>

## 去哪里看结果

| 想确认的事 | 在 GitHub 上打开 |
| --- | --- |
| 我的改动能合并吗？ | 在拉取请求（PR）的 **Checks** 里看 **GoldenHoop PR gate**。失败时，点进去可以看到对应的任务和步骤。 |
| 这次修改的手册上线了吗？ | 在 **Actions → Checks and documentation** 找到合并后的提交。先看 **Verify merged PR gate**，再看 **Deploy documentation**。 |
| 为什么选了这些测试？ | 打开 PR 的 **Documentation and change scope**。涉及运行环境的改动，继续看 **Affected checks → Select cases → Build the test matrix**。 |
| 主分支能通过完整测试吗？ | **Acceptance → Daily regression** 每天按 UTC 18:19（北京时间次日 02:19）计划执行。先核对实际测试的提交。 |
| 候选安装包可以发布吗？ | 从 [Release](release.zh-CN.md#start-a-release) 的摘要进入 **Acceptance: release**。候选版本验收、GitHub 发布和各软件仓库上传分别记录结果。 |
| 自动更新为什么停了？ | 打开 **Merge eligible Dependabot updates → review**，再检查依赖更新 PR 的 **Checks**。 |

<a name="read-a-pr-check"></a>

## 为什么有些检查跳过了？

CI 根据改动选取测试，同一个用例只运行一次。同一 PR 推送新提交后，旧任务会取消。合并后如果需要发布文档，GitHub 会重新构建站点并核对 PR 的结果。

| 修改内容 | 应当看到的检查 |
| --- | --- |
| 仅修改根目录的 README | 文档检查。`Affected checks` 可以显示跳过。 |
| 调整快速开始的文字或首页样式 | 文档检查和网站构建。 |
| 修改快速开始引用的命令、示例、依赖清单或预期输出 | 还会在 Linux 上用 Docker 运行 `host-quickstart`，核对运行结果。 |
| 修改 `crates/core/src/lib.rs` | 文档、`rust-linux` 和 `rust-windows`。 |
| 修改 `crates/firecracker/src/lib.rs` | 还会运行 `kvm-prerequisites` 和 `kvm-core`。 |
| 修改测试目录或多项测试共用的执行脚本 | 按影响范围运行完整检查，包括打包和安装。工作流变更还会检查语法。 |

遇到失败，先找第一个报错的步骤。安装或运行测试失败时，摘要会尽可能列出出错阶段、异常类型和资源清理结果。如果显示清理结果未知，应继续查原任务的日志和资源状态。

- 需要改代码时，直接推送修复。
- 同一提交遇到临时故障时，可以[只重跑失败的任务](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/re-run-workflows-and-jobs)。PR 全量检查和每日回归采用本次运行中每个用例最后一次实际执行的结果。缺少报告、下载已过期或重试失败都会阻止通过。
- 发布验收需要同一次尝试的完整结果。按[发布失败后的处理步骤](release.zh-CN.md#retry-a-failed-release)操作。

<a name="run-the-quickstart-from-source"></a>

## 在自己的测试服务器上运行入门示例

准备一台 Ubuntu 24.04 x86-64 测试机，安装 Docker、Bash、curl、jq、OpenSSL、Python 3.11 以上版本（含 venv）、rustup 和 C 编译工具。确认端口 18080 空闲，在仓库根目录运行下列命令。

```sh
python3 -B scripts/check.py source-quickstart
```

脚本会从当前提交编译服务、命令行工具、沙箱内的 Agent 和 SDK，运行 Python、Rust 和命令行示例，并检查清理结果。若要使用已发布版本的程序、Agent 和 SDK，在同一台测试机运行 `python3 -B scripts/check.py published-quickstart`。

<a name="before-running-real-backend-checks"></a>

## 运行单机或集群测试前

先查看 PR 选中的用例，使用对应的测试脚本。核对 Docker 正在连接哪台主机。涉及 Kubernetes 时，给临时测试集群使用独立的 kubeconfig，核对集群和命名空间。安装、升级或修改主机配置的测试应在 CI 或获准使用的测试机上执行。当前环境无法运行的项目要标明原因和待验证范围。

<a name="add-or-change-a-ci-case"></a>

## 新增或修改测试

1. 先看现有用例能否覆盖这次变化。确实需要加用例时，在[测试目录](../../scripts/ci_cases.json)登记任务 ID、输入和阶段。
2. 如果代码路径会影响测试选择，更新[选择规则](../../scripts/ci_plan.py)。把新建的顶层 `tests/test_*.py` 登记到[检查脚本](../../scripts/check.py)，注明独立运行时的入口和依赖。
3. 在仓库根目录运行以下命令。目标分支有变化时，将 `origin/main` 改为该分支。

```sh
python -B tests/test_ci_plan.py
python -B scripts/check.py scope "$(git rev-parse origin/main)" "$(git rev-parse HEAD)"
```

文档检查还会核对测试登记、OpenAPI 兼容性和自动生成的 SDK 类型。只修改 TypeScript SDK 时，直接在范围检查中构建并运行测试。在本机可以运行 `python -B scripts/check.py typescript`，依赖会装进临时目录。

<a name="what-ci-caches"></a>
<a name="timing-and-cache-statistics"></a>

## 查找耗时和下载问题

**Select cases** 汇总最近五次只执行一轮的完整每日检查。对比实际耗时、各运行器累计用时和最长启动等待。等待时间包括等前置任务完成。矩阵优先安排以往耗时较长的任务。**Verify selected checks and acceptance reports** 显示 Cargo 和工具缓存命中情况。

若卡在准备环境的阶段，可以先查提供文件的任务。

| 文件 | 检查方法 |
| --- | --- |
| Maven 依赖和 Agent 镜像 | 查看 **Prepare shared Maven dependencies and agent**，核对本次运行生成的文件 ID 和校验值。 |
| Rust 依赖、kind、gVisor、CNI | Rust 缓存取决于平台、编译器、依赖、构建配置和目标。工具下载后还要对照[固定校验值](../../.github/actions/ci-tool-archive/pins.txt)。 |
| 网络测试和 Kubernetes 测试程序 | 路由和流量测试共用主机程序。Kubernetes 的 gVisor 测试共用编译结果，安装测试则使用本次候选包里的程序。 |
| Firecracker 程序、内核和根文件系统 | 确认来自同一次运行。各项测试单独启动虚拟机，桌面另用专用镜像。 |

重跑时可以沿用同次运行中已经核对过的输入文件 ID。验收报告、运行中的沙箱和待发布安装包都需要本次运行的实际结果。

## 依赖更新由谁合并？

Dependabot 按周归并 Cargo、Rust 工具链、Python、npm、GitHub Actions 和镜像依赖。安全更新也可能单独提交。常规检查通过后，工作流会核对机器人签名和改动范围。只含能识别的次版本、补丁或镜像摘要更新时，可以自动合并受测的提交。遇到大版本更新、维护者变化、权限或命令变更，以及无法识别的改动，整份 PR 留给维护者审查。

<a name="what-makes-a-run-acceptable"></a>
<a name="what-acceptance-covers"></a>

## 验收时要核对什么？

记录提交、系统、运行环境和镜像版本、输入、预期结果、实际结果及清理状态。对各类运行环境都要实际创建沙箱、执行命令、读写文件，再检查到期和删除。失败、未确认、环境不可用和功能不支持要分别记录。

每日检查覆盖真实运行、网络、存储、KVM、恢复和集群任务。发布时，还要用同一候选包验证安装、升级、性能和 SDK 兼容性。安装包先在四台联网、七台断网的独立虚拟机上接受测试。十一项全部通过后才会生成最终报告。逐项核对任务、运行次数、源代码、实际工作负载和清理结果。集群测试还会安装包里的 Helm Chart，检查故障切换和回退。

<a name="retained-acceptance-by-milestone"></a>

## 各阶段的历史报告

| 阶段 | 当时验证的范围 | 记录 |
| --- | --- | --- |
| M3 | Linux 下的 Docker 可信开发模式、gVisor、网络、凭据和 S3。7 项任务、63 份报告。 | [运行记录](https://github.com/mark0-cn/GoldenHoop/actions/runs/45839996451) · [报告](https://github.com/mark0-cn/GoldenHoop/blob/dd52799debc599c98d040f22080080a898cf4158/docs/evidence/m3-native-45839996451-archive.json) · [摘要](https://github.com/mark0-cn/GoldenHoop/blob/dd52799debc599c98d040f22080080a898cf4158/docs/evidence/m3-stage-acceptance-final-summary.json) |
| M4 | KVM、镜像、快照、模板和卷恢复，以及先前通过的单机项目。28 项任务、91 份报告。 | [汇总报告](https://github.com/mark0-cn/GoldenHoop/blob/dd52799debc599c98d040f22080080a898cf4158/docs/evidence/m4-stage-46451195398-report.json) · [校验脚本](../../tests/m4_stage_report.py) |
| M5 | Kubernetes 的 gVisor、CSI、Kata QEMU 和 Firecracker 节点执行。 | [已验证的报告](../../tests/fixtures/milestone-receipts/m5-stage-46636319506-verified.json) · [校验脚本](../../tests/m5_stage_report.py) |
| M6 | Alpha 2 的安装包、安装、升级、SDK 兼容性和性能。 | [历史运行记录](https://github.com/mark0-cn/GoldenHoop/actions/runs/46806726710) |

完整范围见[发布条件](../roadmap.zh-CN.md)。安装时请按[支持的功能](../runtime-capabilities.zh-CN.md)检查具体机器。原始测试报告保留在 Actions 中，只有测试代码直接读取的数据文件才放进仓库。
