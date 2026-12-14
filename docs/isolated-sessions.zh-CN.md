# 给子任务分配独立的沙箱

[English](isolated-sessions.md) · [选择运行环境](choose-runtime.zh-CN.md) · [调整资源配额](operations.zh-CN.md#quota)

假设一个 AI 助手要并行试两种方案，又不希望两次试验改到同一份文件。可以让它为每个子任务创建一个子沙箱。子沙箱有自己的工作目录、进程、临时文件和资源上限。父任务结束时，可以把剩下的子沙箱一起释放。

如果只是想分几次运行 Python 代码并沿用之前的变量，请用[代码上下文](code-languages.zh-CN.md)。如果只需要记住终端当前的目录，请用[终端会话](sessions.zh-CN.md)。

<a name="public-surface"></a>

## 创建一个父沙箱和一个子沙箱

在你的电脑上准备 Bash、`jq` 和 `goldenhoop`，按[客户端指南](clients.zh-CN.md#connect)填写地址、令牌、运行环境和镜像。示例需要有创建、执行和删除权限的令牌，以及包含 `/bin/echo` 的镜像。建议用一个空闲的测试实例操作。

### 1. 确认支持子沙箱

```bash
goldenhoop profiles | jq --arg name "$GOLDENHOOP_PROFILE" \
  '.[] | select(.id == $name) | {id, availability, capabilities, reason}'
```

找到 `availability` 为 `available` 且 `capabilities` 包含 `isolated_sessions` 的环境。目前这项功能适用于通过检查的本机 Docker 服务。如果没有该选项，先看[管理员需要检查什么](#required-evidence)。

### 2. 给子任务预留资源

下面的父任务自己使用 1 核 CPU、1 GiB 内存和 256 个任务名额，另外给子任务预留同样多的资源。三项 `--child-…` 参数要一起填写。使用同一个 Bash 窗口执行下面的命令，每一步成功后再继续。

```bash
set -o pipefail
parent=$(goldenhoop create --profile "$GOLDENHOOP_PROFILE" --image "$GOLDENHOOP_IMAGE" \
  --ttl 600 --cpu-millis 1000 --memory-bytes 1073741824 --pids 256 \
  --child-cpu-millis 1000 --child-memory-bytes 1073741824 --child-pids 256 \
  --require isolated_sessions | jq -er '.sandbox | select(.state == "running") | .id')
goldenhoop scope "$parent"
```

在结果中，`child_budget` 代表给子任务预留的资源。`allocated_to_children` 是已经分给下级任务的数量。还没创建子任务时，这里的用量应当为零。

### 3. 让子沙箱运行命令

```bash
child=$(goldenhoop isolated-create "$parent" --ttl 300 \
  --feature-limit commands,files | jq -er '.sandbox | select(.state == "running") | .id')
goldenhoop isolated-list "$parent"
goldenhoop scope "$child"
goldenhoop exec "$child" -- /bin/echo ready
```

检查子沙箱的 `parent_id` 和 `root_id` 是否等于刚才的父沙箱 ID，`depth` 应为 1。看到 `ready` 且命令正常退出，说明子任务执行成功。之后可用子沙箱自己的 ID 调用文件和命令接口。父沙箱中的文件需要通过[文件接口](control.zh-CN.md)或[保存结果](artifacts.zh-CN.md)传递。

`--feature-limit commands,files` 限制了这个子沙箱能调用的平台功能。允许执行命令的程序仍可按其文件系统权限写入工作区。需要只读数据时，应另外配置相应存储权限。

### 4. 结束试验

如果还想继续用父沙箱，可以先单独执行 `goldenhoop delete "$child"`。如果两个沙箱都用完了，删除这次创建的父沙箱即可，系统会一起结束它下面的任务。先下载需要保留的文件。

```bash
goldenhoop delete "$parent"
goldenhoop get "$child" | jq '{id, state, cleanup}'
goldenhoop get "$parent" | jq '{id, state, cleanup}'
```

正常删除后，两条记录都应显示 `state: terminated` 和 `cleanup: complete`。如果创建或执行中途失败，先保存终端打印的沙箱 ID、操作 ID 和请求键，用原 ID 查看状态。即使子任务失败，也要把不再使用的父沙箱删除。系统确认资源已释放后，可用名额才会恢复。

<a name="allocation-and-inheritance"></a>

## 怎样算资源和数量上限？

| 这次分配了什么？ | 占用多少？ |
| --- | --- |
| 父任务本身 | 1 核、1 GiB、256 个任务名额。它只能使用自己的这部分。 |
| 给子任务预留的资源 | 另占 1 核、1 GiB、256 个任务名额。即使还没创建子沙箱，这部分也已经计入实例配额。 |
| 创建一个子任务以后 | 机器上的总预留仍为 2 核、2 GiB、512 个任务名额。父子沙箱各占一个沙箱名额。 |

- **多个子任务可以共用预留量**。创建子沙箱时，默认资源为 1 核、1 GiB 和 256 个任务名额。如需拆分，用 `--cpu-millis`、`--memory-bytes` 和 `--pids` 设置每份的上限。服务器的任务数会计入运行时开销，详见[Docker 资源说明](docker.zh-CN.md#resources)。
- **子任务也可以再分配**。下级任务自己的 `resources` 加上它的 `child_budget`，总和必须在父沙箱剩余预留量内。根沙箱深度为 0，最深到 4。每个父沙箱在整个生命周期中最多创建 64 个直属子沙箱，已删除的也计入这 64 个。
- **整个实例还有沙箱数量上限**。默认最多同时占用 16 个名额，管理员可以[在线调整](operations.zh-CN.md#quota)。创建失败后仍在清理的沙箱也会占用名额。
- **运行环境沿用父级**。未指定镜像时也会使用父级镜像。需要不同软件时，可以用 `--image` 指定管理员已准备的另一个兼容镜像。
- **功能范围在创建时确定**。子任务只能使用父级允许、当前运行环境也支持的功能。后来启用的新功能需要在新建的子沙箱里使用。网络默认关闭，实际访问还受[管理员和上级网络策略](network-policy.zh-CN.md)限制。

<a name="lifetime-and-recovery"></a>

## 暂停、到期或断线以后会怎样？

子沙箱最迟在父沙箱到期时结束。暂停父沙箱会暂停下面的任务。恢复父沙箱时，之前被你单独暂停的子沙箱仍保持暂停。暂停期间和 API 停机期间，有效期照常计算。

父沙箱被删除、到期或被确认意外丢失后，系统会依次结束下面的任务。只有相关资源全部释放，父沙箱的 `cleanup` 才会变成 `complete`。如果显示 `unknown`，先查[原任务的诊断记录](troubleshooting.zh-CN.md#cleanup)，让后台服务继续处理。

如果创建时断线，请先用 `goldenhoop isolated-list "$parent"` 查询，再用 `goldenhoop operation` 加操作 ID 查看进度。要重发创建请求，给 `isolated-create` 加上原来的 `--idempotency-key`，并使用完全相同的参数。等待超时后，已提交的子任务仍可能在运行。

## 在应用中使用

| 操作 | HTTP 接口 |
| --- | --- |
| 创建子沙箱 | `POST /v1/sandboxes/{parent}/isolated-sessions`。使用独立的 `Idempotency-Key`，保存返回的沙箱和操作 ID。 |
| 查看直属子沙箱 | `GET /v1/sandboxes/{parent}/isolated-sessions`，可以用 `after` 和 `limit` 翻页。 |
| 查看层级、资源预留和功能范围 | `GET /v1/sandboxes/{id}/scope` |

Rust、Python 同步和异步客户端均可用 `isolated_lease` 管理子任务。离开子任务时请等待释放完成。关闭父沙箱时，系统也会清理仍在运行的下级沙箱。可以参考[客户端示例](../tests/isolated_client_contract.py)。

<a name="required-evidence"></a>

## 管理员需要检查什么？

本机 Docker 的后台服务先检查运行环境，再创建两个临时沙箱，核对资源限制、工作区、进程、共享内存、本地套接字、网络和删除结果。只有这些检查全部通过，才会在 `goldenhoop profiles` 中列出 `isolated_sessions`。

如果功能缺失，先看[服务日志](troubleshooting.zh-CN.md#logs)和 `reason`。如果创建时出现 `quota_exceeded`，分别检查 `scope` 内的剩余预留量、当前层级、直属子沙箱历史数量和实例配额。若父任务已暂停或已到期，先检查它是否还能接收新任务。
