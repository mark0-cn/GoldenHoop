# 用安装向导配置 GoldenHoop

[English](interactive-installation.md) · [第一次使用](getting-started.zh-CN.md) · [管理已装好的服务](operations.zh-CN.md)

<a name="start-installer"></a>

## 在线启动安装向导

在准备运行沙箱的 **Linux 服务器** 上，按[下载页](download.zh-CN.md#installer)启动向导。先核对窗口顶部的版本。本文介绍新版向导。若看不到「单机沙箱」或「新建 K3s」，请看[发行版的安装说明](download.zh-CN.md#installer)，或[获取包含这些功能的开发版](download.zh-CN.md#development)。

第一次安装时，用方向键选一项后按回车，也可以输入编号。按 **D** 查看环境检查详情，**S** 切换在线或离线安装，**0** 返回或退出。填写内容时，输入 `:back` 可以回到首页。完整安装的机器会先显示[管理中心](operations.zh-CN.md#manage)。集群安装曾中断时，首页会列出命名空间和中断步骤。

<a name="downloads"></a>

### 语言和下载源

首页有 **L** 和 **N** 时，按 **L** 可在简体中文和英文间切换。向导默认跟随系统语言。脚本调用时，把 `--lang zh-CN` 或 `--lang en` 放在其他选项之前。未识别语言时，交互终端默认使用英文，管道输入默认使用中文。管道仍沿用原数字菜单。安装脚本和 Linux 可执行文件都支持这两个选项。已发布的 beta.5 使用中文菜单。 <!-- historical-release -->

按 **N** 可以添加 HTTPS 镜像、测试实际下载速度或恢复官方源。按 **S** 可选择本地离线包。切换语言会保留下载源。下载中断后，可以更换网络或镜像再试。

搭建内网镜像时，把原文件放在 `https://mirror.example.org/goldenhoop/v<版本号>/` 下。输入镜像根地址时省略最后的版本目录。保留发行文件的原名，K3s 和 gVisor 的上游依赖按 `k3s`、`k3s-airgap-images-amd64.tar.zst`、`gvisor.tar.bz2` 存放在同一版本目录。可多次选择 **N → 1** 添加镜像，也可以把下例换成自己的地址。

```bash
sudo bash goldenhoop-install.sh --lang zh-CN \
  --mirror https://mirror.example.org/goldenhoop \
  --mirror https://backup.example.org/goldenhoop
```

用 sudo 运行时，向导先查 `/var/cache/goldenhoop/<版本号>/` 中的缓存，再对各个来源的实际文件测速，优先使用最快的来源，失败时切换。支持分段请求的源可以续传，大文件最多用 4 个连接并行下载；其他源用单个连接从头下载。连续 45 秒没有数据才会重试。只要仍在传输，下载超过 15 分钟也能继续。所有文件都按向导内置的摘要校验。

### 安装中断后继续

重新运行向导，选 **自动修复并继续安装**。先核对目标和端口，再确认。向导会重新检查已完成的步骤。已有集群需要重新选择原来的 kubeconfig 和节点。断网时按 **S** 选择同版离线包。

从 beta.5 起，Ubuntu 22.04 和 24.04 都有 K3s 和组合部署依赖包。线上安装会校验并导入发行版内的 PostgreSQL 和 RustFS 镜像，跳过已缓存的镜像。使用外部存储时无需下载这两个镜像。

如果 beta.4 在创建 CRD 时因缺少 `GLIBC_2.38` 中断，使用新版向导恢复。它会核实旧程序、专用 K3s 和资源归属，备份原程序与记录，沿用原端口和命名空间。**回滚未完成的本机程序部署** 只在创建存储之前可用，保留集群资源。已经写入数据的实例请使用原版向导续装，并按[升级与回退](operations.zh-CN.md#upgrade)管理数据。

<a name="requirements"></a>

## 选择部署方式

服务端需要 Linux x86-64 和管理员权限。已经拿到服务地址和令牌的人可以在自己的电脑上[直接连接](getting-started.zh-CN.md#console)。

| 你想做什么？ | 选哪一项？ | 开始前先确认 |
| --- | --- | --- |
| 运行命令、处理文件 | [单机沙箱](#single-host) | 预留端口 18080。普通沙箱使用 Docker 和 gVisor，无需 KVM。 |
| 在浏览器里使用桌面，下次接着工作 | [可休眠桌面](#desktop) | 需要 KVM、cgroup v2 和 systemd 254 以上。预留端口 17892，并为 `/opt` 和 `/var/lib` 分别留出 3 GiB 和 12 GiB。 |
| 新建集群或接入已有集群 | [Kubernetes 集群](#cluster) | 新建时准备空闲服务器和私网。已有集群要准备管理员配置和执行节点。 |
| 本机和集群分别运行任务 | [单机和集群同时安装](#both) | 两套独立服务，分别保存数据和令牌。 |
| 在同一个服务中使用两种运行时，或只装某个组件 | [自定义安装](#custom) | 根据所选组件检查 KVM、Docker 或集群权限。 |

确认计划前，核对服务器、端口、数据目录和准备安装的软件。装到集群还要检查集群名称、节点、命名空间和存储。看到意外的目标时，选 **0** 返回。只想检查环境也可以运行 `bash goldenhoop-install.sh --check`。

<a name="single-host"></a>

### 单机沙箱

选 **单机沙箱**。在联网的 Ubuntu 22.04 或 24.04 上，向导可以补装 Docker Engine、Compose v2 和 gVisor 的 `runsc`。已经装过 Docker 时，向导会沿用它。若需注册 `runsc`，先查看计划列出的改动，确认后向导会重新加载 Docker 配置。

等到沙箱写文件、执行命令、读回文件和释放资源都通过。接着[打开控制台并运行第一条命令](getting-started.zh-CN.md#console)。如果需要让 systemd 直接管理 API 和后台任务进程，参见[手动安装单机服务](single-host-installation.zh-CN.md)。

<a name="lan-access"></a>

## 从局域网直接打开控制台

安装结束后选 **局域网 HTTPS**。已有服务可以在向导按 **H**。如果使用已发布的旧向导，看不到这个选项时可以继续用 [SSH 转发](getting-started.zh-CN.md#console)。

1. 选择需要管理的服务。多套服务可共用一个入口和一个独立的统一管理员令牌。原有实例令牌仍然只适用于对应的独立入口。
2. 选择服务器的内网 IP 和允许连接的客户端。只在自己的电脑使用时，优先选当前 SSH 客户端。选择整个网段前先确认访问范围。
3. 选择包含这个 IP 的服务器证书，或由向导生成只用于这个 IP 的自签名证书。核对地址和端口后确认。向导不会修改防火墙。
4. 使用自签名证书时，从可信的 SSH 连接取回服务器上的 `/opt/goldenhoop-access/server.cer`。在 Windows 运行 `Get-FileHash .\server.cer -Algorithm SHA256`，确认与服务器显示的指纹一致，再按组织要求仅在当前用户下信任此证书。不要复制私钥。
5. 打开向导显示的 HTTPS 地址。统一入口的管理员可在服务器私密终端运行 `sudo cat /opt/goldenhoop-access/admin-token` 查看令牌。切换服务不必重新登录。页面刷新后需要重新输入令牌。

接入新的服务时，可以明确选择沿用令牌。所有持有该令牌的人都会获得新增服务的管理员权限。移除或替换服务时需重新生成令牌。

### 统一使用 Kubernetes 调度

在新服务器选择 **集群 → Kubernetes 统一调度沙箱和可休眠云电脑**。该模式会新建专用 K3s，要求 Linux x86-64、可用 KVM、cgroup v2 和 systemd 254 或更新版本。已有业务集群请使用[集群部署指南](kubernetes-installation.zh-CN.md)单独核对运行环境。

- 基础选项提供命令沙箱和桌面。使用开发模板时，选择 **同时加载受信任的开发环境归档**。指定由管理员准备并校验过的目录，内含仅 root 可读的 `environments.json` 和 `environments.tar`。[开发镜像要求](agent-workspaces.zh-CN.md#scheduled-images)说明了格式和权限。
- 选择 HTTPS 统一登录后，在控制台按用途选择环境。开发任务使用经批准的固定镜像，由 Kubernetes 调度到 gVisor Pod。运行时、节点和镜像摘要留在管理详情中。
- 云电脑首次启动和每次恢复都申请独立的资源预留 Pod。只有调度器已分配节点、预留容器运行、节点身份和本机启动标识均通过核对，节点才启动 Firecracker。休眠后会释放预留。唯一节点不可调度时请求失败，系统不会改用未调度的虚拟机。恢复要求原节点仍能读取快照。
- 运行概览汇总已分配资源。在 **管理配额** 中分别设定开发任务与云电脑的上限。共享同一节点的任务还受节点实际容量限制。

### 单机 Docker 开发环境

接入向导管理的单机 Docker 沙箱时，可选择一次准备八个环境。首次构建需要联网、下载依赖并占用数 GiB 磁盘。向导会保留已有标签。统一入口按镜像 ID 登记来自本机开发目录的 Linux x86-64 镜像。未准备的环境会单独显示，其他已准备环境可以照常使用。构建或导入新镜像后，重新运行 **H → 更新地址、证书或接入的实例** 来更新登记信息。

使用者打开 **镜像与模板 → 开发环境**，点 **一键启动** 即可创建沙箱并打开终端。默认最多 1 核、1 GiB 内存、20 分钟，具体以运行环境上限为准。可从 **详情** 修改资源。单机模式使用本机 gVisor。集群使用单独登记的带 Agent 镜像。VS Code 模板提供 `code-server`，浏览器模板提供 Chromium 与 Playwright。

<a name="desktop"></a>

## 进入本机桌面

选 **可休眠桌面**。向导会检查 `/dev/kvm` 的读写权限，准备 Firecracker、桌面镜像和浏览器查看器。systemd 249 的主机可以运行普通沙箱，桌面则需要升级系统或换一台符合条件的主机。

安装完成后，在服务器上打开 [桌面页](http://127.0.0.1:17892/desktop/)。浏览器在另一台电脑上时，请按[从 Windows 连接、休眠和恢复](desktop.zh-CN.md#windows)操作。

<a name="cluster"></a>

## 新建 Kubernetes 集群

**没有 Kubernetes 也能安装。** 选 **Kubernetes 集群**，再按机器数量选择。向导会安装 K3s，它是适合单台或多台服务器的 Kubernetes 发行版。

- **只有一台服务器**，选 **在这台服务器上安装 K3s 和 GoldenHoop**。准备能运行 systemd 的干净主机，确保有私网 IPv4 和默认路由。核对 Pod 网段、服务网段、端口和专用命名空间。向导配置独立的 containerd 和 gVisor，为 PostgreSQL 和 S3 兼容存储准备持久卷。
- **有多台服务器**，在控制节点选 **用多台服务器新建 K3s**。先完成控制节点安装，再按[添加工作节点](#join-node)逐台加入。节点之间要能在同一二层私网上直接通信，供 `host-gw` 转发流量。

完整安装会实际创建一个 gVisor 沙箱，验证命令、文件读写及资源释放。完成后保存 API 地址和令牌文件路径。安装中断时，用原版本向导重新选择同一集群、命名空间、节点和存储。向导会先核对之前的安装记录，再继续使用原来的数据和令牌。

<a name="existing-cluster"></a>

## 已有集群要准备什么

在负责运行沙箱的 **Linux x86-64 节点** 上选 **Kubernetes 集群 → 部署到已有 Kubernetes 集群**。这条路径会在选定集群上完整部署 GoldenHoop 和 gVisor 服务。

1. 准备 `kubectl` 和可信的 kubeconfig。完整安装要求静态凭据并校验服务器证书。选对 context，它决定本次要修改哪个集群。
2. 核对本机在集群里的节点名、使用 `runsc-loopback` 的 RuntimeClass 和 containerd 的 CRI 套接字。节点要预先设置 kubelet 的 Pod 进程数上限。集群网络插件必须执行入站和出站 NetworkPolicy。
3. 选择存储。新建 PostgreSQL 和 S3 服务时，选能提供持久卷的 StorageClass。接入外部存储时，提供仅 root 可读的 JSON 文件绝对路径，填写 `metadataUrlFile`、`journalUrlFile`、`s3Endpoint`、`s3Bucket`、`s3Region`、`s3AccessKeyFile` 和 `s3SecretKeyFile`。远程连接要验证 TLS 证书。
4. 输入这套服务独占的新命名空间。确认前再核对一次集群和节点。安装用管理员权限，长期运行的节点服务、Operator、worker 和存储端口转发各用单独授权的凭据。

需要 Kata、Firecracker 或分开安装不同角色时，走[单个集群组件](#roles)。更详细的前置条件和验证命令见[Kubernetes 管理员指南](kubernetes-installation.zh-CN.md)。

<a name="join-node"></a>

## 给专用 K3s 添加工作节点

1. **控制节点**完成安装后，选择生成加入文件。也可稍后从 **管理中心 → 集群节点管理 → 在控制节点管理工作节点和加入文件** 中，先选 **创建加入凭据**，再选 **绑定目标工作节点**。填写新节点名、目标机 `/etc/machine-id` 中的 32 位小写十六进制值，以及私网 IPv4。
2. **把文件安全传到新节点**。加入凭据有效期 10 分钟，在到期或撤销前可以重复使用。文件还含长期管理密钥，应由 root 保管，目录权限 `0700`、文件权限 `0600`。路径中避免符号链接，所有上级目录都只能由可信管理员写入。
3. **新节点**打开相同版本的向导，选 **Kubernetes 集群 → 将当前服务器加入已有的专用 K3s**。可以让向导准备依赖，也可手动提供 `runsc`、K3s 程序和离线镜像。断网时先[指定离线包](#offline)。
4. **回到控制节点**，从 **集群节点管理** 选择 **确认加入并撤销凭据**。向导核对节点名、机器 ID、私网地址和 `Ready` 状态，记录 Kubernetes 分配的节点 UID 并撤销加入凭据。中断时保留加入记录，先检查凭据是否已撤销。

`Ready` 只说明节点已加入 K3s。要让 GoldenHoop 在这台机器上执行任务，还需为它[配置节点服务和连接](kubernetes-installation.zh-CN.md#installer-service-role)，在目标节点上[运行一次验证任务](kubernetes-installation.zh-CN.md#verify-the-installation)。

<a name="both"></a>

## 同时安装本机和集群服务

选 **单机和集群同时安装**。先选本机服务，再选新建单节点 K3s、新建多节点 K3s 或已有集群。两边各有自己的 API、令牌和存储。只想用一个地址提交两种任务时，选下面的 **双运行时**。

| 本机服务 | 默认本机地址 | 需要准备 |
| --- | --- | --- |
| 单机沙箱 | `127.0.0.1:18080` | Docker、Compose、gVisor |
| 可休眠桌面 | `127.0.0.1:17892` | 符合[桌面要求](#desktop)的 KVM 主机 |
| 双运行时 | `127.0.0.1:17892` | 同时满足前两行 |
| Firecracker 命令模式 | `127.0.0.1:17892` | 与桌面相同的 KVM 主机，可省去 Docker |

核对两边的计划后确认。向导先安装本机，再检查并安装集群。集群步骤失败时，本机服务可能已在运行。先查看管理中心和 `/var/lib/goldenhoop-installer/cluster-plans/` 中的记录。安装完成后，分别用两套地址、令牌和运行时做一次创建、读写、执行和删除测试。

<a name="custom"></a>

## 自定义安装

| 选项 | 适合的情况 |
| --- | --- |
| 双运行时 | 一套本地 API 和 SQLite 数据库，同时提供 `local-gvisor` 和 `local-firecracker`。创建沙箱时选其中之一。 |
| Firecracker 命令模式 | 需要虚拟机隔离，只执行命令。和桌面使用同一端口，两者选一个。 |
| 只安装指定的集群组件 | [分开安装集群组件](#roles)，也可同时安装本机服务。 |
| 可信开发模式 | 只运行自己信任的代码时，明确启用 `local-runc-dev`。 |
| 导入或导出部署计划 | [在多台同类机器上重复安装](#batch)。 |
| Agent 工具 | [配置 MCP、准备环境模板、允许桌面联网](agent-workspaces.zh-CN.md)。 |
| 管理已有安装 | [查看状态、重启、备份、升级或移除](operations.zh-CN.md#manage)。 |

<a name="roles"></a>

## 选择集群后端和角色

在 **自定义安装 → 只安装指定的集群组件** 中，选 **只安装集群组件** 或 **同时安装本机服务**，然后选择 **gVisor**、**Kata** 或 **Firecracker**。每套集群服务选一种。gVisor 和 Kata 需要对应的 RuntimeClass。Firecracker 在登记过的 KVM 节点池运行命令沙箱。要用可休眠桌面，请选择本机桌面安装。

| 要装的组件 | 开始前准备什么 | 这一步完成后 |
| --- | --- | --- |
| 管理范围 | 管理员 kubeconfig、准确的 context、专用命名空间和支持 NetworkPolicy 的网络插件 | 应用并核对授权和网络策略。下一步准备运行服务的组件。 |
| Pod Operator | gVisor 或 Kata 所需的 PodAllocation CRD、专用身份和私有节点连接 | 程序和权限已就位。提供私有配置，再由服务管理器启动。 |
| 单个节点 | gVisor 或 Kata 运行环境，或 Firecracker 所需的 KVM、已校验的虚拟机磁盘和分配记录数据库 | 在所选节点上配置双向 TLS，启动节点服务。 |
| API 和 worker | 前面所需的服务已启动，另有 systemd、PostgreSQL、S3、受限的 worker 凭据及 root 持有的 `0600` 配置文件 | 向导启动两项服务并核对身份、心跳和运行时。接着[实际跑一次任务](kubernetes-installation.zh-CN.md#verify-the-installation)。 |

Firecracker 直接使用节点服务。每台允许接收虚拟机的节点都需要运行 `goldenhoop-kube-firecracker-node`，由 worker 通过双向 TLS 连接。详见[配置节点池](kubernetes-installation.zh-CN.md#firecracker-kvm-node-pool)和[服务配置](kubernetes-installation.zh-CN.md#installer-service-role)。

<a name="offline"></a>

## 指定版本和离线安装

在能联网的机器上按[离线下载清单](download.zh-CN.md#offline)准备同一版本的向导和 `goldenhoop-offline-linux-amd64-<版本>.tar.gz`。把匹配目标 Ubuntu 版本的系统依赖包放在同一目录。单机沙箱用 Docker 依赖包，完整集群安装用 K3s 包。两边一起装且本机需要 Docker 时，选组合包。

在目标服务器启动向导，按 **S**，输入离线安装包的绝对路径。看到版本和清单匹配后，回到菜单选择要安装的服务。向导按需校验各文件，再使用本地软件源。离线 K3s 仍需私网地址和默认路由。切换回在线下载时，再按 **S**。

需要自行准备依赖包的管理员，可在联网的 Ubuntu 机器上用相同版本的源码运行 `sudo python3 scripts/prepare_installer_offline.py --help`。使用目标机的 dpkg 状态和[有官方签名的 Ubuntu 软件源快照](https://snapshot.ubuntu.com/)。核对制作时输出的 SHA-256 后，在启动向导时传入 `--offline-deps "$dependencies" "$sha256"`。K3s 依赖包还包括指定版本的程序、系统镜像和 PostgreSQL、S3 镜像。

制备依赖包时默认只用指定时间的 Ubuntu 签名快照。CI 显式启用 `--allow-signed-archive`，仅在软件源临时不可用时，改用 Ubuntu 官方主归档和全新的 APT 缓存。系统仍会验证签名，并在格式 2 的清单中记录三个已核验的 InRelease 索引摘要。请用配套安装向导读取此类包。签名、证书或完整性错误会中止制备。需要严格复现历史快照时不要开启这个选项。

<a name="batch"></a>

## 在多台机器上重复安装

选 **自定义安装 → 导入或导出部署计划 → 生成可复用配置**。选择本机组件，以及是否另外新建独立的 K3s 集群。计划只保存版本、组件和命名空间。把计划复制到另一台服务器，由 root 持有，权限设为 `0600`，上级目录也由 root 控制。

在目标机选 **按配置安装**，核对后确认。自动化部署时，先审核文件，再执行 `sudo bash goldenhoop-install.sh --apply-plan /root/goldenhoop.json`。每台机器都会重新检查端口、依赖和已有安装。接入已有集群时，请在目标节点上单独核对集群身份。

已有单机 Docker 服务时，还可以在 **导入或导出部署计划** 里选择 **导出或核对受管 Docker 的现有配置**。从管理中心先选 **添加或移除组件 → 添加安装 → 自定义安装** 进入。配置只记录版本、运行时、Compose 文件和镜像的校验信息。配置目录和文件由 root 持有，权限分别为 `0700` 和 `0600`。重新应用前，向导会核对本机安装记录和 Compose 文件，并沿用本机凭据与数据卷。要恢复数据，请使用[备份](operations.zh-CN.md#backup)。

<a name="受管-docker-备份和升级"></a>
<a name="重启已有实例"></a>

## 已安装的服务

从[管理中心](operations.zh-CN.md#manage)查看连接、检查日志并重启服务。升级前请先读[备份和恢复](operations.zh-CN.md#backup)和[升级与回退](operations.zh-CN.md#upgrade)。
