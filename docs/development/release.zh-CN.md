# 发布 GoldenHoop

[English](release.md) · [检查测试结果](verification.zh-CN.md) · [下载和安装](../download.zh-CN.md)

本页供发布维护者使用。要查某个版本是否已经可供用户下载，请在 [GitHub Releases](https://github.com/mark0-cn/GoldenHoop/releases) 查找版本号并核对附件。发起请求、通过验收、公开下载和上传软件仓库分别有各自的运行结果。

<a name="choose-a-version"></a>

## 选择版本号

打开 [Tags](https://github.com/mark0-cn/GoldenHoop/tags) 和[版本记录](../../packaging/releases.json)，再核对工作区版本。新版本必须高于当前工作区版本、所有已发布版本和已下架版本。已有标签不能复用。

| 输入格式 | 谁适合使用 | Git 标签示例 |
| --- | --- | --- |
| `X.Y.Z-alpha.N` | 想尽早试用仍在调整的功能和接口的开发者 | `v0.1.0-alpha.3` |
| `X.Y.Z-beta.N` | 愿意验证功能和兼容性的用户 | `v0.1.0-beta.1` |
| `X.Y.Z-rc.N` | 准备在正式发布前做最后一次验证的团队 | `v0.1.0-rc.1` |
| `X.Y.Z` | 使用正式发布版本的用户 | `v0.1.0` |

同一组主、次、补丁版本号下，顺序为 alpha、beta、rc、正式版。可以跳过中间阶段。前三种在 GitHub 上标记为预发布版。按[语义化版本](https://semver.org/lang/zh-CN/)约定，主版本用于不兼容改动，次版本用于兼容的新功能，补丁版本用于兼容的修复。`0.x` 阶段仍可能调整公开接口。

输入时去掉开头的 `v`，使用十进制数字，去掉多余的前导零。`N` 从 1 开始。字段里不能有空格或 `+build.1` 等构建信息。例如输入 `0.1.0-alpha.3` 时，Rust 使用该版本号，Python 使用 `0.1.0a3`，Git 标签为 `v0.1.0-alpha.3`。

<a name="start-a-release"></a>

## 从主分支发起发布

1. 打开 [Actions → Release](https://github.com/mark0-cn/GoldenHoop/actions/workflows/release-linux.yml)，点 **Run workflow**，选择 `main`。填写 `version`，留空 `stage_run` 和 `nvidia_evidence`。若仅想检查版本号，勾选 **Check the request without releasing**。正式发起时取消勾选。
2. 打开此次请求的摘要。工作流会创建候选分支，同步 Cargo、Python、TypeScript、OpenAPI 版本和发布说明。摘要中的 **Acceptance: release** 链接指向候选提交的验收任务。此后合入主分支的内容留到下一次发布。
3. 验收通过后，工作流将版本号和验收运行 ID 交给主分支上的 **Release**。打开名称包含 **Promote** 的运行记录，检查它是否核对了最初的请求、候选提交和本次验收的安装包。
4. 到发布页核对标签、安装包、校验文件和说明。检查每个已启用的软件仓库的上传结果。打开 [Pages 中文首页](https://mark0-cn.github.io/GoldenHoop/zh/)，确认顶部版本、安装命令和 SDK 版本一致。[开发版](https://mark0-cn.github.io/GoldenHoop/dev/zh/)跟随主分支。

从 `1.0.0` 起，正式版还需要同一候选提交、Kubernetes 安装包和验收轮次的[签名硬件报告（英文）](../kubernetes-gpu.md#signed-evidence-for-release)。预发布版和 `0.x` 正式版的 `nvidia_evidence` 留空。

<a name="resume-or-rehearse-without-starting-another-acceptance"></a>

## 已通过验收，如何继续发布？

先确认已有的 **Promote** 任务是否还在运行。如果验收通过后没有发起发布，打开 **Acceptance: release**。地址中 `/actions/runs/` 后的数字就是要填入 `stage_run` 的运行 ID。注意区分原请求的 ID、单个任务的 ID 和重试次数。

| 想做的操作 | 在主分支的 Release 中填写 |
| --- | --- |
| 只检查版本和计划写入的信息 | 填 `version`，留空 `stage_run`，勾选 `validate_only`。 |
| 演练一次已经通过验收的发布 | 填相同的 `version` 和该次验收的 `stage_run`，勾选 `validate_only`。演练只核对记录和文件。 |
| 发布已通过验收的版本 | 填同一组 `version` 和 `stage_run`，取消勾选 `validate_only`。工作流使用原来验收通过的文件。 |

要继续发布，必须还能获取原候选提交和通过验收的完整文件。如果本轮验收失败，请按下面的故障处理步骤重新发起。

<a name="publish-to-package-registries"></a>

## 设置软件仓库

只为要使用的仓库开启自动发布。GitHub 公开下载后，各任务会验证标签、签名清单和文件，再上传。

| 目标 | 仓库变量 | 还要准备什么 |
| --- | --- | --- |
| Docker Hub | `DOCKERHUB_PUBLISH=true` | `DOCKERHUB_NAMESPACE`、`DOCKERHUB_USERNAME` 和 `DOCKERHUB_TOKEN`。 |
| PyPI | `PYPI_PUBLISH=true` | 为 `mark0-cn/GoldenHoop` 的 `publish-python.yml`、环境 `pypi` 配置信任发布。 |
| crates.io | `CRATES_IO_PUBLISH=true` | 能发布四个 SDK 包的 `CARGO_REGISTRY_TOKEN`。首次发布还需有创建包的权限。 |
| npm | `NPM_PUBLISH=true` | 为 `@goldenhoop/client` 配置[可信发布者](https://docs.npmjs.com/trusted-publishers/)，指定本仓库、`release-linux.yml`、`npm` 环境和发布权限。 |

含 Docker 启动脚本和 Compose 文件的版本使用两个镜像标签。`server-vX.Y.Z` 用于启动服务，`vX.Y.Z` 是沙箱内的 Agent。预发布时两者都带版本后缀。安装服务请使用 [Compose 步骤](../quickstart.zh-CN.md#docker-compose)。

npm 通过 OIDC 上传已验证的压缩包。预发布版标为 `next`，正式版标为 `latest`。上传后核对公开仓库的 SHA-512。相同版本已存在时，文件一致才可继续。Docker Hub 遇到标签冲突也会停止。

<a name="retry-a-failed-release"></a>

## 发布中断后从哪里重试？

| 停在哪一步 | 处理方法 |
| --- | --- |
| 候选版本验收失败 | 修复问题，等失败候选清理完成，再从 `main` 发起新的 Release。原版本号仍符合规则且未创建标签时才可复用。 |
| 验收通过，后续任务没有启动 | 按上文核对运行 ID，使用原版本和 `stage_run` 继续。 |
| 校验、打标签或上传附件失败 | 修正原因，在原来的 **Promote** 中重跑失败任务。已有标签或草稿必须对应受测提交。保留原标签指向。 |
| GitHub 已发布，Docker Hub、crates.io 或 npm 上传失败 | 修复目标仓库配置，回到原发布任务，只重跑失败的上传步骤。 |
| PyPI 上传失败 | 若工作流未启动，重跑 **Start PyPI trusted publishing**。若已启动，打开 **Publish the accepted Python SDK** 并重跑失败任务。 |

<a name="what-release-acceptance-verifies"></a>

## 核对发布文件和验收报告

在空目录下载对应版本的清单和清单列出的全部文件。准备支持 `attestation verify` 的 GitHub CLI、jq 和 GNU sha256sum。在 Bash 中依次执行以下命令。签名验证失败时先停止，核对仓库、发布任务和审核提交。文件校验失败时重新下载对应文件。

```sh
approval=$(jq -r .approval_commit GOLDENHOOP-RELEASE.json)
gh attestation verify GOLDENHOOP-RELEASE.json --repo mark0-cn/GoldenHoop \
  --signer-workflow mark0-cn/GoldenHoop/.github/workflows/release-linux.yml \
  --signer-digest "$approval" --source-ref refs/heads/main --source-digest "$approval"
jq -r '.files | to_entries[] | "\(.value.sha256)  \(.key)"' GOLDENHOOP-RELEASE.json |
  sha256sum --strict --check -
```

`approval_commit` 是负责签名的主分支提交。`source_commit` 是实际构建和测试的候选提交。将本地标签解析到的提交与清单和 `release-acceptance-report.json` 中的 `source_commit` 比较。单独检查某个文件时，使用相同的签名工作流和审核提交，为 `gh attestation verify` 增加 `--predicate-type https://github.com/mark0-cn/GoldenHoop/attestations/release-acceptance/v1`。

格式 6 提供 Linux 安装包、两个 Docker 镜像归档、启动脚本、Compose 文件、SDK、SPDX 软件清单和签名发布清单。还包含单文件向导 `goldenhoop-install-linux-amd64`、TypeScript 包 `goldenhoop-client-VERSION.tgz` 和 Helm Chart `goldenhoop-VERSION.tgz`。向导内嵌通过测试的 Shell 安装脚本。

发布时逐项核对以下结果。最终报告应显示 `result: passed`，失败列表为空，两个安装包的校验值与本次验收相同。

| 项目 | 怎样确认 |
| --- | --- |
| [全新单机安装](../single-host-installation.zh-CN.md) | 在干净的 Linux 主机上启动服务、验证登录、执行命令、保留文件，并检查重启后的沙箱清理。重新载入保存的镜像，用随包 Compose 文件复测。 |
| SDK 兼容性 | 用 Python wheel、四个 Rust 包和 Node.js 22 离线安装的 TypeScript 包运行任务。对照上一版可用的 SDK 复测，记录基准提交。TypeScript 还要验证文件、事件重放、取消和资源释放。 |
| [集群安装](../kubernetes-installation.zh-CN.md) | 用同一归档在四个全新集群上验证 gVisor、gVisor CSI、Kata QEMU 和原生 Firecracker。检查 PostgreSQL、S3、权限、实际执行和原资源清理。 |
| 安装向导 | 四次联网和七次断网安装都成功。两版 Ubuntu 均验证 Docker Hub 不可用时的存储导入。22.04 还要复现 beta.4 中断并完成续装。核对每份报告的运行 ID、轮次、实际任务和清理状态。K3s 还要核对 Chart 校验值、故障切换与回退结果。 |
| [单机升级](../single-host-upgrade.zh-CN.md) | 使用有数据的旧版本验证升级和允许范围内的回退。核对配置、标识、保留文件和卷数据。检查中断后能否恢复，以及旧请求是否被拒绝。 |
| [Firecracker 服务](../firecracker-installation.zh-CN.md) | 检查 `firecracker-installed-native-volumes` 中管理进程恢复后的原虚拟机、挂载和读写结果。再看 `firecracker-installed-supervisor-upgrade`，确认新进程读到原数据、旧请求被拒绝，且旧资源全部释放。 |
| [性能](../lifecycle-benchmark.zh-CN.md)和[支持范围](../runtime-capabilities.zh-CN.md) | 记录硬件、运行环境、缓存、并发和样本量，分别核对收到请求、可执行命令、任务完成、资源释放的时间与失败次数。只将实际通过的配置列为已验证。 |

最终发布使用验收过的原文件。发布任务在公开草稿前和公开后都会读回附件，复核大小和校验值。
