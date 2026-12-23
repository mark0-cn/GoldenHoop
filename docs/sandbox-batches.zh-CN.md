# 一次创建多个独立沙箱

[English](sandbox-batches.md) · [手册首页](README.zh-CN.md)

用同一个环境并行测试多组输入时，先在工作台选择模板和规格，查看当前最多可以申请多少台。新版客户端会为较大的批次选择 `POST /v1/workbench/sandbox-batches`。单次请求最多 256 个，实际数量受[资源策略](agent-workspaces.zh-CN.md)和节点余量约束。原接口 `POST /v1/sandbox-batches` 每次接收 1 到 16 个。每个沙箱有独立的 ID、文件和执行结果，整批共用一个到期时间。你还需要分别向各个沙箱提交任务。需要随时领取已经启动的沙箱时，见[预热池](sandbox-pools.zh-CN.md)。

在装有 `goldenhoop` 和 `jq` 的电脑上使用 Bash，[连接已有服务](clients.zh-CN.md#connect)。批量管理需要覆盖整个服务的 `read` 和 `write` 权限，运行命令还需要 `execute`。只持有个别沙箱的访问权时，请让管理员代为管理批次。

<a name="create"></a>

## 申请三个沙箱

下面使用普通单机沙箱的默认资源配置。先用 `goldenhoop profiles` 确认你选择的运行环境可用，支持 `commands` 和 `files`。如果集群规定了资源规格，按管理员给出的值在 `template.resources` 中设置 `cpu_millis`、`memory_bytes` 和 `pids`。

```bash
jq -n --arg profile "$GOLDENHOOP_PROFILE" --arg image "$GOLDENHOOP_IMAGE" '{
  replicas:3,
  template:{profile:$profile, image:$image, ttl_seconds:300,
            required_capabilities:["commands","files"]}
}' > batch.json
batch=$(goldenhoop batch create --request batch.json | jq -er '.id')
printf 'Batch ID: %s\n' "$batch"
```

系统一次检查整批需要的名额和资源。配额不足时，整批申请会被拒绝。配置额外的出站规则还需要 `network` 权限和[网络策略支持](network-policy.zh-CN.md#api-and-clients)。

<a name="members"></a>

## 查看每个沙箱能否运行任务

```bash
goldenhoop batch get "$batch" | jq '.members[] | {
  id:.sandbox.id, state:.sandbox.state, create:.create_operation.state,
  expires_at:.sandbox.expires_at
}'
```

批次创建成功后，每个成员独立启动。对 `create=succeeded` 且 `state=running` 的成员，就可以用它的沙箱 ID 操作。以下命令在第一个已就绪的成员里打印 `ready`。

```bash
sandbox=$(goldenhoop batch get "$batch" | jq -er '
  first(.members[] | select(.create_operation.state=="succeeded" and
    .sandbox.state=="running") | .sandbox.id)') &&
  goldenhoop exec "$sandbox" -- /bin/echo ready
```

有成员启动失败时，查看它的 `create_operation` 和[诊断信息](diagnostics.zh-CN.md)。其他已就绪的成员可以继续使用。用 `goldenhoop batch list --limit 20` 查找批次，结果有 `next_cursor` 时，下一页加 `--after` 和该值。

<a name="cleanup"></a>

## 结束任务并核对清理状态

先保存需要的结果。只删除一个成员可以用 `goldenhoop delete "$sandbox"`，其余成员继续运行。要结束整批，执行以下命令。

```bash
goldenhoop batch terminate "$batch"
goldenhoop batch get "$batch" | jq '.members[] | {
  id:.sandbox.id, state:.sandbox.state, stop:.termination_operation.state,
  cleanup:.sandbox.cleanup
}'
```

重复查询，逐个检查停止操作和沙箱状态。`state` 应为 `terminated` 或 `failed`，并且 `cleanup` 为 `complete`。仍在清理中的成员会继续占用名额。

创建或终止时遇到断线，保留命令打印的 `idempotency_key`，在原命令后加 `--idempotency-key` 和原值重试。请求内容要相同，服务会返回原来的成员和操作 ID。修改数量或镜像属于新申请。
