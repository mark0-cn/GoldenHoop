# 用安装向导配置 GoldenHoop

[English](interactive-installation.md)

提供独立 Rust 向导的版本也可以下载 `goldenhoop-install-linux-amd64`。核对同版 `SHA256SUMS` 后，执行 `chmod +x goldenhoop-install-linux-amd64` 和 `sudo ./goldenhoop-install-linux-amd64`。它内嵌同版安装脚本，和 Shell 入口共用菜单及主机依赖。选 **13** 调整实例配额，选 **14** [管理备份与恢复演练](operations.zh-CN.md)。

主菜单包含 **12 · Agent 工具** 时，可以从这里生成 MCP 配置、准备模板、导入离线镜像或为桌面授权联网。操作步骤见 [Agent 工作区指南](agent-workspaces.zh-CN.md)。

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

如果发布附件里提供了 Ubuntu amd64 系统依赖包，把对应的依赖包和 GoldenHoop 离线发行包放在同一目录。先选 `4`，再选部署方式。向导按 Ubuntu 版本和模式找包，并用同版向导携带的摘要核验。菜单 `2` 用 Docker 包，菜单 `6` 用 K3s 包，菜单 `7` 搭配本机 Docker 时用组合包。K3s 仍需要隔离网络中的私网 IP 和默认路由。

自行制包时，在联网的 Ubuntu 准备机上用同版源码运行 `sudo python3 scripts/prepare_installer_offline.py --help`。传入目标镜像的 dpkg 状态和[官方签名的 Ubuntu 软件源快照](https://snapshot.ubuntu.com/)。单独核对打包命令输出的 SHA-256，再通过 `--offline-deps "$dependencies" "$sha256"` 指定自制包。K3s 包还包含固定版本的二进制、系统镜像及 PostgreSQL/S3 镜像。目标机只在该次安装中使用私有本地软件源。

## 选择部署方式

需要给多台同类机器安装时，从 `3 → 8 → 1` 选择本机组件和可选的独立 K3s 集群，生成同版部署计划。计划仅包含版本、组件选择和命名空间。在另一台机器上用 `3 → 8 → 2` 导入并确认，或运行 `sudo bash goldenhoop-install.sh --apply-plan /root/goldenhoop.json`。自动执行前请核对文件内容，要求文件归 root 所有、权限为 0600。每台机器会重新检查依赖、端口和现有安装。已有集群需要在目标节点使用 `6 → 2` 核对集群身份。

| 我想做什么 | 在向导中选择 | 可用前提与边界 |
| --- | --- | --- |
| 关闭虚拟机，下次继续原来的桌面和命令 | `1` 可休眠桌面 | KVM、systemd 254+ 和 cgroup v2。原生 Firecracker，API 在 127.0.0.1:17892。 |
| 在一台 Docker 主机上隔离执行命令 | `2` 普通沙箱 | Ubuntu 22.04 和 24.04 联网时可按计划补齐 Docker Engine、Compose v2、runsc。API 在 127.0.0.1:18080。 |
| [新建或接入 Kubernetes 集群](#已有集群要准备什么) | `6` | 可选择单节点 K3s、多节点 K3s 控制节点、已有节点完整安装 gVisor、单角色或管理专用节点。 |
| [在本机和集群各运行一套服务](#同时安装本机和集群服务) | `7` | 先选本机服务，再选集群部署方式。两套实例的地址、凭据和存储各自独立。 |
| 本机同时用 gVisor 和 Firecracker | `3 → 2` | 一套 API/worker 和 SQLite，按 profile 选运行时。仅本机 Firecracker 桌面支持休眠。 |
| 本机只要原生 Firecracker 命令，不开放桌面 | `3 → 6` | 仍需 KVM；服务与桌面安装占用相同端口，二选一。 |
| 只在自己的机器执行可信开发代码 | `3 → 7` | 为可信代码显式启用 local-runc-dev。 |

如果你下载的向导主菜单只列到 `5`，从「高级部署」进入：`3 → 3` 用于已有集群，`3 → 5` 用于本机和集群组合。显示主菜单 `6`、`7` 的新版向导也保留了这两个旧入口。

已经装好 Docker 的主机沿用原服务。若需要注册 runsc，先查看计划里列出的配置改动，确认后向导 reload Docker，再用一个真实沙箱验证。systemd 249 的主机可选 Docker/gVisor 跑命令；本机原生 Firecracker 需要 systemd 254 或以上。

## 受管 Docker 备份和升级

在支持数据管理的向导中选 `8 → 8`。先暂停外部任务提交，排空沙箱和预热池，并保持维护窗口。此流程用于本机 Docker Engine 管理的命名卷，需要 root 能直接访问其本地数据目录。

1. 选择 `1` 停止受管服务并备份配置、凭据、SQLite 和产物。记下备份编号，使用 `2` 核对内容。备份目录 `/var/lib/goldenhoop-installer/docker-backups` 包含秘密，只交给管理员。
2. 用目标版本的向导选择 `3` 从指定备份恢复到新卷，或选 `4` 备份当前实例并准备升级。向导使用同版服务镜像在隔离环境内验证数据库迁移，输出候选编号。
3. 放行新写入前可选择 `6` 删除未启用的候选，用原版向导 `8 → 1 → 2` 启动原服务。确认切换时选 `5`，核对候选和原数据后原子交换配置并启动。原卷和原配置会保留。切换后请核实安装 ID、历史产物、运行时和一次新任务的回收状态。

如需演练回滚，选择 `7` 仅切换配置并保持停写，核对当前收据和卷映射。用同一个候选编号选择 `8` 可以原子切回原配置，再用原版向导 `8 → 1 → 2` 启动。向导会核对两组卷的挂载状态和数据摘要，检测到写入或卷仍被占用时会拒绝回滚。服务启动后即可能产生新写入。

## 重启已有实例

支持主菜单 `8` 的向导可先选择 `8 → 4`，只读发现本机 Docker、Firecracker 和 K3s 安装记录，并查看本机 K3s systemd 状态。发现记录或服务 active 不等于实例健康；外部集群不在本机发现范围。旧入口 `3 → 4 → 4` 保留相同的发现功能。

支持计划管理的同版向导可选择 `8 → 5`，导出、核对或重新应用现有 Docker 配置。计划只包含版本、运行时模式、Compose 摘要和工作负载镜像身份，不包含令牌；计划目录须为 root:0700，文件为 root:0600。导入时必须与本机现有收据及实际 Compose 文件一致，重新应用沿用本机原凭据和卷。这不是备份，也不能用来创建新实例或恢复数据。

支持 SQLite 离线准备的向导可选择 `8 → 6`。先按[离线升级指南](single-host-upgrade.md)排空并停止所有写入者，独立验证候选 `goldenhoopd` 的来源和 SHA-256，再提供原安装 ID、schema、数据库路径和新的私有输出目录。向导调用候选程序生成备份和迁移副本；它不会停止或启动服务、切换版本或恢复数据，也不备份制品和卷。接纳新写入后不能直接覆盖回滚。

支持专用 K3s 管理的向导可选 `8 → 7`：只读列出节点并创建 10 分钟到期的 agent bootstrap 凭据。凭据在过期或撤销前可重复使用。创建后选 `5`，绑定尚不存在的目标节点名、目标 `/etc/machine-id` 和私网 IPv4，生成 root:0600 私有加入文件；通过受保护的离线渠道传送，不要公开文件内容。两节点的私网须支持 host-gw 二层直通。

目标机选 `11` 可自动准备依赖：离线时先选 `4` 并准备同版 K3s 依赖包，联网时下载并校验固定摘要；也可用 `9` 手动提供已准备的 runsc、K3s 二进制和离线镜像。加入文件的父目录须为 root:0700，路径不能经符号链接且祖先目录不能由其他用户写入。向导核对主机身份、资产及空闲的本机环境，启动专用 agent 并检查本机 CRI。返回控制节点选 `6 → 5 → 6`（或 `8 → 7 → 6`），向导核对节点名称、machine-id、私网地址和 Ready，记录 Node UID 后撤销凭据。加入文件含长期管理密钥，必须按 root 私有秘密保护；中断或撤销未确认时保留记录并由管理员核查。节点列表本身不证明管理归属。辅助 agent 加入 K3s 不代表它已接入 GoldenHoop 沙箱路由；该路由须另按目标节点验收。此流程仍需在目标部署环境完成真实双节点验收。

对本向导已确认加入的非控制面 agent，控制节点 `8 → 7 → 7/8/9` 分别封锁调度、排空和恢复调度。排空使用 Kubernetes Eviction 并遵守 PDB；独立 Pod、临时本地卷及不支持的卷会阻止驱逐，DaemonSet 和镜像 Pod 不会被自动驱逐。退役前还须由管理员安全处理全部剩余 Pod。控制节点 `8 → 7 → 10` 生成短时认证请求，通过受保护渠道交给目标机；目标机选 `10`，仅在 CRI 无沙箱及容器、服务身份匹配时阻止后续自动启动并停止 agent，生成私有回执。将回执交回控制节点，通过 `8 → 7 → 11` 核验后按记录的 Node UID 删除节点对象。目标机数据目录不会删除；中断、记录不符或确认失败时，保留维护状态并由管理员核查。

使用**原版本**的向导，选择 `3 → 4` 管理已有实例。由向导安装的 Docker 服务，选 Docker，再选「诊断并重新启动」；Compose 会沿用原凭据和命名卷。已经安装、尚未退役的 Firecracker 桌面，先运行 `sudo /usr/local/bin/goldenhoop-desktop doctor`；如果只是服务停了，可运行 `sudo /usr/local/bin/goldenhoop-desktop repair`。这些操作用于恢复服务，不会回滚数据库，也不会自动唤醒休眠的工作区。

要换版本，先保留原实例，按[单机 SQLite 离线升级指南（英文）](single-host-upgrade.md)停止写入，在元数据库的副本上验证迁移。另行保存原凭据、产物文件和数据卷。该指南不负责切换 Compose 版本或恢复桌面磁盘。

## 进入本机桌面

用 `/console/` 的「云电脑」列表查找和恢复已登记的工作区。需要计划重启时，先休眠桌面、回收其他任务，再选 `8 → 2 → 5`，等待出现 `drained` 回执。`8 → 2 → 6` 绑定兼容的移交目标，要求独占转移原始安装的存储，保留设备、文件身份和路径。`8 → 2 → 7` 将检查点归档到兼容 S3 的存储，`8 → 2 → 8` 可用保留的本地清单找回缺失的对象。随后使用修复操作启动服务。[安装与移交条件](firecracker-installation.md#plan-a-dedicated-desktop-restart-or-handoff)

在安装机上打开 `http://127.0.0.1:17892/desktop/`。如果浏览器在 Windows，可以转发这个回环端口：

```bash
ssh -N -L 127.0.0.1:17892:127.0.0.1:17892 user@linux-host
```

保持 SSH 连接，在 Windows 的 Edge 打开同一地址。令牌放在安装机的 `/etc/goldenhoop-desktop/token`，只交给获授权的人，在桌面页的令牌栏输入；不要放进 URL、截图或沙箱命令。创建后保存页面显示的**工作区 ID**。休眠要等到状态变成 `hibernated`；下次填同一个 ID，恢复至 `active` 再重新连接。恢复后的沙箱 ID 和代数会变。复制旧的观看链接不会重新连上桌面。

相同版本的 Python SDK 提供 `client.create_workspace_desktop(key)`，Rust 提供 `client.create_workspace_desktop(key).await`。为每个新工作区生成并保存一个唯一的请求键；创建时断线，重试用原键。用返回的 `workspace_id` 查看状态，再带当前 `generation` 调用 `hibernate_workspace` 或 `resume_workspace`。HTTP 接受操作后还要轮询状态。超时不会自动销毁工作区。

## 同时安装本机和集群服务

在主菜单选 `7` 会安装两个独立实例：一个在当前 Linux 主机，另一个在 Kubernetes 集群。接下来的编号**只选择本机服务**：

| 本机选项 | 本机提供什么 | 需要准备什么 |
| --- | --- | --- |
| `1` Docker/gVisor | 命令沙箱，API 为 `127.0.0.1:18080` | Docker Engine、Compose v2、已注册的 `runsc` |
| `2` Firecracker 桌面 | 命令沙箱和可休眠桌面，共用 `127.0.0.1:17892` | 可读写的 `/dev/kvm`、systemd 254+、cgroup v2 |
| `3` 两种运行时 | Docker/gVisor 和原生 Firecracker 共用本机 API `127.0.0.1:17892` | 同时满足前两行的要求 |
| `4` Firecracker 命令 | 原生 API 为 `127.0.0.1:17892`，不提供桌面查看器 | 与选项 2 相同的 KVM 主机；这个本机服务不需要 Docker |

例如，本机只跑 Firecracker 命令、集群装 Kata 角色，带 K3s 子菜单的向导选 `7 → 4 → 3 → 2`。v0.1.0-beta.3 直接进入后端选择，省去中间的 `3`。如果只要本机命令服务，直接选 `3 → 6`。

<a name="已有集群要准备什么"></a>

## 已有集群要准备什么

如果主菜单 `6` 下有 K3s 子菜单，选 `1` 新建 K3s 单节点 gVisor 集群，选 `2` 在已有集群完整部署 gVisor，选 `3` 单独安装集群角色。支持多节点的向导另提供 `4` 创建专用控制节点并引导生成首个 agent 加入文件，以及 `5` 管理已登记的专用节点。完整部署需要 systemd 主机和可访问的私有集群或存储。断网时完整部署还需匹配的系统依赖包；集群已准备好时也可用单角色路径。v0.1.0-beta.3 的 `6` 会直接进入单角色安装。

新建 K3s 时，确认安装计划中的私网地址、端口，以及 Pod 和服务网段。向导会启动专用 K3s、设置自己的 containerd 和 runsc，准备有持久卷的 PostgreSQL、S3，并把 GoldenHoop API 绑定到本机回环地址。

接入已有集群时，在目标 Linux amd64 节点运行向导。先准备生效的 `runsc-loopback` handler、RuntimeClass、固定的 kubelet Pod PID 上限和执行 NetworkPolicy 的 CNI。选择 kubeconfig、context 和本次独占的新命名空间。存储可以用指定 StorageClass 安装专用 PostgreSQL/S3，也可以提供 root 私有 JSON，填写 `metadataUrlFile`、`journalUrlFile`、`s3Endpoint`、`s3Bucket`、`s3Region`、`s3AccessKeyFile` 和 `s3SecretKeyFile` 以接入已有的专用存储。远程连接使用校验证书的 TLS。管理员 kubeconfig 用于安装，节点服务、Operator、worker 和存储端口转发分别用限定权限的凭据。

完整安装会创建真实 gVisor 沙箱，验证文件读写、执行和回收，再打印 API 地址和令牌文件路径。安装中断后，用同版向导选择相同集群、命名空间、节点和存储继续，安装 ID、令牌和数据沿用上一次。

## 选择集群后端和角色

在单角色路径里，后端编号为 **1 gVisor、2 Kata、3 Firecracker**，每个集群实例选一种。gVisor 和 Kata 要预先配置执行节点及对应的 RuntimeClass。Firecracker 使用注册过的 KVM 节点池，提供命令沙箱。可休眠桌面使用本机原生 Firecracker。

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
