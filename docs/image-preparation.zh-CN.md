# 把本地容器镜像转换成 Firecracker 根磁盘

[English](image-preparation.md) · [从准备好的磁盘启动沙箱](native-images.zh-CN.md) · [手册首页](README.zh-CN.md)

管理员可以在 Linux 服务器上把已经下载好的容器镜像转换成 ext4 根磁盘。完成后，你会拿到一串 `prepared:` 开头的镜像引用，可以交给应用创建沙箱。如果你已有这个引用，请直接看[启动和验证](native-images.zh-CN.md#public-create-and-private-handoff)。只给普通 Docker 沙箱准备镜像时，请用[环境模板](agent-workspaces.zh-CN.md#准备环境模板)。

<a name="trusted-rust-source-acquisition"></a>

## 在哪台服务器准备什么

在运行目标实例的 Linux x86-64 服务器上，用管理员账号打开 Bash。以下流程适用于使用本机 SQLite 和本地文件存储的实例，需要 `sudo`、`jq`、Docker 服务端 API 1.53 或更高版本、cgroup v2 和已经注册的 gVisor 运行时 `runsc`。

- 准备配套版本的 `goldenhoop-images` 主机程序和可信的 `image-builder` 转换器镜像。自行构建时，可在已审核的源码目录运行 `cargo build --locked --release -p goldenhoop-images`。转换器使用 [Dockerfile](../images/agent/Dockerfile) 的 `image-builder` 构建目标。提前把主机程序安装到管理员可以执行的位置。
- 让管理员核对本机源镜像和转换器镜像各自的完整 `sha256:` 镜像 ID。源镜像要能提供应用需要的命令和依赖。声明了匿名卷的镜像会被拒绝。
- 准备此实例正在使用的 SQLite 文件和本地文件存储根目录。使用绝对路径，路径及上级目录归 root 所有，其他用户不能写入，路径中不能有符号链接。先核对原文件，填错路径可能会新建另一套数据库。
- 在管理员专用的空目录里保存本次任务信息。下面用 `docker -H` 指向转换服务使用的同一台本机 Docker 引擎。

```bash
umask 077
engine() { sudo docker -H unix:///var/run/docker.sock "$@"; }
engine version --format '{{.Server.Os}}/{{.Server.Arch}} API {{.Server.APIVersion}}'
engine info --format '{{json .Runtimes}}' | jq -e '.runsc'
read -rp 'Existing SQLite file: ' database
read -rp 'Local artifact root: ' blobs
read -rp 'Source image ID (sha256:...): ' source
read -rp 'Trusted builder image ID (sha256:...): ' builder
sudo stat -c '%U %a %n' "$database" "$blobs"
engine image inspect "$source" "$builder" --format '{{.Id}} {{json .Config.Volumes}}'
```

确认两个 ID 和目录都正确。保留足够空间给源文件、转换过程中展开的文件和最终磁盘。下例创建 1 GiB 的磁盘，并生成两个不同的 UUID。`job` 用于查找任务，`generation` 用于标识这一次生成的内容。**只在新建任务时生成一次**。

<a name="durable-converter-parent"></a>

## 启动转换并检查结果

```bash
job=$(cat /proc/sys/kernel/random/uuid)
generation=$(cat /proc/sys/kernel/random/uuid)
disk_bytes=1073741824
printf '%s\n' "$job" "$generation" > image-ids.txt
images() { sudo goldenhoop-images --database "$database" --artifact-root "$blobs" "$@"; }
images prepare --id "$job" --generation "$generation" \
  --source-image "$source" --builder-image "$builder" \
  --disk-bytes "$disk_bytes" > prepare.json &&
  jq -e 'select(.image_ready and .error == null and .provider_cleanup == "complete") |
    {id, generation, image_ready, provider_cleanup}' prepare.json
```

应当看到本次的两个 UUID、`image_ready=true` 和 `provider_cleanup=complete`。此时磁盘已写入本地存储并通过回读校验，转换容器、临时卷和源文件副本也已清理。若命令失败，请保留 `image-ids.txt`、`prepare.json` 和终端错误信息，按[中断恢复](#local-producer-fences-and-explicit-recovery)处理。

<a name="ready-image-consumption-bridge"></a>

## 取得可交给应用的镜像引用

转换器镜像里有一份 `/opt/goldenhoop/inventory.json`，列明转换工具、Agent 和启动程序的版本及校验值。下面从管理员已经核准的转换器镜像单独读取这份清单，再与转换任务的结果比对。`--trusted-inventory` 接受 JSON 文本。

```bash
inventory=$(engine run --rm --network none --read-only --cap-drop ALL \
  --security-opt no-new-privileges=true --label "dev.goldenhoop.image-check=$job" \
  --entrypoint /bin/cat "$builder" /opt/goldenhoop/inventory.json) &&
  images inspect-image --id "$job" --trusted-inventory "$inventory" > inspected.json &&
  image=$(jq -er '.reference | "prepared:\(.id):\(.generation):\(.manifest_sha256)"' inspected.json) &&
  printf '%s\n' "$image"
```

最后一段是整份镜像清单的 SHA-256。管理员还可以用已经准备好的[临时内存文件系统](native-images.zh-CN.md#administrator-policy)检查实际磁盘复制。以下命令会在检查结束后关闭临时副本。

```bash
read -rp 'Private staging directory: ' staging
images verify-image --image "$image" --trusted-inventory "$inventory" --staging-root "$staging" |
  jq -e 'select(.materialized and .anonymous and .descriptor_closed) | {size_bytes, descriptor_closed}'
```

确认 `size_bytes` 与申请的大小相同，`descriptor_closed=true`。这一步检查磁盘内容和交接过程。接下来还要[配置 Firecracker 并实际运行一条命令](native-images.zh-CN.md)。应用只需要打印出的 `prepared:` 引用，数据库、存储目录和转换器清单留在服务器上。

<a name="conversion-boundary"></a>
<a name="input-and-publication-rules"></a>

## 哪些输入会被拒绝？

| 检查项 | 限制和处理方式 |
| --- | --- |
| 根磁盘 | 64 MiB 到 16 GiB，字节数为 4096 的整数倍。给文件系统自身留出空间，并核对服务器的 `max_disk_bytes`。 |
| 源文件 | 服务只导出文件系统，源镜像的入口程序不会运行。未压缩的 tar 最多 8 GiB、20 万个条目，路径必须为相对路径且不超过 4096 字节。稀疏文件、特殊设备、FIFO 和不支持的扩展头会被拒绝。 |
| 转换环境 | 默认使用 `runsc`，需要 1 核 CPU、1 GiB 内存、零交换空间和最多 128 个任务。转换器只挂载只读输入卷和可写输出卷。缺少 `runsc` 时先修复运行时配置。 |
| 来宾系统 | 转换器安装固定的 Agent 和启动程序，把 `/workspace` 设为 `1000:1000`、权限 `02770`。它会清除源文件的 set-ID 权限和扩展属性。依赖这些属性的程序要在来宾系统中重新验证。 |

转换器通过 `mke2fs -d` 离线生成磁盘，用 `e2fsck -f -n` 检查。每个工具限时 180 秒，整个转换器限时 600 秒。最终目录出现、日志停止或单个工具成功，都需要再核对上面的就绪和清理结果。可信开发测试可显式选择 `--runtime runc-development --allow-runc-development`，检查、验证和使用这种磁盘时也必须分别允许开发模式。

<a name="local-producer-fences-and-explicit-recovery"></a>

## 转换中断后怎样恢复

在原服务器、同一次系统启动、原 Docker 引擎和原数据库上处理。先确认上一个执行转换的进程已退出，僵尸进程也要等系统回收。重开终端时，重新设置 `database`、`blobs` 和 `images` 函数，从 `image-ids.txt` 取回原任务 ID。保留数据库旁的 `.goldenhoop-image-*.lock` 文件，服务依赖这些文件识别任务归属。

```bash
job=$(sed -n '1p' image-ids.txt)
images reconcile-image --id "$job"
```

- **已经验证转换输出**。从 `output_verified` 起，服务可核对原磁盘内容，继续上传或清理。它会沿用原任务和原存储对象。恢复上传时，服务从头读取原始数据，逐块核对已保存的内容，从首个缺失的分块继续写入。每块最多 4 MiB，发布前还要核对整个文件的摘要。恢复后重新检查 `image_ready`、`provider_cleanup` 和镜像引用。
- **仍在创建、上传输入或启动**。这些阶段可能无法判断上一次调用是否已经生效。保留原任务和相关资源，检查服务日志。仅在服务明确认定为输入前失败、原进程已退出时，管理员才可用 `images abort-before-input --id "$job"` 清理该失败任务。
- **只做了源文件导出**。独立的 `export` 任务使用 `reconcile-export --id` 和它自己的任务 ID。成功应看到 `archive_ready=true`。如果服务尚未确认原容器已创建，又查不到原容器，结果会继续显示不确定。
- **存储或主机已经变更**。中断恢复只适用于受支持的本地文件系统，包括 ext 系列、XFS、Btrfs、tmpfs 和 overlayfs。S3、NFS、CIFS、FUSE、跨主机恢复和缺少原始锁信息的旧任务需要单独处理。

要永久移除已经完成的磁盘，先停止分配新沙箱并确认所有消费者都已完成独立复制，再运行 `images collect-image --id "$job"`。确认清理完成，原引用将不能再用于创建沙箱。单独导出的源文件使用 `collect-export`。更多转换步骤和历次实测见[英文工程记录](image-preparation.md#actual-private-pipeline-and-produced-disk-kvm-accepted)。
