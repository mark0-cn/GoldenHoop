# 用安装向导配置 GoldenHoop

[English](interactive-installation.md)

安装向导在 Linux x86-64 主机上运行。已有服务地址和令牌时，可从 Windows 或其他客户端直接接入。[客户端接入指南](clients.zh-CN.md)

<a name="start-installer"></a>

## 在线启动安装向导

在联网的安装主机上进入一个空目录，把下面整段粘贴到 Bash 运行。命令会从 GitHub 发布订阅获取最新版本（含预发布版），下载脚本，核对同版 `SHA256SUMS`，然后打开安装向导。

```bash
releases=https://github.com/mark0-cn/GoldenHoop/releases
tag=$(curl -fsSL --retry 3 --proto '=https' "$releases.atom" |
  sed -nE 's@.*href="https://github\.com/mark0-cn/GoldenHoop/releases/tag/(v[0-9][a-z0-9.-]*)".*@\1@p' |
  sed -n '1p') &&
test -n "$tag" &&
curl -fsSL --retry 3 --proto '=https' "$releases/download/$tag/goldenhoop-install.sh" -o goldenhoop-install.sh &&
curl -fsSL --retry 3 --proto '=https' "$releases/download/$tag/SHA256SUMS" |
  awk '$2 == "goldenhoop-install.sh"' | sha256sum -c - &&
sudo bash goldenhoop-install.sh
```

用已下载的脚本执行 `bash goldenhoop-install.sh --check` 可以单独查看主机环境。安装时，选好部署方式后核对目标、端口和写入位置，再输入 `1` 确认。

## 指定版本和离线安装

从 [GitHub Releases](https://github.com/mark0-cn/GoldenHoop/releases) 下载指定版本的 `goldenhoop-install.sh` 和 `SHA256SUMS`。断网部署还需要同版的 `goldenhoop-offline-linux-amd64-<版本>.tar.gz`。用 `SHA256SUMS` 校验下载的制品，再在目标主机执行 `sudo bash goldenhoop-install.sh`。离线安装先选 `4` 并输入离线包路径，回到主菜单后再选部署方式。系统、运行时、集群和数据库按所选部署方式提前准备。

尚未提供向导的旧版本可使用 [Docker Compose 或原生主机包](quickstart.zh-CN.md#docker-compose)。

## 选择部署方式

| 我想做什么 | 在向导中选择 | 可用前提与边界 |
| --- | --- | --- |
| 关闭虚拟机，下次继续原来的桌面和命令 | `1` 可休眠桌面 | KVM、systemd 254+ 和 cgroup v2。原生 Firecracker，API 在 127.0.0.1:17892。 |
| 在一台 Docker 主机上隔离执行命令 | `2` 普通沙箱 | Docker Engine、Compose v2 和已注册的 runsc。使用 127.0.0.1:18080。 |
| [只使用已有 Kubernetes 集群](#已有集群要准备什么) | `6` | 先选集群后端，再选要安装的角色。不会安装本机沙箱服务。 |
| [在本机和已有集群各运行一套服务](#同时安装本机和集群服务) | `7` | 先选本机服务，再选集群后端和角色。两套实例的地址、凭据和存储各自独立。 |
| 本机同时用 gVisor 和 Firecracker | `3 → 2` | 一套 API/worker 和 SQLite，按 profile 选运行时。仅本机 Firecracker 桌面支持休眠。 |
| 本机只要原生 Firecracker 命令，不开放桌面 | `3 → 6` | 仍需 KVM；服务与桌面安装占用相同端口，二选一。 |
| 只在自己的机器执行可信开发代码 | `3 → 7` | 显式启用 local-runc-dev。普通安装即使缺少 runsc 也不会转入此模式。 |

如果你下载的向导主菜单只列到 `5`，从「高级部署」进入：`3 → 3` 用于已有集群，`3 → 5` 用于本机和集群组合。显示主菜单 `6`、`7` 的新版向导也保留了这两个旧入口。

## 重启已有实例

使用**原版本**的向导，选择 `3 → 4` 管理已有实例。由向导安装的 Docker 服务，选 Docker，再选「诊断并重新启动」；Compose 会沿用原凭据和命名卷。已经安装、尚未退役的 Firecracker 桌面，先运行 `sudo /usr/local/bin/goldenhoop-desktop doctor`；如果只是服务停了，可运行 `sudo /usr/local/bin/goldenhoop-desktop repair`。这些操作用于恢复服务，不会回滚数据库，也不会自动唤醒休眠的工作区。

要换版本，先保留原实例，按[单机 SQLite 离线升级指南（英文）](single-host-upgrade.md)停止写入，在元数据库的副本上验证迁移。另行保存原凭据、产物文件和数据卷。该指南不负责切换 Compose 版本或恢复桌面磁盘。

## 进入本机桌面

在安装机上打开 `http://127.0.0.1:17892/desktop/`。如果浏览器在 Windows，可以转发这个回环端口：

```bash
ssh -N -L 127.0.0.1:17892:127.0.0.1:17892 user@linux-host
```

保持 SSH 连接，在 Windows 的 Edge 打开同一地址。令牌放在安装机的 `/etc/goldenhoop-desktop/token`，只交给获授权的人，在桌面页的令牌栏输入；不要放进 URL、截图或沙箱命令。创建后保存页面显示的**工作区 ID**。休眠要等到状态变成 `hibernated`；下次填同一个 ID，恢复至 `active` 再重新连接。恢复后的沙箱 ID 和代数会变。复制旧的观看链接不会重新连上桌面。

相同版本的 Python SDK 提供 `client.create_workspace_desktop(key)`，Rust 提供 `client.create_workspace_desktop(key).await`。为每个新工作区生成并保存一个唯一的请求键；创建时断线，重试用原键。用返回的 `workspace_id` 查看状态，再带当前 `generation` 调用 `hibernate_workspace` 或 `resume_workspace`。HTTP 接受操作后还要轮询状态。超时不会自动销毁工作区。

## 同时安装本机和集群服务

在主菜单选 `7` 会安装两个独立实例：一个在当前 Linux 主机，另一个使用已有 Kubernetes 集群。接下来的编号**只选择本机服务**：

| 本机选项 | 本机提供什么 | 需要准备什么 |
| --- | --- | --- |
| `1` Docker/gVisor | 命令沙箱，API 为 `127.0.0.1:18080` | Docker Engine、Compose v2、已注册的 `runsc` |
| `2` Firecracker 桌面 | 命令沙箱和可休眠桌面，共用 `127.0.0.1:17892` | 可读写的 `/dev/kvm`、systemd 254+、cgroup v2 |
| `3` 两种运行时 | Docker/gVisor 和原生 Firecracker 共用本机 API `127.0.0.1:17892` | 同时满足前两行的要求 |
| `4` Firecracker 命令 | 原生 API 为 `127.0.0.1:17892`，不提供桌面查看器 | 与选项 2 相同的 KVM 主机；这个本机服务不需要 Docker |

例如，本机只跑 Firecracker 命令、集群跑 Kata：先选 `7 → 4`（本机 Firecracker 命令），再在集群后端菜单选 `2`（Kata）。如果只要本机命令服务，直接选 `3 → 6`。集群 API 有自己的服务地址、凭据和元数据；若它与本机 API 在同一主机运行，给它分配另一个空闲端口。

<a name="已有集群要准备什么"></a>

## 选择集群后端和角色

只安装集群时，在主菜单选 `6`；组合安装则从上一步继续。集群后端编号为 **1 gVisor、2 Kata、3 Firecracker**，每个集群实例选一种。gVisor 和 Kata 要预先配置执行节点及对应的 RuntimeClass。Firecracker 使用注册过的 KVM 节点池，提供命令沙箱，不提供可休眠桌面。

接着选**本次要安装的角色**。各后端沿用相同编号；Firecracker 没有角色 2。

| 角色 | 什么时候选 | 选完实际得到什么 |
| --- | --- | --- |
| `1` 管理范围 | 最先做。准备受信任的 kubeconfig、准确的 context、独占命名空间和能执行 NetworkPolicy 的 CNI | 应用并读回本次的权限和策略，不启动 API 或节点服务。 |
| `2` Pod Operator | 仅 gVisor 或 Kata。先准备 PodAllocation CRD、专用 Operator 身份和私有节点路由 | 将程序及其权限准备好。还需提供私有配置，由进程管理器启动。 |
| `3` 单个 Node | 指定已准备好的 Linux amd64 节点。gVisor/Kata 需要运行时和节点路由；Firecracker 需要 KVM、固定的 guest 磁盘和节点分配日志库 | 准备所选后端的节点程序及只读身份。须在该节点上提供私有 mTLS 配置并启动。 |
| `4` API 和 worker | 完整管理范围和节点服务已就绪；gVisor/Kata 还需运行 Operator。服务主机须运行 systemd，能访问已配置的 PostgreSQL 和 S3，并备有受限的 worker 凭据和 root 所有、权限为 `0600` 的服务配置文件 | 启动两项服务，核对 API 身份、worker 心跳和所选 profile。向导不会代用户执行任务。 |

Firecracker 节点程序是 `goldenhoop-kube-firecracker-node`。**每个允许调度本实例虚拟机的节点**都要运行它。worker 通过私有 mTLS 路由访问登记的节点，由节点服务启动和回收虚拟机。详见[配置 Firecracker 节点池](kubernetes-installation.zh-CN.md#firecracker-kvm-node-pool)和[配置集群 API 与 worker](kubernetes-installation.zh-CN.md#installer-service-role)。

向导先预览集群计划；核对两端目标后，输入 `1` 一次确认，或输入 `0` 在安装任一端前取消。它会先启动本机服务，再重新核对并应用集群计划。若后一步失败，已运行的本机服务会保留。重试前先看 `/var/lib/goldenhoop-installer/cluster-plans/` 中的计划和回执。

验证时分别用**各自的地址、令牌和 profile** 连接两端，按[验证安装](kubernetes-installation.zh-CN.md#verify-the-installation)各做一次：写入文件，在沙箱里执行命令读回，删除该沙箱，并确认同一个 ID 的 `cleanup: complete`。一端 worker 就绪不能证明另一端可用。
