# 用指定的根磁盘启动 Firecracker 沙箱

[English](native-images.md) · [准备镜像](image-preparation.zh-CN.md) · [手册首页](README.zh-CN.md)

同一台 Firecracker 服务器可以为不同任务使用不同的根磁盘。每个新沙箱都有自己的可写副本。管理员先启用 `prepared_images`，使用者再把管理员提供的镜像引用填入普通的 `image` 参数。

已经拿到 `prepared:` 开头的引用，可以直接跳到[创建沙箱](#public-create-and-private-handoff)。如果服务器只配置了固定根磁盘，请使用管理员提供的 `sha256:` 镜像值，按[固定镜像的安装验证步骤](firecracker-installation.zh-CN.md#verify-the-installation)操作。

<a name="administrator-policy"></a>

## 管理员如何为同一台服务器配置多份镜像

在 [Linux KVM 服务器](firecracker-installation.zh-CN.md#prerequisites)上操作。先完成[离线转换](image-preparation.zh-CN.md#durable-converter-parent)。执行任务的后台服务（worker）要使用转换时的同一套本机 SQLite 数据库、文件存储目录和 Docker 引擎。即使已经生成根磁盘，worker 仍需向本机 Docker 确认转换资源已经释放。

在生成 Firecracker 驱动配置时加入 `prepared_images` 对象。管理进程和 worker 必须使用一致的配置。保留原来的 `artifacts.rootfs` 和 `image` 字段，供固定镜像和启动检查使用。

| 字段 | 怎么填 |
| --- | --- |
| `inventory` | 来自[批准的转换器镜像](image-preparation.zh-CN.md#ready-image-consumption-bridge)的完整 JSON 对象，包含 Agent、启动程序、工具和构建版本。 |
| `max_disk_bytes` | 单份镜像的最大逻辑容量，64 MiB 到 16 GiB，按 4096 字节对齐。 |
| `disk_budget_bytes` | 所有未释放虚拟机初始磁盘大小的总上限，至少能容纳最大镜像和固定根磁盘中的任意一份。正在清理、状态不明的预留也计入。 |
| `staging_root` | 管理员事先准备好的 tmpfs 私有目录，使用绝对路径，归 root 所有，权限 `0700`。上级目录须归 root 所有，禁止组和其他用户写入，路径中不能有符号链接。 |
| `staging_bytes` | 临时复制占用的内存预算，按整 MiB 设置，最大 64 GiB。实际 tmpfs 总容量应在 `max_disk_bytes` 和这个值之间。 |
| `allow_runc_development` | 默认为 `false`。只有明确允许开发模式时，才可使用开发转换器生成的磁盘。 |

下面沿用镜像准备步骤中的 `inventory` 和 `staging` 变量。示例允许单份磁盘最大 1 GiB、所有实例磁盘合计 8 GiB、临时复制占用最多 2 GiB。先核对实际内存和固定磁盘大小。系统还要为来宾内存、每台虚拟机的宿主机开销和管理进程预留空间。

```bash
sudo stat -c '%U %a %n' "$staging"
sudo findmnt -b -T "$staging" -o TARGET,FSTYPE,SIZE,AVAIL
jq -n --argjson trusted "$inventory" --arg path "$staging" '{
  prepared_images:{
    inventory:$trusted, max_disk_bytes:1073741824, disk_budget_bytes:8589934592,
    staging_root:$path, staging_bytes:2147483648, allow_runc_development:false
  }
}'
```

输出是需要合并到驱动配置中的一段 JSON。先检查临时目录所在的文件系统为 `tmpfs`，再按[手动安装说明](firecracker-installation.zh-CN.md#install-and-configure)配置管理进程，启动 worker 时用 `--firecracker-config` 指定驱动配置，`--artifact-root` 指向原存储目录。启用或卸载 tmpfs 由管理员负责。

<a name="public-create-and-private-handoff"></a>

## 创建沙箱，检查启动的是哪份镜像

在装有 `goldenhoop` 和 `jq` 的电脑上打开 Bash，[连接服务](clients.zh-CN.md#connect)。令牌应能创建、读取、执行命令和删除测试沙箱。镜像引用格式为 `prepared:<任务 UUID>:<生成 UUID>:<清单 SHA-256>`。把整串值交给 CLI、Python、Rust 或 HTTP 的 `image` 字段。

先运行 `goldenhoop profiles`，确认 `local-firecracker` 为 `available`。以下资源值适用于允许 500 毫核 CPU、256 MiB 内存和 40 个进程的测试环境。根据管理员提供的上限调整。

```bash
read -rp 'Prepared image reference: ' image
goldenhoop create --profile local-firecracker --image "$image" \
  --ttl 600 --cpu-millis 500 --memory-bytes 268435456 --pids 40 > created.json &&
  jq '{operation:.operation.id, result:.operation.state,
       sandbox:.sandbox.id, state:.sandbox.state, image:.sandbox.image}' created.json
```

核对 `result=succeeded`、`state=running` 和返回的镜像引用。选择镜像中一份有已知内容的文件来验证，例如构建时写入的版本文件。下面要求来宾系统有 `/bin/cat`。

```bash
sandbox=$(jq -er '.sandbox.id' created.json)
read -rp 'Version file in the guest: ' marker
goldenhoop exec "$sandbox" -- /bin/cat "$marker"
```

应看到和该版本匹配的内容，命令退出码为 0。检查结束后，无论命令是否成功，都要删除本次测试沙箱并确认资源已释放。

```bash
goldenhoop delete "$sandbox"
goldenhoop get "$sandbox" | jq '{state, cleanup}'
```

正常应显示 `terminated` 和 `complete`。如果创建时就超时，先使用终端打印的沙箱 ID 和操作 ID [查看实际状态](diagnostics.zh-CN.md#check-an-installation)。

<a name="recovery-and-collection"></a>

## 启动失败、服务重启或镜像要下线时

- **提示镜像不可用**。检查任务是否已就绪、引用中两个 UUID 和清单校验值是否与 `inspect-image` 输出一致。核对管理进程配置的工具清单、磁盘上限和安装 ID。引用已回收时，向管理员索取有效的新引用。
- **临时存储或容量不足**。检查 tmpfs 的类型、容量、剩余空间和目录权限。正在启动的沙箱需要临时复制，已经运行的沙箱仍占用自己的磁盘预算。管理进程最多并行校验两份输入。等已有任务释放资源后再提交新申请。
- **管理进程或 worker 重启**。按[进程恢复步骤](firecracker-installation.zh-CN.md#how-the-installed-supervisor-recovers)核对原沙箱。服务根据保留的镜像清单、进程、虚拟机目录和 cgroup 识别原实例。运行中的磁盘已经写入业务数据，恢复时会使用该实例自己的磁盘。
- **准备回收源镜像**。先停止该引用的新申请，等所有已受理的沙箱完成独立复制或确认释放。管理进程会校验复制内容，启动前关闭临时文件。已完成独立复制的实例可以继续运行。之后按[原任务 ID 回收源磁盘](image-preparation.zh-CN.md#local-producer-fences-and-explicit-recovery)。

服务启动时会实际检查创建、命令、文件、暂停恢复和回收。只有本次检查因容量不足且尚未创建新实例，系统又核实了原配置、同一次主机启动、同一 PID 命名空间、可用的 KVM 和仍在运行的原实例时，才能复用上次完整检查结果。其他检查失败时，先排查 `profiles` 返回的 `reason`。
