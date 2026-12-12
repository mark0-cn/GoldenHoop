# 从指定模板版本创建沙箱

[English](template-allocations.md) · [发布和管理模板](template-management.zh-CN.md) · [手册首页](README.zh-CN.md)

管理员已经准备好一套 Firecracker 环境时，拿到**模板 ID** 和**版本 ID** 就能创建独立沙箱。即使管理员发布了新版本，你仍可选用状态为 `ready` 的旧版本。每个沙箱有自己的可写根磁盘，文件改动只留在这个沙箱里。

在安装了 `goldenhoop` 和 `jq` 的电脑上打开 Bash，先[连接服务](clients.zh-CN.md#connect)。创建沙箱的密钥需要覆盖整个实例的 `write` 和 `template_use` 权限。查询结果需要对新沙箱有 `read` 权限。管理模板目录另需 `templates` 权限，管理员可以直接把选定的两个 ID 给使用者。

<a name="allocate"></a>

## 指定版本，创建一次

在一个空目录里执行下面的命令。为这次创建选一个唯一的请求键，例如任务编号加一次性随机串。请求键需要 1 到 128 个可见的 ASCII 字符，不含空格。重试同一次请求时沿用这个键，另开一个沙箱时再换新键。

```bash
read -rp 'Template ID: ' template
read -rp 'Version ID: ' version
read -rp 'Unique request key: ' key
goldenhoop templates allocate "$template" --version "$version" \
  --idempotency-key "$key" > allocation.json &&
  jq '{template_id, version_id, version_sha256, operation:.operation.id,
       sandbox:.sandbox.id, state:.sandbox.state, startup:.startup.id}' allocation.json
```

默认情况下命令会等待创建完成。终端会先打印请求键，服务受理后还会打印沙箱 ID、操作 ID，以及模板有启动命令时的执行 ID。把它们记在任务日志里。加 `--no-wait` 可以先拿到受理结果，再按下面的方法查询。

模板版本固定了来源快照、镜像、运行环境、资源、有效期和可选的启动命令。想改这些参数，请让管理员[发布一个新版本](template-management.zh-CN.md#publication-and-recovery)。分配使用根磁盘副本启动新系统，需要接续原有进程时请用[内存与磁盘快照](public-snapshot-restoration.zh-CN.md)。

<a name="verify"></a>

## 确认拿到的是预期环境

如果上一步正常返回了 JSON，执行以下命令。若只拿到了终端打印的沙箱 ID，可以直接把它赋给 `sandbox`，从第二行开始执行。

```bash
sandbox=$(jq -er '.sandbox.id' allocation.json)
goldenhoop templates allocation "$sandbox" |
  jq '{template_id, version_id, version_sha256, operation:.operation.state,
       sandbox:(.sandbox | {id, state, cleanup, expires_at}), startup}'
```

1. 核对 `version_id` 与指定版本相同。如果管理员提供了内容摘要，再比对 `version_sha256`。
2. 等待 `operation=succeeded`、`sandbox.state=running`、`sandbox.cleanup=pending`，检查 `expires_at` 仍在将来。创建操作可能显示为 `snapshot_restore`，因为服务用根磁盘快照建立副本。
3. 如果有 `startup`，核对执行 ID 与受理时相同。一次性命令应为 `succeeded`、退出码 0、`cleanup=complete`。常驻服务显示 `running` 后，再检查应用自己的健康接口。没有启动命令的模板可跳过这一步。

要运行自己的命令还需要 `execute` 权限。如果模板内有 `/bin/echo`，可执行 `goldenhoop exec "$sandbox" -- /bin/echo ready`，确认命令成功并输出 `ready`。

<a name="recovery"></a>

## 请求中断或模板已停用

| 遇到的情况 | 下一步 |
| --- | --- |
| 还没有沙箱 ID 就断线 | 保留原模板 ID、版本 ID 和请求键，重跑同一条 `templates allocate`。原请求已受理时会返回同一沙箱，修改版本并沿用原键会产生冲突。 |
| 有操作 ID，等待超时 | 用 `goldenhoop operation` 加操作 ID 查询，再用 `templates allocation` 读当前状态。等待超时后沙箱可能仍在启动或占用名额。 |
| 创建操作成功，应用却不可用 | 用 `goldenhoop execution` 加原来的启动执行 ID 查看进程结果，再核对沙箱是否已过期。保留错误代码和这两个 ID 以便[排查](diagnostics.zh-CN.md#check-an-installation)。 |
| 管理员正在停用版本 | 停用开始后会拒绝新申请。已受理的沙箱完成独立复制或确认释放之前，服务会保留它所需的源文件。重试原请求仍指向原来的沙箱，即使它已经结束。 |

保存需要的文件后，执行 `goldenhoop delete "$sandbox"` 释放测试沙箱。用 `goldenhoop get "$sandbox"` 确认 `state` 为 `terminated` 或 `failed`，且 `cleanup=complete`。模板和其他使用者创建的沙箱各自管理。

<a name="api-and-clients"></a>

## 在应用中使用

向 `POST /v1/templates/{id}/allocations` 发送 `{"version_id":"版本 UUID"}`，并在请求头中传入 `Idempotency-Key`。用 `GET /v1/sandboxes/{id}/template-allocation` 查询，其中的 `id` 是目标沙箱 ID。Rust 和 Python 同步、异步客户端都提供 `allocate_template_version` 和 `template_allocation`。[客户端重试说明](clients.zh-CN.md#outcomes-retries-and-observation)
