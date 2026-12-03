# 运行第一个沙箱

在本机启动 GoldenHoop，再用 Python SDK 创建沙箱、写入文件、执行命令并确认回收。
本机演示使用 Docker 的 `runc` 运行可信任务。

[English](quickstart.md) · [Rust 快速开始](quickstart-rust.zh-CN.md)

<!-- pages:shared start -->

## 1. 启动本机服务

<a name="start-local-service"></a>

**开始前：**使用 x86-64 的 Ubuntu 24.04，安装 Docker Engine，并确认当前用户
能运行 Docker 命令。另需 Bash、Git、curl、jq、OpenSSL、用 rustup 安装的 Rust，
以及 C 编译器和链接器（Ubuntu 上可安装 `build-essential`）。请保证本机端口
`18080` 空闲，并在同一个 Bash 终端执行演示命令。

本指南默认从 `main` 构建。已发布的安装包和适用配置见 [GitHub Releases](https://github.com/mark0-cn/GoldenHoop/releases)。

<a name="1-下载发布包并构建-agent-镜像"></a>

### 从源码构建主机程序和 Agent 镜像

API、CLI 和 Docker Agent 均从同一份源码构建。命令全部成功后再继续。
需要其他隔离运行时时，参见[运行时选型](choose-runtime.zh-CN.md)。

<!-- snippet:include service-load -->
```bash
demo=$(mktemp -d /tmp/goldenhoop-demo.XXXXXXXX)
git clone --no-local --depth 1 --no-tags \
  "${GOLDENHOOP_QUICKSTART_SOURCE:-https://github.com/mark0-cn/GoldenHoop.git}" "$demo/source"
(cd "$demo/source" && cargo build --locked --target-dir "$demo/target" \
  -p goldenhoop-control --bin goldenhoopd -p goldenhoop-cli --bin goldenhoop)

agent_ref="goldenhoop-quickstart:${demo##*.}"
docker build --build-arg VALIDATE_WORKSPACE=0 --label "dev.goldenhoop.quickstart=$demo" \
  -f "$demo/source/images/agent/Dockerfile" -t "$agent_ref" "$demo/source"
agent_image=$(docker image inspect --format '{{.Id}}' "$agent_ref")
docker pull debian:bookworm-slim
```
<!-- /snippet -->

<a name="2-启动-api-和-worker"></a>

### 启动 API 和 Worker

API 在本机接收带认证的请求，Worker 负责运行沙箱。两者共用 SQLite 数据库；
演示的数据库、日志和制品都放在临时目录。

<!-- snippet:include service-start -->
```bash
demo_original_path=$PATH
export PATH="$demo/target/debug:$PATH"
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
在演示目录的虚拟环境中安装同一份源码中的 SDK。

<!-- snippet:include python-install -->
```bash
python3 -m venv "$demo/venv" &&
  "$demo/venv/bin/python" -m pip install "$demo/source/sdk/python"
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

保持服务运行，再创建并删除一个独立的测试沙箱：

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

确认回收后，停止进程，删除本次演示的文件、卷和 Agent 镜像。共享的工作负载镜像留在 Docker 缓存中。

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
if [ -n "$agent_ref" ] &&
  [ "$(docker image inspect --format '{{index .Config.Labels "dev.goldenhoop.quickstart"}}' "$agent_ref" 2>/dev/null)" = "$demo" ]; then
  docker image rm "$agent_ref"
fi
export PATH="$demo_original_path"
case "$demo" in /tmp/goldenhoop-demo.????????) rm -rf -- "$demo";; esac
unset GOLDENHOOP_API_TOKEN GOLDENHOOP_ENDPOINT demo_original_path
```
<!-- /snippet -->

<!-- /pages:shared -->

下一步：[查看场景示例](examples.zh-CN.md)、[接入已有服务](README.zh-CN.md#接入已有服务)，
或[选择部署用的运行时](choose-runtime.zh-CN.md)。
