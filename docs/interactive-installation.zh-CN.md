# 用安装向导配置 GoldenHoop

[English](interactive-installation.md)

如果已经有服务地址和令牌，直接用 [Python 或 Rust 客户端](clients.zh-CN.md)接入。安装向导用于部署服务端，目标是 Linux x86-64；Windows 可以作为浏览器或 SDK 客户端。选择 [GitHub Release](https://github.com/mark0-cn/GoldenHoop/releases) 时先看附件：没有 `goldenhoop-install.sh` 的旧版本按[原版 Docker/主机包说明](quickstart.zh-CN.md#docker-compose)安装，不要拿另一个版本的向导混用。

从同一个 Release 下载 `goldenhoop-install.sh`，按发布清单核对摘要，在目标主机运行：

```bash
bash goldenhoop-install.sh --check
sudo bash goldenhoop-install.sh
```

第一条只显示环境。第二条列出菜单；先选编号，读目标主机、端口和将写入的位置，输入 `1` 才执行。要在断网主机操作，把同版的 `goldenhoop-offline-linux-amd64-<版本>.tar.gz` 一同带过去，先选 `4` 并输入实际文件路径，再选安装类型。系统、Docker/runsc 或已有集群仍须提前准备。离线包提供 GoldenHoop 制品，不会替你下载 Linux 软件包、修复 CNI 或初始化外部数据库。

| 我想做什么 | 在向导中选择 | 可用前提与边界 |
| --- | --- | --- |
| 关闭虚拟机，下次继续原来的桌面和命令 | `1` 可休眠桌面 | KVM、systemd 254+ 和 cgroup v2。原生 Firecracker，API 在 127.0.0.1:17892。 |
| 在一台 Docker 主机上隔离执行命令 | `2` 普通沙箱 | Docker Engine、Compose v2 和已注册的 runsc。使用 127.0.0.1:18080。 |
| 本机同时用 gVisor 和 Firecracker | `3 → 2` | 一套 API/worker 和 SQLite，按 profile 选运行时。仅本机 Firecracker 桌面支持休眠。 |
| 本机只要原生 Firecracker 命令，不开放桌面 | `3 → 6` | 仍需 KVM；服务与桌面安装占用相同端口，二选一。 |
| 只在自己的机器执行可信开发代码 | `3 → 7` | 显式启用 local-runc-dev。普通安装即使缺少 runsc 也不会转入此模式。 |
| 使用已有 Kubernetes；或同时保留本机服务 | `3 → 3`；或 `3 → 5` | 每个集群实例选一种后端。组合安装有独立的 API 地址、凭据、存储和安装身份。 |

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

## 已有集群要准备什么

准备受信任的 kubeconfig、准确的 context、实例独占的命名空间和可执行网络策略的 CNI。gVisor 和 Kata 需要相应 RuntimeClass 和节点；Firecracker 需要已配置的 KVM 节点池。按[集群安装指南](kubernetes-installation.zh-CN.md)准备镜像、节点路由和存储。每个集群实例单独选后端；要再用一个后端，就给新实例准备独立的数据、作用范围和凭据。

管理范围只应用并核对对象；单独选择 Operator 或 Node 只准备该角色及其权限。API 和 worker 成组配置，需为该实例准备 PostgreSQL、产物存储和私有连接凭据。不要把安装 kubeconfig 或服务凭据交给工作负载。每项计划和回执保存在安装机的 `/var/lib/goldenhoop-installer/cluster-plans/`。配置已写入、进程已启动、运行时可接单、沙箱真实执行并回收，是四个不同的结果。只有最后一项证明任务路径可用。

要启动 API 和 worker，请看[集群服务角色的配置与启动步骤（英文）](kubernetes-installation.md#run-the-api-and-worker-together-using-the-signed-installer)，其中列出了所需配置文件、计划核对步骤和启动命令。

组合安装先预览集群计划，再启动本机实例并复核集群目标；集群步骤失败时，本机服务仍保留。不要删数据库重新试。先看回执和两个实例各自的服务地址，再用对应 SDK 发一条命令，核对退出码和 `cleanup: complete`。
