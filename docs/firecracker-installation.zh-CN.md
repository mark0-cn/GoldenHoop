# 在 Linux 服务器上手动安装 Firecracker

[English](firecracker-installation.md) · [用向导安装可休眠桌面](interactive-installation.zh-CN.md#desktop) · [从 Windows 连接](desktop.zh-CN.md#windows)

如果目标是在浏览器里打开云桌面，可以直接选安装向导中的 **可休眠桌面**。如果只想在微型虚拟机里运行命令，选 **自定义安装 → Firecracker 命令模式**。

本页适合要自己配置系统服务的管理员。安装后，本机 API 和执行任务的后台服务（worker）会对外提供 `local-firecracker`。这台服务器上的管理进程负责启动和释放虚拟机。

<a name="prerequisites"></a>

## 1. 检查服务器

- 服务器运行 Linux x86-64，支持读写 `/dev/kvm`，使用 cgroup v2 和 systemd 254 或更高版本。root 能访问 `/proc/1/fd`，即系统服务管理器打开的文件描述符。
- 准备相互匹配的 Firecracker 和 jailer、虚拟机内核及 ext4 根磁盘。根磁盘要包含相匹配的 GoldenHoop 启动程序和 Agent。[已测试的版本](../images/microvm/upstream.json)
- 给本次安装准备独立的数据目录。API 和 worker 使用同一个私有 SQLite 数据库。通过向导安装桌面时，`/opt` 至少留出 3 GiB，`/var/lib` 至少留出 12 GiB。

<a name="install-and-configure"></a>

## 2. 安装管理进程

1. [校验并解压 Linux 安装包](kubernetes-installation.zh-CN.md#verify-the-release-bundle)。单机用到的独立管理进程、镜像工具、虚拟机镜像构建说明和静态链接的启动程序、Agent 都在 Kubernetes 包里。这里可以直接在 Linux 上使用这些文件，无需搭建集群。
2. 将 `bin/goldenhoop-firecracker` 安装到 `/usr/local/libexec/goldenhoop-firecracker`，把 `config/firecracker-instance.service` 放到 `/etc/systemd/system/goldenhoop-firecracker@.service`。
3. 用包里的 `bin/goldenhoopd` 在选定的 SQLite 数据库上启动 API。按[API 服务配置](control.zh-CN.md#run-locally)设置令牌和本机监听地址。带令牌访问 `GET /healthz`，记下 `installation_id`。
4. 把这个 UUID 作为实例名，在 `/etc/goldenhoop/<uuid>/firecracker.json` 中填入相同的 `installation_id`。文件由 root 持有。按下表填写其他设置。

| 字段 | 内容 |
| --- | --- |
| `data_root` | 这套安装独占的新目录 |
| `supervisor` | 管理程序的绝对路径、字节数和 SHA-256 |
| `artifacts` | 分别记录 `firecracker`、`jailer`、`kernel` 和 `rootfs` 的路径、字节数和 SHA-256 |
| `image` | `sha256:` 后接根磁盘的摘要 |
| `max_resources`、`max_ttl_seconds` | 服务器允许的单个沙箱资源上限和最大运行秒数 |

执行 `sudo systemctl daemon-reload`。将 `<uuid>` 替换为上面记录的实例 ID，执行 `sudo systemctl enable --now goldenhoop-firecracker@<uuid>.service`。保持该服务已启用，systemd 才能在计划停机期间保留管理进程需要的系统资源。

最后，在同一数据库上启动 GoldenHoop worker，设置 `--runtime firecracker`，将 `--firecracker-config` 指向上面的 JSON 文件。

<a name="verify-the-installation"></a>

## 3. 确认虚拟机能运行

在[配置好 CLI](clients.zh-CN.md#connect)的终端上使用有权管理测试沙箱的令牌。

1. 访问 `/healthz`，核对安装 ID 和 `worker_ready: true`。
2. 执行 `goldenhoop profiles`，在 `local-firecracker` 那一行确认 `availability` 是 `available`。这表示管理进程和 worker 已完成检查。
3. 使用配置里的 `image` 和上限以内的资源创建沙箱。执行虚拟机中确实存在的命令，核对退出码和输出。即使命令失败，也要删除测试沙箱。用 `goldenhoop get` 核对 `state: terminated` 和 `cleanup: complete`。

<a name="troubleshoot"></a>

## 启动失败怎么办？

先读运行时的 `reason` 和 worker、管理进程的服务日志。确认 KVM 权限、实例 ID、原配置中的路径和文件摘要。

如果管理进程不能恢复或资源迟迟没有释放，保留原数据目录、配置和 systemd 保存的文件描述符。先按[故障恢复说明](#how-the-installed-supervisor-recovers)核对原来那一套服务。

## 快照和恢复占用多少磁盘？

安装镜像、保存快照或恢复桌面时，如果源文件和目标文件位于支持 `FICLONE` 的同一文件系统，服务会对大文件使用写时复制。每个副本有独立文件身份，写入时只为变化的数据块分配新空间。文件系统不支持或跨盘复制时，服务会按原来的流程复制内容，连续的全零区域可以保留为空洞。两种方式都核对文件长度和 SHA-256。

Firecracker 在恢复时使用文件映射按需加载内存页。启动前仍会校验完整性，检查原虚拟机已经停止，并区分原机的一次恢复与管理员明确授权的分叉。快照配额按文件的逻辑大小计算。写时复制节省的物理空间会随工作区写入而减少，请为后续写入留出空间。

<a name="plan-a-dedicated-desktop-restart-or-handoff"></a>

## 重启或迁移独立桌面

**重启**前先休眠所有桌面、释放剩余沙箱，等待正在处理的操作结束。在[管理中心](operations.zh-CN.md#desktop-maintenance)准备重启，或运行 `sudo goldenhoop-desktop prepare-restart`。等到出现 `drained` 再重启机器。回来后用 `sudo goldenhoop-desktop doctor` 核对安装 ID、worker 和运行时，再恢复原工作区。若主机在确认前意外关机，先在原来的环境里核实资源状态。

**迁移到另一台服务器**时，在源端停机前先确定目标机的机器 ID。通过 `prepare-handoff --target-machine-id ID` 指定目标，独占移交原存储、API 数据库、私有状态、配置和 systemd 服务。此流程适用于独立桌面，要求没有挂载原生数据卷，也没有正在升级的管理程序。

两台主机必须能识别原存储的设备和 inode，服务路径、CPU 指纹、内核版本、管理程序和虚拟机文件摘要都要匹配。目标机启动前会核对日志、对象摘要、原版本和 systemd 文件描述符。请保留原始安装记录，避免源端和目标端同时写入。

**归档快照**时，等管理程序返回 `drained`，再选择 S3 归档，填写快照 UUID、桶和 HTTPS 地址。服务器上的 AWS CLI 需要管理员凭据，桶要支持 AES256 服务端加密。工具会上传虚拟机状态、内存和磁盘三个文件，逐个读回验证。

想知道节省了多少空间，可以比较结果中 `storage.memory.raw_bytes` 和 `storage.memory.stored_bytes`，磁盘对应 `storage.disk`。内存或磁盘文件达到 1 MiB 后，工具会跳过全零块，只保存一份重复的数据，并在相邻块之间尝试只记录变化的 4 KiB 页。临时空间足够且整个文件能节省至少 5% 时，才用压缩后的文件。每份归档都能单独还原，请保留本版工具。

**取回缺失文件**前，保留本机的快照清单和日志，按三个原始文件的总大小预留两倍空间。选择取回同一个快照，工具会校验压缩包和每个数据块，再按本机清单核对还原后的文件大小和 SHA-256。旧版未压缩归档也能读取。传输中断时可以用同一个快照 UUID 重试。看到 `staged` 后，使用“修复”启动服务。若已有文件的身份发生变化，请先查明原因。

<a name="upgrade-the-installed-supervisor"></a>

## 只升级管理程序

这个操作在同一台服务器的同一次开机期间完成，保留原有磁盘、运行策略、镜像和 systemd 服务。升级前要确认旧程序和新程序都支持当前虚拟机使用的 Agent 及启动协议。[Firecracker 快照兼容说明](https://github.com/firecracker-microvm/firecracker/blob/main/docs/snapshotting/versioning.md)

1. 将已校验的新旧程序放到两个由 root 管理的可执行路径。保留旧配置，复制一份新配置，只更改 `supervisor.path`、`supervisor.size` 和 `supervisor.sha256`。
2. 暂停 worker 提交新任务。将 `installation` 设成原安装 UUID，`old_config` 和 `candidate_config` 分别设为原配置和新配置的绝对路径，`candidate` 指向新程序。运行下面的命令。

```sh
unit="goldenhoop-firecracker@${installation}.service"
sudo systemctl stop "$unit"
sudo "$candidate" prepare-installed-upgrade --config "$old_config" --candidate-config "$candidate_config"
sudo systemctl show "$unit" -p MainPID -p NFileDescriptorStore
```

检查原服务已停止，原管理程序已完成排空，systemd 仍保留一个命名空间文件描述符。为同一个服务添加 systemd 覆盖配置，先清空 `ExecStart`，再设置为新程序绝对路径及 `manage-installed --installation <原 UUID> --config <新配置路径>`。让 systemd 重新加载配置并启动该服务。

新程序会重新检查原命名空间里的虚拟机、挂载和使用记录。等到安装记录显示 `active`，核对原数据目录、命名空间 ID、新的 `configuration_sha256`、程序摘要和就绪状态，再启动 worker。历史记录会保留已释放虚拟机的安装 ID、沙箱 ID、代数和原日志摘要。

如果安装还处于 `drained`，并且记录里仍有 `supervisor_upgrade`，修复问题后可以用同一个程序和配置重试。要放弃这次升级，先停止服务，运行 `sudo "$candidate" cancel-installed-upgrade --config "$old_config"`，恢复原来的 `ExecStart`，再启动原服务。新版本已完成切换后，旧程序会拒绝启动。

<a name="retire-an-installation"></a>

## 永久停止手动安装的服务

要暂时重启，走[计划重启](#plan-a-dedicated-desktop-restart-or-handoff)。以下操作用于永久停用这套安装，完成后原数据目录不能再次接收任务。

先停止 worker 提交新任务。保持原服务已启用，让 systemd 保留命名空间文件描述符。将 `installation` 设为配置中的实例 UUID，执行下面的命令。

```sh
unit="goldenhoop-firecracker@${installation}.service"
config="/etc/goldenhoop/${installation}/firecracker.json"
sudo systemctl stop "$unit"
sudo /usr/local/libexec/goldenhoop-firecracker request-retirement --config "$config"
sudo systemctl start "$unit"
sudo systemctl show "$unit" -p ActiveState -p MainPID -p NFileDescriptorStore -p Result
```

停止后必须已有 `drained` 记录。`request-retirement` 先登记请求，再由原服务启动时检查。检查通过后，状态先变为 `release_pending`，等系统确认原描述符已释放，才会变成 `retired`。核对 `installation-mount-namespace.json` 中的状态，确认服务已停且保存的描述符数量为零后，再禁用该服务。安装归属记录和保留数据仍会留在原处。

如果检查失败，先看该服务的日志，处理占用原资源的进程或挂载。确认没有主进程、原描述符仍在以后，再启动该服务继续同一个请求。遇到 `start-limit-hit` 时等待限制时间过去，或[重设这一项服务的启动计数](https://www.freedesktop.org/software/systemd/man/latest/systemctl.html#reset-failed%20%5BPATTERN%E2%80%A6%5D)。

<a name="how-the-installed-supervisor-recovers"></a>

## 管理进程中断后怎样恢复

首次启动会创建私有挂载命名空间，并将它的文件描述符交给 systemd 保存。管理程序再次启动时会核对安装 ID、机器本次启动的标识、数据目录和原命名空间。在进程意外退出后，systemd 仍然保留这份描述符，管理程序可以重新进入原来的环境核实虚拟机状态。

如果描述符缺失、由其他服务持有，或者主机已重新启动，管理程序会停止并报告原因。只有从未接收任务的数据目录才允许重新做首次准备。计划停机时，服务会检查虚拟机、资源控制组、挂载和卷的使用记录，全部核实后写入 `drained`。

<a name="tested-configurations"></a>

完整的系统环境、故障恢复测试和升级验证记录见[英文验证说明](firecracker-installation.md#tested-configurations)。
