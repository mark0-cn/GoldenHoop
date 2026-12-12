# 用 Python 运行第一个沙箱

[English](quickstart.md) · [Rust 快速开始](quickstart-rust.zh-CN.md)

准备 Bash 和带有 `venv` 的 Python 3.11 及以上版本。本例会写入文件、执行 `cat`、读回文件并确认回收。使用 PowerShell 时请看 [Windows 接入步骤](clients.zh-CN.md#python)。

<!-- pages:shared start -->

## 1. 连接服务

**选择一种方式**，后面的命令都在同一个 Bash 终端执行。每种方式都会创建临时目录，路径保存在 `$demo`。

- **已用向导安装普通沙箱**，在安装主机上读取配置。
- **已有 API 地址和令牌**，直接[填写服务信息](quickstart.zh-CN.md#existing-service)。
- **还没有服务**，先[安装 GoldenHoop](getting-started.zh-CN.md)，也可以[启动临时演示服务](quickstart.zh-CN.md#start-local-service)。

<a name="managed-service"></a>

### 在安装主机上读取配置

如果你用向导安装了 Docker + gVisor 单机沙箱，在服务器的 Bash 里运行下面的命令。它会用 `sudo` 和 `jq` 读取安装时验证过的镜像，把连接信息和令牌存入当前终端的环境变量。

<!-- snippet:include managed-client -->
```bash
dir=/var/lib/goldenhoop-installer/docker
demo=$(mktemp -d /tmp/goldenhoop-demo.XXXXXXXX) &&
GOLDENHOOP_PROFILE=$(sudo jq -er '.profile | select(. == "local-gvisor")' "$dir/receipt") &&
GOLDENHOOP_IMAGE=$(sudo jq -er '.workload_image | select(test("^sha256:[0-9a-f]{64}$"))' "$dir/receipt") &&
GOLDENHOOP_API_TOKEN=$(sudo sed -n 's/^GOLDENHOOP_API_TOKEN=//p' "$dir/.env") &&
test -n "$GOLDENHOOP_API_TOKEN" &&
export GOLDENHOOP_ENDPOINT=http://127.0.0.1:18080 GOLDENHOOP_API_TOKEN GOLDENHOOP_PROFILE GOLDENHOOP_IMAGE
```
<!-- /snippet -->

成功后直接进入第 2 步。若找不到配置文件或使用其他运行环境，请按下方方法填写管理员提供的信息。

<a name="existing-service"></a>

### 填写已有服务的信息

请向管理员获取 API 根地址、能创建沙箱、执行命令、读写文件和删除沙箱的令牌，以及[可用的运行时配置](clients.zh-CN.md)和已准备好的镜像。示例需要镜像内有 `/bin/cat`，命令行示例还会用到 `/bin/echo`。

<!-- snippet:include existing-client -->
```bash
demo=$(mktemp -d /tmp/goldenhoop-demo.XXXXXXXX)
read -rp 'API URL: ' GOLDENHOOP_ENDPOINT
read -rsp 'API token: ' GOLDENHOOP_API_TOKEN
printf '\n'
read -rp 'Profile: ' GOLDENHOOP_PROFILE
read -rp 'Image: ' GOLDENHOOP_IMAGE
export GOLDENHOOP_ENDPOINT GOLDENHOOP_API_TOKEN GOLDENHOOP_PROFILE GOLDENHOOP_IMAGE
```
<!-- /snippet -->

<!-- /pages:shared -->

## 2. 安装 Python SDK

以下版本与[发布版安装向导](download.zh-CN.md#installer)匹配。使用其他版本时，按对应发布说明安装同版 SDK。

<!-- snippet:include python-install -->
```bash
python3 -m venv "$demo/venv" &&
  "$demo/venv/bin/python" -m pip install 'goldenhoop==0.1.0b3'
```
<!-- /snippet -->

## 3. 创建并使用沙箱

将下面的代码保存为 `$demo/quickstart.py`。

<!-- snippet:include python-example -->
```python
import os
from goldenhoop import Client, Command, CreateSandbox

spec = CreateSandbox(os.environ["GOLDENHOOP_PROFILE"], os.environ["GOLDENHOOP_IMAGE"], ttl_seconds=300)
with Client(os.environ["GOLDENHOOP_ENDPOINT"], os.environ["GOLDENHOOP_API_TOKEN"]) as client:
    with client.lease(spec) as box:
        message = b"Hello from GoldenHoop\n"
        client.write_file(box.id, "hello.txt", message)
        result = client.run(box.id, Command(["/bin/cat", "/workspace/hello.txt"]))
        if result.execution["state"] != "succeeded" or result.stdout != message:
            raise RuntimeError(f"Command failed in {box.id}")
        if client.read_file(box.id, "hello.txt") != message:
            raise RuntimeError(f"File mismatch in {box.id}")
    record = client.sandbox(box.id)
    if record["state"] != "terminated" or record["cleanup"] != "complete":
        raise RuntimeError(f"Cleanup unconfirmed for {box.id}")
    print(result.stdout.decode(), end="")
    print("Sandbox cleanup: complete")
```
<!-- /snippet -->

在同一个终端运行。

<!-- snippet:include python-run -->
```bash
"$demo/venv/bin/python" "$demo/quickstart.py"
```
<!-- /snippet -->

命令执行成功且沙箱完成回收后，会看到以下两行。

<!-- snippet:include expected-output -->
```text
Hello from GoldenHoop
Sandbox cleanup: complete
```
<!-- /snippet -->

即使命令出错，退出 `with` 块也会触发回收。如果 SDK 抛出 `CleanupError`，系统还没确认资源已释放。让执行任务的后台服务（Worker）继续运行，用异常中的 `sandbox_id` [查看实例状态](operations.zh-CN.md)。

<a name="3-创建执行删除"></a>

## 4. 试用命令行（可选）

这一步会新建一个沙箱。已安装主机 CLI 或使用下方的 Compose 演示时，可以直接执行测试命令。如果用向导安装了单机沙箱，先在当前终端定义函数，调用服务容器内的 CLI。

```bash
goldenhoop() {
  sudo docker compose -p goldenhoop-managed --env-file "$dir/.env" \
    -f "$dir/compose.yaml" exec -T api goldenhoop "$@"
}
```

使用第 1 步配置的运行时和镜像执行测试。

<!-- snippet:include cli-run -->
```bash
(
  set -euo pipefail
  id=$(goldenhoop create --profile "$GOLDENHOOP_PROFILE" --image "$GOLDENHOOP_IMAGE" \
    --ttl 300 | jq -er '.sandbox.id')
  status=0
  goldenhoop exec "$id" -- /bin/echo 'Hello from GoldenHoop' || status=$?
  goldenhoop delete "$id" >/dev/null
  goldenhoop get "$id" | jq -er 'select(.state == "terminated" and .cleanup == "complete") | .cleanup'
  exit "$status"
)
```
<!-- /snippet -->

看到 `Hello from GoldenHoop` 后，再确认最后一行是 `complete`。若迟迟看不到 `complete`，保持 Worker 运行并[查看实例状态](operations.zh-CN.md)。

<!-- pages:shared finish -->

<a name="start-local-service"></a>
<a name="1-启动本机服务"></a>

## 临时试用服务（仅限可信任务）

已有服务可以直接[结束演示](quickstart.zh-CN.md#finish-local-demo)。临时试用时，**从 Compose 和原生主机包中任选一种**。两种方式均使用 Docker 的 `local-runc-dev` 配置和已缓存的 `debian:bookworm-slim` 镜像。需要 gVisor 隔离时请使用[安装向导](download.zh-CN.md)。

准备 Linux x86-64、Docker Engine、Bash、curl、jq、OpenSSL、tar 和 sha256sum。当前用户需要能运行 Docker，主机上的 `127.0.0.1:18080` 端口应空闲。

<a name="docker-compose"></a>

### Docker Compose

在空目录使用 Compose v2。启动脚本会拉取服务镜像和同版沙箱 Agent，服务镜像中包含 API 和 Worker。v0.1.0-beta.1 尚未提供服务镜像，使用这一版请走[原生主机包](quickstart.zh-CN.md#download-release)路径。

<!-- snippet:include compose-start -->
```bash
(
  set -euo pipefail
  release_tag=v0.1.0-beta.3
  base="https://github.com/mark0-cn/GoldenHoop/releases/download/$release_tag"
  curl -fsSL --retry 3 --proto '=https' "$base/goldenhoop-docker.sh" -o goldenhoop-docker.sh
  curl -fsSL --retry 3 --proto '=https' "$base/SHA256SUMS" |
    awk '$2 == "goldenhoop-docker.sh" {print; n++} END {exit n != 1}' |
    sha256sum --strict -c -
  bash ./goldenhoop-docker.sh up "$release_tag" --trusted-local
)
```
<!-- /snippet -->

保留生成的 `.env` 文件，供以后重启使用。在同一个目录设置客户端并查看服务状态。

<!-- snippet:include compose-client -->
```bash
demo=$(mktemp -d /tmp/goldenhoop-demo.XXXXXXXX)
export GOLDENHOOP_ENDPOINT=http://127.0.0.1:18080
export GOLDENHOOP_PROFILE=local-runc-dev GOLDENHOOP_IMAGE=debian:bookworm-slim
GOLDENHOOP_API_TOKEN=$(sed -n 's/^GOLDENHOOP_API_TOKEN=//p' .env)
export GOLDENHOOP_API_TOKEN
goldenhoop() { docker compose exec -T api goldenhoop "$@"; }
goldenhoop profiles | jq '.[] | {id, availability, reason}'
```
<!-- /snippet -->

等 `local-runc-dev` 显示 `available`，继续运行 [Python 示例](quickstart.zh-CN.md#2-安装-python-sdk)或 [Rust 示例](quickstart-rust.zh-CN.md#创建-cargo-项目)。若启动失败，用 `docker compose logs api worker` 查看日志。

<a name="1-下载发布包并构建-agent-镜像"></a>
<a name="从源码构建主机程序和-agent-镜像"></a>
<a name="download-release"></a>

### 原生主机包

在 Ubuntu 24.04 x86-64 主机下载程序包，按同版发布清单核对主机包的 SHA-256 和 Agent 镜像 ID。

<!-- snippet:include service-load -->
```bash
demo=$(mktemp -d /tmp/goldenhoop-demo.XXXXXXXX)
release_tag=v0.1.0-beta.3
release_url="https://github.com/mark0-cn/GoldenHoop/releases/download/$release_tag"
archive=goldenhoop-host-linux-amd64.tar.gz
receipt="$demo/GOLDENHOOP-DISTRIBUTION.json"
agent_tag="hlmark0/goldenhoop:$release_tag"
bin_dir="$demo/host/bin"

agent_image=$(
  set -euo pipefail
  cd "$demo"
  curl -fsSL --retry 3 "$release_url/GOLDENHOOP-DISTRIBUTION.json" -o "$receipt"
  agent_config=$(jq -er --arg v "${release_tag#v}" 'select(.version == $v) | .image_id' "$receipt")
  curl -fsSL --retry 3 "$release_url/$archive" -o "$archive"
  digest=$(jq -er '.host_archive_sha256' "$receipt")
  printf '%s  %s\n' "$digest" "$archive" | sha256sum --strict --check >&2
  mkdir host
  tar -xzf "$archive" -C host
  docker pull --platform linux/amd64 "$agent_tag" >&2
  local_id=$(docker image inspect --format '{{.Id}}' "$agent_tag")
  if [ "$local_id" != "$agent_config" ]; then
    # A containerd-backed Engine may address this image by its manifest digest.
    pin="hlmark0/goldenhoop@$local_id"
    docker image inspect --format '{{json .RepoDigests}}' "$local_id" | jq -e --arg p "$pin" 'index($p) != null' >/dev/null
    test "$(docker manifest inspect "$pin" | jq -er '.config.digest')" = "$agent_config"
  fi
  docker pull --platform linux/amd64 debian:bookworm-slim >&2
  printf '%s\n' "$local_id"
)
```
<!-- /snippet -->

<a name="2-启动-api-和-worker"></a>

### 启动 API 和 Worker

校验成功后再执行下方命令。两个进程共用临时 SQLite 数据库，API 监听本机回环地址。

<!-- snippet:include service-start -->
```bash
demo_original_path=$PATH
export PATH="$bin_dir:$PATH"
export GOLDENHOOP_API_TOKEN="$(openssl rand -hex 32)"
export GOLDENHOOP_ENDPOINT=http://127.0.0.1:18080
export GOLDENHOOP_PROFILE=local-runc-dev GOLDENHOOP_IMAGE=debian:bookworm-slim

goldenhoopd --database "$demo/control.db" api --bind 127.0.0.1:18080 \
  >"$demo/api.log" 2>&1 &
api_pid=$!
installation_id=$(printf 'header = "Authorization: Bearer %s"\n' "$GOLDENHOOP_API_TOKEN" |
  curl --config - -fs --noproxy 127.0.0.1 --retry 15 --retry-connrefused --retry-delay 1 \
    "$GOLDENHOOP_ENDPOINT/healthz" | jq -er '.installation_id')

env -u GOLDENHOOP_API_TOKEN goldenhoopd --database "$demo/control.db" worker \
  --agent-image "$agent_image" --allow-runc-development \
  --artifact-backend local --artifact-root "$demo/artifacts" \
  >"$demo/worker.log" 2>&1 &
worker_pid=$!
```
<!-- /snippet -->

<!-- snippet:include service-profiles -->
```bash
goldenhoop profiles | jq '.[] | {id, availability, reason}'
```
<!-- /snippet -->

等 `local-runc-dev` 显示 `available`，再运行 [Python 示例](quickstart.zh-CN.md#2-安装-python-sdk)或 [Rust 示例](quickstart-rust.zh-CN.md#创建-cargo-项目)。启动失败时查看 `$demo/api.log` 和 `$demo/worker.log`。

<a name="finish-local-demo"></a>

## 结束演示

确认沙箱回收完成后，再按启动方式收尾。

- **已有服务或向导安装的服务**，保持服务运行。删除 `$demo` 中自己的示例文件，然后关闭终端清除令牌。
- **临时 Compose 服务**，在演示目录执行 `docker compose down`。保留 `.env` 和数据卷，以后可用 `docker compose up -d` 重启。
- **临时原生服务**，在启动 API 和 Worker 的原终端运行下方命令。它会删除本次演示文件及本实例的 Agent 卷。

<!-- snippet:include service-finish -->
```bash
kill "$api_pid" "$worker_pid"
wait "$api_pid" "$worker_pid" 2>/dev/null || true

if [ -n "$installation_id" ]; then
  for volume in $(docker volume ls -q --filter "label=dev.goldenhoop.installation=$installation_id"); do
    labels=$(docker volume inspect --format '{{index .Labels "dev.goldenhoop.installation"}} {{index .Labels "dev.goldenhoop.role"}}' "$volume")
    if [ "$labels" = "$installation_id agent-bundle" ]; then
      docker volume rm "$volume"
    fi
  done
fi
export PATH="$demo_original_path"
case "$demo" in /tmp/goldenhoop-demo.????????) rm -rf -- "$demo";; esac
unset GOLDENHOOP_API_TOKEN GOLDENHOOP_ENDPOINT GOLDENHOOP_PROFILE GOLDENHOOP_IMAGE demo_original_path
```
<!-- /snippet -->

<!-- /pages:shared -->

[更多示例](examples.zh-CN.md) · [管理实例](operations.zh-CN.md) · [从源码验证](development/verification.zh-CN.md#run-the-quickstart-from-source)
