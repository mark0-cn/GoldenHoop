# 让文件在删除沙箱后继续保留

[English](managed-volumes.md) · [手册首页](README.zh-CN.md)

把需要复用的文件存入持久卷，删除沙箱后就可以把同一个卷挂到新沙箱上。持久卷独立占用存储配额，直到你明确删除。若只想下载一次任务结果，可以先看[导出文件](artifacts.zh-CN.md)。

本例由管理员在受信任的 Linux 管理机上操作，需要 Bash、`curl`、`jq` 和 `goldenhoop`。按[连接服务](clients.zh-CN.md#connect)设置 API 根地址、安装管理员令牌和镜像。令牌留在管理机上。以下命令使用 `local-firecracker` 和已准备好的 Firecracker 镜像。先执行 `goldenhoop profiles`，确认该运行环境为 `available`，能力包含 `managed_volumes`。

<a name="create"></a>

## 新建一个 64 MiB 的卷

在同一个 Bash 终端里定义调用 API 的函数。每次新申请用一个新请求键。遇到网络中断，保留原请求键和内容，再查询或重试。

```bash
api() {
  printf 'Authorization: Bearer %s\n' "$GOLDENHOOP_API_TOKEN" |
    curl --silent --show-error --fail-with-body --noproxy '*' -H @- \
      -H 'Content-Type: application/json' "$@"
}
base="${GOLDENHOOP_ENDPOINT%/}/v1"
create_key=$(cat /proc/sys/kernel/random/uuid)
volume=$(api "$base/volumes" -H "Idempotency-Key: $create_key" \
  -d '{"profile":"local-firecracker","capacity_bytes":67108864}' | jq -er '.id') &&
  api "$base/volumes/$volume" | jq '{id, profile, capacity_bytes, state}'
```

记下卷 ID。容量以字节为单位，范围是 4 MiB 到 16 GiB，必须为 4096 的整数倍。收到 HTTP 202 后，如果仍显示 `pending` 或 `provisioning`，只需重复查询 `api "$base/volumes/$volume"`，等状态变为 `ready`。

<a name="mount"></a>

## 挂载后写入一个文件

用下面的函数在创建沙箱时挂载持久卷。第一个参数表示是否只读。这里使用挂载名 `data`，沙箱内的对应目录为 `/workspace/volumes/data`。

```bash
mount_sandbox() {
  jq -n --arg image "$GOLDENHOOP_IMAGE" --arg volume "$volume" --argjson ro "$1" '{
    profile:"local-firecracker", image:$image, ttl_seconds:300,
    resources:{cpu_millis:500, memory_bytes:268435456, pids:32},
    required_capabilities:["managed_volumes","commands"],
    volumes:[{volume_id:$volume, mount_name:"data", read_only:$ro}]
  }' > sandbox.json &&
    api "$base/sandboxes" -H "Idempotency-Key: $2" --data-binary @sandbox.json
}
write_key=$(cat /proc/sys/kernel/random/uuid)
mount_sandbox false "$write_key" > writer.json &&
  jq '{sandbox:.sandbox.id, operation:.operation.id}' writer.json
```

用 `writer.json` 中的操作 ID 和沙箱 ID 分别查询。等到操作为 `succeeded`、沙箱为 `running` 再写文件。

```bash
writer=$(jq -er '.sandbox.id' writer.json)
goldenhoop operation "$(jq -er '.operation.id' writer.json)" | jq '.state'
goldenhoop get "$writer" | jq '.state'
```

```bash
goldenhoop exec "$writer" -- /bin/sh -c 'echo saved > /workspace/volumes/data/check.txt' &&
  goldenhoop delete "$writer"
```

<a name="reuse"></a>

## 用另一个沙箱只读挂载

确认上条命令已成功清理写入用的沙箱，再创建一个只读沙箱。它会获得新沙箱 ID，卷 ID 仍然是原来的。

```bash
read_key=$(cat /proc/sys/kernel/random/uuid)
mount_sandbox true "$read_key" > reader.json &&
  reader=$(jq -er '.sandbox.id' reader.json) &&
  goldenhoop operation "$(jq -er '.operation.id' reader.json)" | jq '.state'
goldenhoop get "$reader" | jq '.state'
```

同样等到 `succeeded` 和 `running`，再读取文件。应当看到 `saved`。

```bash
goldenhoop exec "$reader" -- /bin/cat /workspace/volumes/data/check.txt &&
  goldenhoop delete "$reader"
```

要继续保留文件，到这里就可以了。下次用同一卷 ID 创建沙箱即可。

<a name="cleanup"></a>

## 释放存储空间

**删除卷会清除卷内的数据。** 确认文件已备份，下面查询到的 ID 与本次测试相符，再执行删除。删除请求会阻止新的挂载，已有挂载全部释放后才会回收存储。

```bash
api "$base/volumes/$volume" | jq '{id, capacity_bytes, state}'
```

```bash
api -X DELETE "$base/volumes/$volume"
api "$base/volumes/$volume" | jq '{state, cleanup}'
```

定期重复最后一行。`state=collected` 且 `cleanup=complete` 表示卷已释放。

## 挂载失败时检查什么

- 核对卷和沙箱的运行环境一致，卷为 `ready`。一个沙箱最多挂 8 个卷，ID 和挂载名都要各自唯一。挂载名长 1 到 48 个字符，首字符用英文字母或数字，后续还可用 `-` 和 `_`。
- Firecracker 的可写挂载需要独占卷。原沙箱还在清理时，请等待它释放卷。[Kubernetes CSI](kubernetes-managed-volumes.zh-CN.md) 的受管卷即使只读也只允许一个沙箱挂载，创建时使用对应的集群配置和镜像。
- 卷长期为 `unknown` 或 `deleting` 时，保留卷 ID 和使用它的沙箱 ID，按[诊断指南](diagnostics.zh-CN.md)检查后台服务和存储。卷快照另需 `volume_snapshot` 能力。恢复时会创建独立的新卷，沿用原来的挂载名、容量和读写方式。
