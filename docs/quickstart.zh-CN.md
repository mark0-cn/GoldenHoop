# 运行第一个沙箱

在本机启动 GoldenHoop，再用 Python SDK 创建沙箱、写入文件、执行命令并确认回收。
本机演示使用 Docker 的 `runc` 运行可信任务。

[English](quickstart.md) · [Rust 快速开始](quickstart-rust.zh-CN.md)

**开始前：**使用 x86-64 的 Ubuntu 24.04，安装 Docker Engine，并确认当前用户
能运行 Docker 命令。另需 Bash、curl、jq 和 OpenSSL。发布包要求
glibc 2.38 或更新版本。请保证本机端口 `18080` 空闲，并在同一个 Bash
终端执行下列命令。直接使用发布包，无需克隆仓库或构建镜像。

## 1. 启动本机服务

<a name="1-下载发布包并构建-agent-镜像"></a>

### 加载发布的主机包和 Agent 镜像

校验主机包，并按 digest 从 Docker Hub 拉取 Agent 镜像。命令都成功后再继续。
离线加载镜像和签名校验见
[Alpha 2 发布说明](releases/0.1.0-alpha.2.md#try-the-published-packages)。

```bash
release=v0.1.0-alpha.2
manifest_sha256=adaa234d8b98d18ee7cef116878d59a2a5f49d88cb7989c5823f8825062d147b
demo=$(mktemp -d /tmp/goldenhoop-demo.XXXXXXXX)
mkdir "$demo/download" "$demo/bundle"
url="https://github.com/mark0-cn/GoldenHoop/releases/download/$release"

curl -fsSL --retry 2 --proto '=https' --proto-redir '=https' "$url/GOLDENHOOP-RELEASE.json" -o "$demo/download/GOLDENHOOP-RELEASE.json"
printf '%s  %s\n' "$manifest_sha256" "$demo/download/GOLDENHOOP-RELEASE.json" | sha256sum --check

fetch_asset() {
  local name=$1 digest
  printf '%s  %s\n' "$manifest_sha256" "$demo/download/GOLDENHOOP-RELEASE.json" | sha256sum --status --check &&
    digest=$(jq -er --arg name "$name" '.files[$name].sha256 | select(test("^[a-f0-9]{64}$"))' \
    "$demo/download/GOLDENHOOP-RELEASE.json") &&
    curl -fsSL --retry 2 --proto '=https' --proto-redir '=https' "$url/$name" -o "$demo/download/$name" &&
    printf '%s  %s\n' "$digest" "$demo/download/$name" | sha256sum --check
}

fetch_asset goldenhoop-host-linux-amd64.tar.gz &&
  tar -xzf "$demo/download/goldenhoop-host-linux-amd64.tar.gz" -C "$demo/bundle" &&
  (cd "$demo/bundle" && sha256sum --strict --check SHA256SUMS)

agent_ref=hlmark0/goldenhoop@sha256:d7fbbfb632124bd3d403ae4e0cb05d1c6a49fb4069ede392be1b212946d8d8df
docker pull --platform linux/amd64 "$agent_ref" &&
  agent_image=$(docker image inspect --format '{{.Id}}' "$agent_ref") &&
  docker pull debian:bookworm-slim
```

<a name="2-启动-api-和-worker"></a>

### 启动 API 和 Worker

API 在本机接收带认证的请求，Worker 负责运行沙箱。两者共用 SQLite 数据库；
演示的数据库、日志和制品都放在临时目录。

```bash
export PATH="$demo/bundle/bin:$PATH"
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

确认 `local-runc-dev` 显示为 `available`。如果 Worker 正在启动，等几秒再查。
API 启动失败时查看 `$demo/api.log`；运行时一直不可用时查看
`$demo/worker.log`。

```bash
goldenhoop profiles | jq '.[] | {id, availability, reason}'
```

接下来可以继续用 Python，或用同一套服务运行 [Rust 示例](quickstart-rust.zh-CN.md)。

## 2. 安装 Python SDK

使用带 `venv` 的 Python 3.11 或更新版本（Ubuntu 上安装 `python3-venv`）。
在演示目录的虚拟环境中安装通过校验的 wheel。

```bash
wheel=goldenhoop-0.1.0a2-py3-none-any.whl
fetch_asset "$wheel" &&
  python3 -m venv "$demo/venv" &&
  "$demo/venv/bin/python" -m pip install "$demo/download/$wheel"
```

## 3. 创建并使用沙箱

把下面的代码保存为演示目录（`$demo`）中的 `quickstart.py`：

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

回到同一个 Bash 终端执行：

```bash
"$demo/venv/bin/python" "$demo/quickstart.py"
```

预期输出：

```text
Hello from GoldenHoop
Sandbox cleanup: complete
```

退出沙箱租约时，SDK 会等待回收完成，即使租约内的代码抛出了异常。
若 SDK 报 `CleanupError`，用错误里携带的沙箱 ID 查回收状态，保留 Worker 和数据库，直到可以确认回收完成。

<a name="3-创建执行删除"></a>

## 4. 试用命令行（可选）

保持服务运行，再创建并删除一个独立的测试沙箱：

```bash
sandbox_id=$(goldenhoop create --profile local-runc-dev --image debian:bookworm-slim --ttl 300 | jq -er '.sandbox.id')
goldenhoop exec "$sandbox_id" -- /bin/echo 'Hello from GoldenHoop'
goldenhoop delete "$sandbox_id" >/dev/null
goldenhoop get "$sandbox_id" | jq -r '.cleanup'
```

应先看到 `Hello from GoldenHoop`，再看到 `complete`，表示沙箱已回收。
如果删除失败，保留 Worker 和数据库，让 Worker 继续处理回收。

## 结束演示

确认回收后，停止进程，仅删除本次演示的文件和卷。发布镜像留在 Docker 缓存中。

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
case "$demo" in /tmp/goldenhoop-demo.????????) rm -rf -- "$demo";; esac
unset GOLDENHOOP_API_TOKEN GOLDENHOOP_ENDPOINT
```

下一步：[查看场景示例](examples.zh-CN.md)、[使用其他客户端](clients.md)，
或[选择部署用的运行时](choose-runtime.zh-CN.md)。
