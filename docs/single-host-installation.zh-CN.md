# 用 systemd 在一台 Linux 服务器上安装 GoldenHoop

[English](single-host-installation.md) · [返回安装向导](interactive-installation.zh-CN.md#single-host)

第一次安装，建议在向导里选 **单机沙箱**。这篇指南适合想直接用 systemd 管理服务的管理员。按下面的步骤完成后，API 使用普通账号 `goldenhoop-api` 运行。负责创建沙箱的 worker 使用 root 权限连接 Docker，数据保存在本机 SQLite 和文件目录。

已有服务要换版本时，先看[离线升级步骤](single-host-upgrade.zh-CN.md)。以下命令用于全新安装。

<a name="prerequisites"></a>

## 安装前准备

- 准备 Linux x86-64 服务器，安装 systemd、Docker Engine、Bash、curl、jq、OpenSSL、tar 和 sha256sum。从 beta.5 起程序需要 glibc 2.35 或更高版本。beta.4 需要 glibc 2.38。
- [为 Docker 安装 gVisor](https://gvisor.dev/docs/user_guide/install/)，用 `sudo docker info --format '{{json .Runtimes}}'` 检查是否已注册 `runsc`。这里使用的运行时名称是 `local-gvisor`。
- 确认服务器可访问 GitHub Releases 和 Docker Hub，以便下载程序包、配套的 Agent 镜像和运行命令用的镜像。

<a name="install-and-configure"></a>

## 1. 安装程序和服务配置

在这台服务器上执行[原生主机包的下载和镜像校验命令](quickstart.zh-CN.md#download-release)。下载那段运行完就回到本页。后面由 systemd 启动 API 和 worker。保留这个 Bash 窗口，下面用到的 `bin_dir` 和 `agent_image` 已在该窗口中设置。

```sh
service_dir=$(dirname "$bin_dir")
sudo systemd-sysusers "$service_dir/sysusers.d/goldenhoop.conf"
sudo install -d -o root -g root -m 0755 /usr/local/libexec/goldenhoop
sudo install -d -o root -g root -m 0700 /etc/goldenhoop
sudo install -m 0755 "$bin_dir/goldenhoopd" /usr/local/libexec/goldenhoop/goldenhoopd
sudo install -m 0755 "$bin_dir/goldenhoop" /usr/local/bin/goldenhoop
sudo install -m 0644 "$service_dir/systemd/goldenhoop-api.service" "$service_dir/systemd/goldenhoop-worker.service" /etc/systemd/system/
openssl rand -hex 32 | sudo sh -ec 'set -C; umask 077; cat > /etc/goldenhoop/bootstrap-token'
```

将核对过的镜像 ID 写入 worker 配置。只有 root 可以读取。如果文件已存在，命令会停止，先核对原配置再继续。

```sh
printf 'GOLDENHOOP_AGENT_IMAGE=%s\n' "${agent_image:?download and verify the agent first}" |
  sudo sh -ec 'set -C; umask 077; cat > /etc/goldenhoop/worker.env'
```

API 默认监听 `127.0.0.1:8080`。要改本机端口，可以在 root 持有的 `/etc/goldenhoop/api.env` 中设置 `GOLDENHOOP_LISTEN`。远程使用时，通过本机的 HTTPS 反向代理或 SSH 端口转发连接。systemd 将令牌单独交给 API 进程。

## 2. 启动服务

```sh
sudo systemctl daemon-reload
sudo systemctl enable --now goldenhoop-api.service goldenhoop-worker.service
```

升级和备份时保留以下内容。

| 位置 | 存放什么 |
| --- | --- |
| `/etc/goldenhoop` | 初始管理员令牌和服务配置 |
| `/var/lib/goldenhoop-api/control.db` | API 和 worker 共用的 SQLite 数据库 |
| `/var/lib/goldenhoop-worker/artifacts` | 沙箱任务保存的结果文件 |

<a name="verify-the-installation"></a>

## 3. 检查服务，再运行一次命令

在服务器上运行下面的命令。改过端口时，将两个地址一起改成实际值。令牌通过管道交给 curl。

```sh
sudo sh -ec 'printf "header = \"Authorization: Bearer %s\"\n" "$(cat /etc/goldenhoop/bootstrap-token)"' \
  | curl --config - --fail --noproxy 127.0.0.1 --write-out '\n' \
    http://127.0.0.1:8080/healthz http://127.0.0.1:8080/v1/profiles
```

1. `/healthz` 应返回 `worker_ready: true`，表示处理任务的进程已连接。
2. `/v1/profiles` 中应有 `local-gvisor`，对应的 `availability` 为 `available`。
3. 按[命令行示例](clients.zh-CN.md#cli)创建沙箱，使用本机已下载的镜像。确认命令输出 `ready`。无论命令是否成功，都要删除试用沙箱并核对 `state: terminated` 和 `cleanup: complete`。

验证通过后，可以清理本次临时下载目录 `$demo`。保留已经下载的 Docker 镜像，worker 还会用到它们。

<a name="troubleshoot"></a>

## 服务没有就绪怎么办？

- **返回 401**。确认连接地址和令牌属于同一个实例。查询健康状态和运行时列表也需要令牌。
- **worker 没有就绪或运行时不可用**。先看 `reason` 字段，再运行 `sudo journalctl -u goldenhoop-worker -n 80`。核对 Docker 是否注册了 `runsc`、是否还能找到配置里的 Agent 镜像。
- **创建或删除失败**。检查工作负载镜像是否在本机。保留 worker 和数据库，按[原沙箱 ID 查询](troubleshooting.zh-CN.md#cleanup)。

其他安装方式的差异见[运行时选择](choose-runtime.zh-CN.md)。
