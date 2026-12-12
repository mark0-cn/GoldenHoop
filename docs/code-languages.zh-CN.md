# 让多段代码共享变量

[English](code-languages.md) · [Python SDK 示例](clients.zh-CN.md#python-code-contexts) · [查看运行环境](runtime-capabilities.zh-CN.md)

如果先读取了一份数据，下一步还要继续分析它，可以在同一个沙箱里打开一个**代码上下文**。这个上下文会保留解释器、已导入的库和变量。你可以先执行一段代码，再提交下一段，像在笔记本的几个单元格里工作一样。

一个沙箱里的多个上下文有各自的变量，但共享工作目录和资源额度。如果每项任务需要独立的文件和进程，请用[子沙箱](isolated-sessions.zh-CN.md)。

<a name="clients-and-acceptance"></a>

## 在同一个 Python 环境中执行两段代码

在自己的电脑上[设置服务地址、令牌、运行环境和镜像](clients.zh-CN.md#connect)。下面的示例使用 Bash、`jq` 和 `goldenhoop` 命令行工具。令牌需要有创建、运行、读取和删除权限。

### 1. 看看这台服务器能运行哪些语言

```bash
goldenhoop profiles | jq --arg name "$GOLDENHOOP_PROFILE" \
  '.[] | select(.id == $name) | {id, availability, capabilities, code_languages, reason}'
```

要运行下面的例子，`availability` 应为 `available`，`capabilities` 中应有 `code_contexts`，`code_languages` 中应有 `python`。工作镜像还需要包含 Python 和 IPyKernel。如果没有这些条件，请管理员先[配置语言环境](#actual-capability-gate)。

### 2. 创建沙箱，打开解释器

下面的命令最多使用这个测试沙箱 10 分钟。请在同一个终端中逐段执行，每步成功后再继续。

```bash
set -o pipefail
sandbox=$(goldenhoop create --profile "$GOLDENHOOP_PROFILE" --image "$GOLDENHOOP_IMAGE" \
  --require code_contexts --ttl 600 | jq -er '.sandbox | select(.state == "running") | .id')
context=$(goldenhoop context-create "$sandbox" --language python | jq -er '.id')
goldenhoop context-get "$context"
```

记下沙箱 ID 和上下文 ID。等待 `state` 显示 `ready`，再检查 `spec.language` 是不是 `python`。

### 3. 先保存变量，再读取它

```bash
printf '%s\n' 'value = 40' | goldenhoop code-run "$context" -
printf '%s\n' 'print(value + 2)' | goldenhoop code-run "$context" -
```

两次都应看到 `run.state` 为 `kernel_succeeded`，第二次的 `stdout` 包含 `42`。最后的 `-` 表示从标准输入读代码，也可以换成本机 UTF-8 源文件的路径。每段代码的大小为 1 到 65536 字节。

`code-run` 默认等待 60 秒，输出上限为 1 MiB。可以用 `--timeout` 和 `--output-limit` 分别调整秒数和字节数。需要稍后查询时使用 `--no-wait`，保存返回的运行 ID，之后用 `goldenhoop code-get` 加运行 ID 查看。

### 4. 关闭解释器和测试沙箱

上下文关闭后，内存里的变量会消失。要保留结果，请先写入文件，按[保存结果文件](artifacts.zh-CN.md)处理。以下命令只用于刚才新建的测试环境。

```bash
goldenhoop context-close "$context"
goldenhoop delete "$sandbox"
goldenhoop get "$sandbox" | jq '{state, cleanup}'
```

正常结束后，沙箱记录应显示 `state: terminated` 和 `cleanup: complete`。如果中途创建解释器失败，也请删除本次测试沙箱。只需要结束解释器时，执行第一条即可。

## 其他语言怎么选？

创建上下文时指定语言。比如 Go 用户在 CLI 中使用 `goldenhoop context-create "$sandbox" --language go`。Python 同步和异步 SDK 使用 `CodeContextSpec(language="go")`。Rust 使用 `CodeContextSpec { language: CodeLanguage::Go, ..Default::default() }`。提交和读取结果的过程相同。

| 语言参数 | 镜像里的内核目录 | 项目测试镜像使用的主要依赖 | 套接字命名 |
| --- | --- | --- | --- |
| `python` | 内置启动命令 | Debian IPyKernel | `dash` |
| `java` | `java` | IJava 1.3.0、Java 17、支持本地 IPC 的 JeroMQ | `colon` |
| `go` | `gophernotes` | Gophernotes 0.7.6、Go 1.25.14、C 编译器 | `colon` |
| `typescript` | `tslab` | TSLab 1.0.19、Node 24.22.3 | `colon` |
| `bash` | `bash` | bash_kernel 0.10.0、filetype 1.2.0 | `dash` |
| `javascript` | `jslab` | TSLab 1.0.19、Node 24.22.3 | `colon` |

这些版本来自[项目的测试镜像](../images/languages/Dockerfile)。实际可用语言以服务器的 `code_languages` 为准。程序要导入其他库时，先确认它们已装在所选镜像中。

## 命令中断或执行失败怎么办？

| 现象 | 下一步 |
| --- | --- |
| 收到 `kernel_failed` | 先读解释器返回的错误。普通代码异常后上下文可能仍可用，运行 `goldenhoop context-get "$context"` 查看。 |
| 连接断开，已经有运行 ID | 用 `goldenhoop code-get` 加 ID 查结果。用 `goldenhoop context-events "$context" --after 0` 查看事件，续读时把 0 换成上次读到的序号。 |
| 还没拿到运行 ID | 用 `goldenhoop code-list "$context"` 查原记录。需要重发时，沿用原请求参数和 `--idempotency-key`，避免重复写文件或执行其他操作。 |
| 要停止正在执行的代码 | `goldenhoop code-cancel` 后跟运行 ID。取消会关闭整个上下文，尚未执行的代码也会取消。 |
| 程序启动了，但上下文没有就绪 | 先检查语言、镜像和启动依赖，再查[服务日志](troubleshooting.zh-CN.md#logs)。连接断开时请看实际运行记录，避免把断线当成执行成功。 |

脚本可以根据 `code-run` 的退出码区分结果。0 表示内核报告成功，1 表示内核报告错误，124 表示超时，130 表示取消，125 表示未能确定正常结果或客户端出错。需要了解具体原因时，以返回的运行记录为准。

<a name="actual-capability-gate"></a>

## 管理员怎样启用代码上下文？

在运行 Docker 的 **Linux 服务器** 上准备含有相应内核的可信镜像。将镜像提前放入本机 Docker。为执行任务的后台服务（worker）配置 `--kernel-probe-image`，或在其环境中设置 `GOLDENHOOP_KERNEL_PROBE_IMAGE`，值为已准备好的镜像名称或 ID。按原服务的维护流程重新启动 worker。

启用后，worker 会为每种候选语言单独创建测试沙箱。每个沙箱的有效期为 60 秒，检查时限为 45 秒。它会检查执行身份、两段代码能否共享状态、重试是否只产生一次结果、正确输出和异常，以及解释器和沙箱是否都能释放。

- 只有通过检查的语言会出现在 `code_languages` 中。如果全部失败，服务不会提供 `code_contexts`。
- 只要有一个测试沙箱还没能确认清理完成，这轮语言检查就会中止。先处理未释放的资源，再检查服务。
- 即使测试镜像通过，用户选择的镜像仍需包含对应解释器和工具。服务不会临时拉取缺少的镜像或改用其他语言。

<a name="image-contract"></a>

## 给自己的镜像添加解释器

Python 固定用 `python3 -I -m ipykernel_launcher -f {connection_file}` 启动。其他语言按上表中的目录名称查找 `kernel.json`。先查 `/usr/local/share/jupyter/kernels`，再查 `/usr/share/jupyter/kernels`。配置需要安装在系统目录中。用户主目录、工作区和继承来的 `JUPYTER_PATH` 不参与查找。

例如，使用 TSLab 的 TypeScript 镜像可以在 `/usr/local/share/jupyter/kernels/tslab/kernel.json` 中放入以下内容。

```json
{
  "language": "typescript",
  "argv": ["node", "--experimental-vm-modules", "/opt/tslab/bin/tslab", "kernel", "--config-path", "{connection_file}"],
  "metadata": {"goldenhoop": {"ipc_path_style": "colon"}}
}
```

- 文件必须是大小不超过 64 KiB 的普通文件，不能通过符号链接跳出内核目录。`kernel.json` 本身也不能是符号链接。
- `argv` 必须有 1 到 64 个字符串，每个最多 4096 字节。`{connection_file}` 恰好出现一次。`{resource_dir}` 会换成内核所在的系统目录。程序名用镜像里的绝对路径，或使用固定 PATH 可以找到的名称。
- 可选的 `env` 最多 32 项。参数和环境变量按字面内容传递。每个解释器使用自己独立的 HOME、TMPDIR 和连接文件。Agent 在启动内核时设置 PATH、USER、LANG 和 Jupyter 目录。
- `ipc_path_style` 只接受 `dash`（默认）或 `colon`。两者都使用独立目录下的 Unix 套接字。镜像里的内核必须支持本地 IPC。Agent 为每次连接生成独立的 HMAC 密钥，并检查进程身份、消息和语言。

<a name="kernel-interoperability-details"></a>

## 解释器能安装却启动不了？

| 现象 | 检查方向 |
| --- | --- |
| Java 不能连接 | IJava 需要真正支持本地 IPC 的 JeroMQ。确认对应的 jar 在类路径中排在 IJava 自带实现之前。 |
| Go 导入包后失败 | 检查 Gophernotes 与 Go 工具链版本、Cgo 和 C 编译器。动态导入需要能加载临时编译出的程序。 |
| Go 每次启动都很慢 | 新上下文的 HOME 缓存为空。项目镜像预先用 `GODEBUG=installgoroot=all go install -p 2 std` 安装标准库，并在 Go 内核配置中设置相同选项。 |
| TypeScript 找不到类型，或结果出现两次 | 检查 TSLab 和 Node 类型定义的安装位置。内核可能自动输出最后一个表达式，再显式打印一次就会出现两份输出。 |
| 有进程却始终不显示 `ready` | 内核需要正确回复启动信息，并返回对应的空闲事件。只启动进程、收到第一条消息或断开输出连接都不足以判断就绪。 |

Docker 沙箱的 `/tmp` 上限为 256 MiB，工作区上限为 128 MiB，两者都会占用沙箱内存。编译产物、依赖和运行中的解释器共同使用资源额度。一个沙箱最多同时使用 4 个独立的解释器账号。使用完毕后请关闭上下文。

### 开发者如何复查语言环境？

使用已经准备好的测试镜像，在源码根目录运行以下命令。`--runtime runc` 用于可信的开发测试。已在 Docker 注册 gVisor 时可改成 `--runtime runsc`。

```bash
python3 -B tests/language_contract.py --image goldenhoop-languages-fixture:test \
  --runtime runc --languages go --startup-observations
```

这个例子每 2 秒记录一次 Go 启动状态，每个上下文最多保留 20 次采样，每次最多记录 64 个进程。要检查全部语言，去掉 `--languages go`。管理员在公开测试镜像上可临时设置 `GOLDENHOOP_TEST_BACKEND_DIAGNOSTICS=1`，查看每种语言的启动阶段、耗时和失败记录。

[英文技术说明](code-languages.md#kernel-interoperability-details)还列出了 Jupyter 协议兼容范围、Java 启动消息、Maven 依赖缓存和跨运行环境验证方法。
