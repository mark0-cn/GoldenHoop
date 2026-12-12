# 在一台服务器上用 Docker 运行沙箱

[English](docker.md) · [首次安装](interactive-installation.zh-CN.md#single-host) · [服务诊断](diagnostics.zh-CN.md)

想在自己的服务器上让 AI 助手执行命令、处理文件，可以在安装向导里选 **单机沙箱**。服务使用 Docker 和 gVisor。浏览器或程序可以运行在 Windows、macOS 或 Linux 上，实际运行沙箱的 Docker 引擎需要是 **Linux x86-64**。

| 你要做什么？ | 选择的运行环境 | 开始前准备 |
| --- | --- | --- |
| 在一台服务器上隔离执行任务 | `local-gvisor` | 在 Docker 中注册 gVisor 的 `runsc`。向导可在支持的系统上安装。 |
| 在开发机上试跑自己信任的代码 | `local-runc-dev` | 在[自定义安装](interactive-installation.zh-CN.md#custom)中明确选择可信开发模式，或由管理员给 worker 配置 `--allow-runc-development`。 |

如果已经有管理员提供的服务地址和令牌，可以直接[连接服务](clients.zh-CN.md#connect)。只用客户端的电脑无需安装 Docker。

## 先检查运行环境和镜像

**在运行 Docker 的服务器上**，用有权管理本机 Docker 的账号执行以下命令。按提示填入准备给任务使用的镜像名称或完整 ID。

```bash
docker info --format '{{.OSType}} {{.Architecture}} {{json .Runtimes}}'
read -rp 'Workload image: ' image
docker image inspect "$image" --format '{{.Os}}/{{.Architecture}} {{json .Config.Volumes}}'
```

检查 Docker 是否运行 Linux 容器。使用 gVisor 时，运行时列表里应有 `runsc`。第二条检查的镜像类型应为 `linux/amd64`，`Volumes` 应为空或 `null`。镜像里声明了需要自动挂载的数据卷时，服务会拒绝创建。运行前请让管理员把镜像下载、构建或导入到实际执行任务的 Docker 引擎中。可以按[环境模板指南](agent-workspaces.zh-CN.md#准备环境模板)准备常用工具。

**在连接服务的电脑上**，按[客户端指南](clients.zh-CN.md#connect)设置环境变量。用下面的命令检查服务提供的运行环境。

```bash
goldenhoop profiles
```

找到想用的名称，查看 `availability` 是否为 `available`。执行任务的后台服务（worker）会真的创建一个临时沙箱，核对运行环境和资源限制，尝试用普通用户执行命令，再暂停、恢复和删除沙箱。检查失败时，先读 `reason` 和[服务日志](troubleshooting.zh-CN.md#logs)。服务只会使用你选的运行环境。

## 运行命令，验证文件能写入

在已经设置好 `GOLDENHOOP_PROFILE` 和 `GOLDENHOOP_IMAGE` 的同一个 Bash 终端执行。以下示例需要 `jq`，镜像内要有 `/bin/sh` 和 `cat`。如果使用的是向导安装的服务，可以在[服务器上直接读取已验证的镜像和配置](quickstart.zh-CN.md#managed-service)。

```bash
set -o pipefail
sandbox=$(goldenhoop create --profile "$GOLDENHOOP_PROFILE" --image "$GOLDENHOOP_IMAGE" \
  --ttl 300 | jq -er '.sandbox | select(.state == "running") | .id')
goldenhoop exec "$sandbox" -- /bin/sh -c 'echo ready > /workspace/hello.txt && cat /workspace/hello.txt'
```

看到单独一行 `ready` 且退出码为 0，说明这个沙箱能写入和读回文件。用完后删除刚才创建的测试沙箱。即使命令执行失败，也要处理已经创建的沙箱。

```bash
goldenhoop delete "$sandbox"
goldenhoop get "$sandbox" | jq '{state, cleanup}'
```

正常删除后应看到 `state: terminated` 和 `cleanup: complete`。如果第一步超时，使用终端打印的沙箱 ID 和操作 ID [查询原来的请求](troubleshooting.zh-CN.md#cleanup)。

<a name="resources"></a>

## 文件写到哪里？可以用多少内存？

| 位置或资源 | 限制和用途 |
| --- | --- |
| `/workspace` | 128 MiB 临时工作区。程序默认在这里运行，删除沙箱前请[保存重要结果](artifacts.zh-CN.md)。 |
| `/tmp` | 256 MiB 临时目录，允许加载编译后的程序。解释器使用自己的临时子目录。 |
| 根文件系统 | 只读。需要的程序和依赖请提前装进镜像。 |
| 内存 | 至少 64 MiB。工作区、临时目录和运行时本身都计入内存上限。两个临时目录的容量不能当成额外内存使用。 |
| `pids` | 至少 16。计数包括服务器上的线程和运行时开销。gVisor 可能在沙箱内的进程数达到这个值之前就用满名额。 |

资源上限对整个沙箱生效，服务不会额外分配交换空间。若出现内存不足、创建进程失败或运行环境意外退出，请查看[实际用量和退出记录](diagnostics.zh-CN.md#check-an-installation)，同时检查内存和任务数。仅凭退出码很难判断是哪一种资源先用完。

## 为什么镜像的启动命令和网络设置没有生效？

GoldenHoop 用自己的 [Agent](agent.zh-CN.md) 管理每条命令。worker 会替换镜像默认的入口程序、启动命令和环境变量，并停用镜像自带的健康检查。服务将受信任的 Agent 放在只读卷里。Docker 管理套接字和平台凭据留在服务器上。

默认采用 Docker 的 `none` 网络。沙箱里有自己的回环接口 `lo`，可供同一沙箱内的程序互相访问。外部网络默认关闭。

- 想从自己的电脑访问沙箱里的网站，请用[服务预览](agent-workspaces.zh-CN.md#preview)。
- 想让沙箱访问指定服务，请先配置[网络访问范围](network-policy.zh-CN.md)。还要由平台代加外部访问令牌时，再配置[外部服务凭据](credentials.zh-CN.md)。
- 想运行多段共享变量的代码，需要管理员配置 `--kernel-probe-image` 或 `GOLDENHOOP_KERNEL_PROBE_IMAGE`，并检查[已通过验证的语言](code-languages.zh-CN.md#actual-capability-gate)。

<a name="expiration-and-cleanup"></a>

## 沙箱到期后怎样释放资源？

暂停中的沙箱也会到期。删除时，服务会核对安装 ID、运行环境、沙箱 ID 和实际容器身份。Docker 短暂报告容器正在删除时，服务会重新检查容器是否还在。只有确认资源已经释放后，可用名额才会恢复。

需要在 API 维护期间独立处理过期容器时，管理员可以在 Docker 服务器上让系统服务管理器运行 `goldenhoop-reaper`。先从[带令牌访问的 `/healthz`](control.zh-CN.md#rest-surface) 核对本次安装的 `installation_id`。下面的操作**会删除该实例已经到期的沙箱和临时启动容器**，包括已暂停的沙箱。请确认选中的是正确实例。

```bash
read -rp 'Installation UUID: ' installation
goldenhoop-reaper --installation-id "$installation" --interval-seconds 1
```

该进程需要 Docker 管理权限，会同时检查本机的两种运行环境。默认每秒扫描一次，`--interval-seconds` 可设为 1 至 300。只执行一次时加 `--once`。Docker 服务不可用或主机停机都会延迟实际删除。遇到 `expiry_scan_failed`，恢复 Docker 连接后重新核实。

worker 重启后会查找原容器并核对归属。请通过 GoldenHoop 管理沙箱，以便它能核对原来的运行记录。安装时使用的 Agent 只读卷会留给后续任务。卸载服务时，请按[卸载步骤](operations.zh-CN.md#remove)处理。

<a name="actual-contract"></a>

## 开发者如何验证 Docker 运行环境？

在空闲的 Linux 测试服务器上准备 Docker、Rust 和仓库源码。以下示例会构建测试镜像、拉取 Debian 镜像并创建临时沙箱。请使用独立测试环境，避免覆盖已有同名标签。

```bash
docker build --label dev.goldenhoop.build=local-agent -f images/agent/Dockerfile -t goldenhoop-agent:test .
docker pull debian:bookworm-slim
cargo run --locked -p goldenhoop-docker --example contract
```

测试默认使用 runc。已注册 gVisor 时，可在运行示例前设置 `export GOLDENHOOP_TEST_RUNTIME=runsc`。设置 `GOLDENHOOP_EVIDENCE` 可以把 JSON 结果写入指定文件。`GOLDENHOOP_WORKLOAD_IMAGE` 可以指定用于验证镜像默认配置的测试镜像。

要另外验证 Python 解释器，先保留上面构建的 Agent 镜像，再执行以下命令。

```bash
docker build -f images/kernel/Dockerfile -t goldenhoop-kernel-fixture:test .
cargo run --locked -p goldenhoop-docker --example context_probe
```

核对执行结果、文件读写、断线重连、暂停恢复、到期删除和测试资源释放情况。第二项测试还检查缺少镜像或依赖、解释器返回错误，以及重新检查失败后是否停止提供该功能。测试结束后，按本次创建的镜像 ID 和标签核对并清理临时镜像。详细实现和历史测试记录见[英文说明](docker.md#actual-contract)。
