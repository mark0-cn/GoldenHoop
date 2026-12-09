# 运行第一个沙箱

从 [PyPI 安装 Python SDK](https://pypi.org/project/goldenhoop/0.1.0b1/)，
用它创建沙箱、写入文件、执行命令并确认回收。你可以接入已有服务，也可以用
Docker 和官方发布包在本机启动服务。

[English](quickstart.md) · [Rust 快速开始](quickstart-rust.zh-CN.md)

如果所选版本有 `goldenhoop-install.sh`，也可以用[交互安装向导](interactive-installation.zh-CN.md)配置桌面、离线或集群环境。

<!-- pages:shared start -->

## 1. 启动本机服务

<a name="start-local-service"></a>

<a name="docker-compose"></a>

### 首选：用 Docker Compose 启动发布版

准备 Linux x86-64、Docker Engine、Compose v2、Bash、curl、jq、OpenSSL、tar 和 sha256sum。
在 [Releases](https://github.com/mark0-cn/GoldenHoop/releases) 选择 **Assets** 中有
`goldenhoop-docker.sh` 和 `goldenhoop-compose.yaml` 的版本。新建空目录，按发布说明设置 `GOLDENHOOP_VERSION`，
取值为**带 v 的完整标签**。**v0.1.0-beta.1 尚未提供服务镜像**，使用这一版请跳到[原生安装](#download-release)。

启动脚本会从 [Docker Hub](https://hub.docker.com/r/hlmark0/goldenhoop) 拉取两种镜像：
带 `server-` 前缀的是预装 API、worker 和 CLI 的服务端，普通版本标签是沙箱 agent。
无需在宿主机解压主机包或编译代码。请留出本机端口 18080。示例为可信任务显式启用
`local-runc-dev`；如需 gVisor 隔离，请先[在宿主机的 Docker Engine 注册 runsc](single-host-installation.md#prerequisites)，省略 `--trusted-local`，在 SDK 示例里改用 `local-gvisor`。

<!-- snippet:include compose-start -->
```bash
if [ -z "${GOLDENHOOP_VERSION:-}" ]; then read -rp 'GoldenHoop release tag (with v): ' GOLDENHOOP_VERSION; fi
curl -fsSL --retry 3 --proto '=https' \
  "https://github.com/mark0-cn/GoldenHoop/releases/download/${GOLDENHOOP_VERSION:?set the release tag}/goldenhoop-docker.sh" -o goldenhoop-docker.sh &&
  bash ./goldenhoop-docker.sh up "$GOLDENHOOP_VERSION" --trusted-local
```
<!-- /snippet -->

API 仅监听宿主机的回环地址，只有 worker 能访问 Docker socket。保管好目录中的 `.env`，
重启时复用原令牌。在同一目录执行下方命令，确认所选 profile 显示 `available`。
若服务尚在启动，可再次执行最后一行；用 `docker compose logs api worker` 查看日志。

<!-- snippet:include compose-client -->
```bash
demo=$(mktemp -d /tmp/goldenhoop-demo.XXXXXXXX)
export GOLDENHOOP_ENDPOINT=http://127.0.0.1:18080
GOLDENHOOP_API_TOKEN=$(sed -n 's/^GOLDENHOOP_API_TOKEN=//p' .env)
export GOLDENHOOP_API_TOKEN
goldenhoop() { docker compose exec -T api goldenhoop "$@"; }
goldenhoop profiles | jq '.[] | {id, availability, reason}'
```
<!-- /snippet -->

接下来直接[安装 Python SDK](quickstart.zh-CN.md#2-安装-python-sdk) 或[创建 Rust 项目](quickstart-rust.zh-CN.md#创建-cargo-项目)，
选用发布说明列出的 SDK 版本，跳过下面的原生安装步骤。

### 其他接入方式

**已有服务：**在 Bash 中执行以下命令，按提示输入 API 地址和令牌，然后直接从第 2 步安装 SDK。
示例使用 `local-runc-dev` 运行可信任务，并要求执行节点已缓存 `debian:bookworm-slim`。
如果服务提供其他运行时或镜像，请在示例中换成管理员提供的值。

```bash
demo=$(mktemp -d /tmp/goldenhoop-demo.XXXXXXXX)
read -rp 'GoldenHoop endpoint: ' GOLDENHOOP_ENDPOINT
read -rsp 'GoldenHoop API token: ' GOLDENHOOP_API_TOKEN; printf '\n'
export GOLDENHOOP_ENDPOINT GOLDENHOOP_API_TOKEN
```

**直接安装在宿主机：**使用 x86-64 的 Ubuntu 24.04，准备好 Docker Engine、
Bash、curl、jq、OpenSSL、tar 和 sha256sum，并确认当前用户能运行 Docker 命令。
请保证本机端口 `18080` 空闲，并在同一个 Bash 终端执行演示命令。
本机示例为可信任务启用 Docker 的 `runc`；其他隔离方式见[运行时选型](choose-runtime.zh-CN.md)。

<a name="1-下载发布包并构建-agent-镜像"></a>

<a name="从源码构建主机程序和-agent-镜像"></a>
<a name="download-release"></a>

### 下载主机程序并拉取 Docker Agent 镜像

使用 [v0.1.0-beta.1 发布版](https://github.com/mark0-cn/GoldenHoop/releases/tag/v0.1.0-beta.1)。
Linux 发布包提供 API、Worker 和 CLI；[Docker Hub 镜像](https://hub.docker.com/r/hlmark0/goldenhoop)
提供 Worker 放进沙箱的 Agent，单独拉取它不会启动 API 服务。
以下命令会根据同一份发布清单校验主机包的 SHA-256 和 Docker 镜像 ID，全部成功后再继续。

<!-- snippet:include service-load -->
```bash
demo=$(mktemp -d /tmp/goldenhoop-demo.XXXXXXXX)
release_tag=v0.1.0-beta.1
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

API 在本机接收带认证的请求，Worker 负责运行沙箱。两者共用 SQLite 数据库；
演示的数据库、日志和制品都放在临时目录。

<!-- snippet:include service-start -->
```bash
demo_original_path=$PATH
export PATH="$bin_dir:$PATH"
export GOLDENHOOP_API_TOKEN="$(openssl rand -hex 32)"
export GOLDENHOOP_ENDPOINT=http://127.0.0.1:18080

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

确认 `local-runc-dev` 显示为 `available`。如果 Worker 正在启动，等几秒再查。
API 启动失败时查看 `$demo/api.log`；运行时一直不可用时查看
`$demo/worker.log`。

<!-- snippet:include service-profiles -->
```bash
goldenhoop profiles | jq '.[] | {id, availability, reason}'
```
<!-- /snippet -->

<!-- /pages:shared -->

接下来可以继续用 Python，或用同一套服务运行 [Rust 示例](quickstart-rust.zh-CN.md)。

## 2. 安装 Python SDK

使用带 `venv` 的 Python 3.11 或更新版本（Ubuntu 上安装 `python3-venv`）。
在演示目录的虚拟环境中安装 SDK。下面的版本对应原生安装的 Beta；若使用更新的服务镜像，请替换为该版发布说明里的 pip 版本号。

<!-- snippet:include python-install -->
```bash
python3 -m venv "$demo/venv" &&
  "$demo/venv/bin/python" -m pip install 'goldenhoop==0.1.0b1'
```
<!-- /snippet -->

## 3. 创建并使用沙箱

把下面的代码保存为演示目录（`$demo`）中的 `quickstart.py`：

<!-- snippet:include python-example -->
```python
import os

from goldenhoop import Client, Command, CreateSandbox

with Client(
    os.environ["GOLDENHOOP_ENDPOINT"],
    os.environ["GOLDENHOOP_API_TOKEN"],
) as client:
    spec = CreateSandbox("local-runc-dev", "debian:bookworm-slim", ttl_seconds=300)
    with client.lease(spec) as sandbox:
        sandbox_id = sandbox.id
        message = b"Hello from GoldenHoop\n"
        client.write_file(sandbox_id, "hello.txt", message)

        result = client.run(sandbox_id, Command(["/bin/cat", "/workspace/hello.txt"]))
        if result.execution["state"] != "succeeded" or result.stdout != message:
            raise RuntimeError("The sandbox command did not return the expected output")
        if client.read_file(sandbox_id, "hello.txt") != message:
            raise RuntimeError("The sandbox file did not match")
        print(result.stdout.decode(), end="")

    record = client.sandbox(sandbox_id)
    if record["state"] != "terminated" or record["cleanup"] != "complete":
        raise RuntimeError(f"Cleanup has not completed for sandbox {sandbox_id}")
    print("Sandbox cleanup: complete")
```
<!-- /snippet -->

回到同一个 Bash 终端执行：

<!-- snippet:include python-run -->
```bash
"$demo/venv/bin/python" "$demo/quickstart.py"
```
<!-- /snippet -->

预期输出：

<!-- snippet:include expected-output -->
```text
Hello from GoldenHoop
Sandbox cleanup: complete
```
<!-- /snippet -->

退出沙箱租约时，SDK 会等待回收完成，即使租约内的代码抛出了异常。
若 SDK 报 `CleanupError`，用错误里携带的沙箱 ID 查回收状态，保留 Worker 和数据库，直到可以确认回收完成。

<a name="3-创建执行删除"></a>

## 4. 试用命令行（可选）

如果已安装主机 CLI，可以在同一服务上再创建并删除一个独立的测试沙箱：

<!-- snippet:include cli-run -->
```bash
sandbox_id=$(goldenhoop create --profile local-runc-dev --image debian:bookworm-slim --ttl 300 | jq -er '.sandbox.id')
goldenhoop exec "$sandbox_id" -- /bin/echo 'Hello from GoldenHoop'
goldenhoop delete "$sandbox_id" >/dev/null
goldenhoop get "$sandbox_id" | jq -r '.cleanup'
```
<!-- /snippet -->

应先看到 `Hello from GoldenHoop`，再看到 `complete`，表示沙箱已回收。
如果删除失败，保留 Worker 和数据库，让 Worker 继续处理回收。

<!-- pages:shared finish -->

## 结束演示

<a name="finish-local-demo"></a>

**Docker Compose：**确认沙箱均显示 `cleanup: complete` 后，在安装目录运行
`docker compose down` 停止服务并保留数据库和制品。以后在同一目录用原来的 `.env`
运行 `docker compose up -d` 即可重启；不再使用时可以删除 `$demo` 下的示例文件。
下面停止进程和清理卷的命令仅适用于原生安装。

如果接入的是已有服务，只需删除你创建的临时目录 `$demo`，保持服务运行。
如果在第 1 步启动了本机服务，确认沙箱已回收后，再运行以下命令停止两个进程，
删除演示目录和本次使用的 Agent 卷。拉取的两个镜像会保留在 Docker 缓存中。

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
unset GOLDENHOOP_API_TOKEN GOLDENHOOP_ENDPOINT demo_original_path
```
<!-- /snippet -->

<!-- /pages:shared -->

下一步：[查看场景示例](examples.zh-CN.md)、[接入已有服务](clients.zh-CN.md)，
[选择部署用的运行时](choose-runtime.zh-CN.md)，或在参与开发时[从源码运行快速开始](development/verification.md#run-the-quickstart-from-source)。
