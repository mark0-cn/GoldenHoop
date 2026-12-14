# 下载 GoldenHoop

[English](download.md) · [首次使用](getting-started.zh-CN.md) · [全部版本](https://github.com/mark0-cn/GoldenHoop/releases)

首次在 Linux x86-64 上部署，先运行下面的安装向导。已经拿到 API 地址和令牌，可以直接[接入已有服务](clients.zh-CN.md)。

<a name="installer"></a>

## 启动安装向导

在安装主机上进入一个空目录，将整段命令粘贴到 Bash。命令会下载 [v0.1.0-beta.5](https://github.com/mark0-cn/GoldenHoop/releases/tag/v0.1.0-beta.5) 的安装脚本，用同版 SHA-256 清单校验，通过后打开菜单。

<!-- snippet:include install-release -->
```bash
release_tag=v0.1.0-beta.5
(
  set -euo pipefail
  base="https://github.com/mark0-cn/GoldenHoop/releases/download/$release_tag"
  sums=$(mktemp)
  trap 'rm -f -- "$sums"' EXIT
  fetch=(-q -fsSL --proto '=https' --proto-redir '=https' --http1.1
         --connect-timeout 12 --speed-limit 1 --speed-time 45 --retry 5 --retry-all-errors)
  curl "${fetch[@]}" "$base/goldenhoop-install.sh" -o goldenhoop-install.sh
  curl "${fetch[@]}" "$base/SHA256SUMS" -o "$sums"
  awk '$2 == "goldenhoop-install.sh" {print; n++} END {exit n != 1}' "$sums" |
    sha256sum --strict -c -
  sudo bash goldenhoop-install.sh
)
```
<!-- /snippet -->

已发布的 beta.5 使用中文向导。要试用语言切换和断点续传，请先[获取开发版](#development)，再查看[下载设置](interactive-installation.zh-CN.md#downloads)。 <!-- historical-release -->

在新服务器的交互终端上，选 **1 单机沙箱**、**2 可休眠桌面**、**3 Kubernetes 集群**、**4 单机和集群同时安装**或 **5 自定义安装**。还没有 Kubernetes 时，选 **3**，再选 **1** 在本机安装 K3s，或选 **2** 搭建多机集群。

旧版 v0.1.0-beta.3 的 **6** 只接入已有集群。如果需要新建 K3s，请重新下载上面的向导。 <!-- historical-release -->

安装前请[核对主机条件](interactive-installation.zh-CN.md#start-installer)。安装完成后，可以[在控制台运行第一个沙箱](getting-started.zh-CN.md#first-sandbox)，也可以[读取连接信息](quickstart.zh-CN.md#managed-service)并运行 Python 或 Rust 示例。

<a name="assets"></a>

## 选择下载文件

请从[同一版发布页](https://github.com/mark0-cn/GoldenHoop/releases/tag/v0.1.0-beta.5)获取文件。在线安装时，向导会按选择下载组件。

| 目标 | 需要的文件 |
| --- | --- |
| 打开安装向导 | [goldenhoop-install.sh](https://github.com/mark0-cn/GoldenHoop/releases/download/v0.1.0-beta.5/goldenhoop-install.sh) 和 [SHA256SUMS](https://github.com/mark0-cn/GoldenHoop/releases/download/v0.1.0-beta.5/SHA256SUMS) |
| 在断网主机安装 | 另下[离线发行包](https://github.com/mark0-cn/GoldenHoop/releases/download/v0.1.0-beta.5/goldenhoop-offline-linux-amd64-0.1.0-beta.5.tar.gz)，按[离线安装](#offline)准备主机依赖。 |
| 手动部署 | 按需选择[主机程序包](quickstart.zh-CN.md#download-release)、[Docker Compose 启动脚本](quickstart.zh-CN.md#docker-compose)、[桌面包](desktop.zh-CN.md)或 [Kubernetes 包](kubernetes-installation.zh-CN.md)。 |
| 应用接入 | 安装同版 [Python SDK](quickstart.zh-CN.md) 或 [Rust SDK](quickstart-rust.zh-CN.md)。TypeScript SDK 请查看对应版本的发布附件。 |
| 核对版本和文件 | [发布清单](https://github.com/mark0-cn/GoldenHoop/releases/download/v0.1.0-beta.5/GOLDENHOOP-RELEASE.json)和[校验值](https://github.com/mark0-cn/GoldenHoop/releases/download/v0.1.0-beta.5/SHA256SUMS) |

<a name="offline"></a>

## 离线安装

将安装脚本、校验清单和离线发行包拷贝到目标主机的同一目录。按部署方式准备操作系统依赖和运行时。如果发布附件包含匹配的 Ubuntu 依赖包，也放在同一目录。保留压缩包原文件，进入该目录后执行以下命令。

<!-- snippet:include install-offline -->
```bash
(
  set -euo pipefail
  offline=goldenhoop-offline-linux-amd64-0.1.0-beta.5.tar.gz
  for file in goldenhoop-install.sh "$offline"; do
    awk -v file="$file" '$2 == file {print; n++} END {exit n != 1}' SHA256SUMS |
      sha256sum --strict -c -
  done
  printf '%s\n' "$PWD/$offline"
  sudo bash goldenhoop-install.sh
)
```
<!-- /snippet -->

选择 **S · 切换在线或离线安装**，输入命令打印的离线包路径，再选择部署方式。使用 v0.1.0-beta.3 时先选 **4** 输入路径，然后选部署方式。 <!-- historical-release -->

<a name="development"></a>

## 试用开发版

要验证尚未发版的改动，可以从源码运行示例，或下载同一次检查生成的测试包。请在独立的测试主机上操作。

**从源码运行示例。** 在 Ubuntu 24.04 x86-64 测试主机上[准备 Docker 和编译工具](development/verification.zh-CN.md#run-the-quickstart-from-source)。下面的命令会编译当前检出的代码，运行 Python、Rust 和 CLI 示例，验证沙箱回收并停止演示服务。

```bash
git clone --depth 1 https://github.com/mark0-cn/GoldenHoop.git
cd GoldenHoop
python3 -B scripts/check.py source-quickstart
```

**在测试主机上安装候选包。** 日常使用优先选[发布版安装向导](#installer)。需要提前试用某一项已审核的改动时，再选候选包。

1. 在 [main 提交记录](https://github.com/mark0-cn/GoldenHoop/commits/main/)中复制目标提交的完整 40 位 SHA。已合并的 PR 请选择合并后的提交。
2. 打开一次成功的[定期完整验收](https://github.com/mark0-cn/GoldenHoop/actions/workflows/stage-acceptance.yml?query=event%3Aschedule)，或已合并 PR 的 **Checks and documentation** 完整验收。在 **Artifacts** 中确认同时有 `release-acceptance-report` 和 `goldenhoop-installers-candidate`，复制运行网址中 `/actions/runs/` 后的数字。常规文档部署不生成安装包。
3. 在已登录 GitHub CLI（`gh`）且装有 `jq` 的主机上进入空目录，运行下面的命令。PR 验收使用临时合并提交，命令会核对它与指定提交的文件树一致，并按验收报告校验脚本和离线包。

<!-- snippet:include install-candidate -->
```bash
(
  set -euo pipefail
  repo=mark0-cn/GoldenHoop
  read -rp 'Successful run ID: ' run
  read -rp 'Reviewed main commit (40 hex characters): ' commit
  [[ $run =~ ^[0-9]+$ && $commit =~ ^[0-9a-f]{40}$ ]]
  gh api "repos/$repo/actions/runs/$run" | jq -e --arg repo "$repo" '
    .conclusion == "success" and .head_repository.full_name == $repo and
    ((.event == "schedule" and .head_branch == "main" and .path == ".github/workflows/stage-acceptance.yml")
     or (.event == "pull_request" and .path == ".github/workflows/ci.yml"))' >/dev/null
  gh run download "$run" -R "$repo" -n release-acceptance-report
  tested=$(jq -er --arg id "$run" 'select(.run_id == $id and .result == "passed") |
    .source_commit' release-acceptance-report.json)
  [[ $tested =~ ^[0-9a-f]{40}$ ]]
  tree=$(gh api "repos/$repo/git/commits/$commit" --jq .tree.sha)
  [[ $tree =~ ^[0-9a-f]{40}$ && $tree == "$(gh api "repos/$repo/git/commits/$tested" --jq .tree.sha)" ]]
  gh run download "$run" -R "$repo" -n goldenhoop-installers-candidate
  version=$(jq -er --arg id "$run" --arg sha "$tested" \
    'select(.run_id == $id and .source_commit == $sha) | .version' installer-acceptance.json)
  [[ $version =~ ^[0-9][a-z0-9.-]*$ ]]
  offline="goldenhoop-offline-linux-amd64-$version.tar.gz"
  for file in goldenhoop-install.sh "$offline"; do
    digest=$(jq -er --arg file "$file" '.installer.assets[$file]' release-acceptance-report.json)
    [[ $digest =~ ^[0-9a-f]{64}$ ]]
    printf '%s  %s\n' "$digest" "$file" | sha256sum --strict -c -
  done
  printf '%s\n' "$PWD/$offline"
  sudo bash goldenhoop-install.sh
)
```
<!-- /snippet -->

选择 **S**（早期菜单选 **4**），输入打印的离线包路径，再选**单机沙箱**。需要 K3s 或系统依赖时，从同一次验收下载对应依赖包。如果安装包已过期，请[从源码运行示例](development/verification.zh-CN.md#run-the-quickstart-from-source)或选择其他通过验收的构建。
