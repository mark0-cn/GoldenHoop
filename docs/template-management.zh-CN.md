# 把准备好的环境发布成模板

[English](template-management.md) · [手册首页](README.zh-CN.md)

需要反复从相同的系统文件、依赖和配置启动沙箱时，可以把 Firecracker 根磁盘快照发布成一个固定版本。模板 ID 标识整套环境，版本 ID 确定每次启动使用的内容。要准备普通 Docker 镜像，请使用 `goldenhoop catalog`。

在装有 `goldenhoop` 和 `jq` 的电脑上使用 Bash，[连接已有服务](clients.zh-CN.md#connect)。以下示例使用 `local-firecracker`。管理模板需要覆盖整个服务的 `templates` 和相应的 `read`、`write` 权限。使用模板创建沙箱另需全局 `write` 和 `template_use` 权限，查看创建结果需要目标沙箱的 `read` 权限。

<a name="publication-and-recovery"></a>

## 发布第一个版本

先准备一份[根磁盘快照](public-snapshot-api.zh-CN.md)，把 `GOLDENHOOP_IMAGE` 设置成源沙箱使用的完整镜像标识。检查快照类型为 `rootfs`、状态为 `ready`，再创建一个示例模板。

```bash
read -rp 'Root filesystem snapshot ID: ' snapshot
goldenhoop snapshots get "$snapshot" | jq '{id, kind, state, source_sandbox_id}'
```

下面的默认配置为 1 核、256 MiB 内存、64 个进程，沙箱有效期 300 秒。请根据源快照和服务器允许的规格调整。发布时服务会校验快照内容、镜像和启动配置。

```bash
template=$(goldenhoop templates create demo | jq -er '.template.id')
jq -n --arg snapshot "$snapshot" --arg image "$GOLDENHOOP_IMAGE" '{
  snapshot_id:$snapshot,
  definition:{defaults:{
    profile:"local-firecracker", image:$image,
    resources:{cpu_millis:1000, memory_bytes:268435456, pids:64},
    ttl_seconds:300
  }},
  expected_current:null
}' > version.json
version=$(goldenhoop templates publish "$template" --request version.json | jq -er '.id') &&
  goldenhoop templates version "$template" "$version" | jq '{id, state, version_sha256}'
```

只有 `ready` 的版本可供使用。首次发布时 `expected_current:null` 表示模板还没有当前版本。以后先用 `goldenhoop templates get "$template"` 查看 `current_version`，把确认过的版本 ID 填入 `expected_current` 再发布。这样可以避免两个人同时修改时覆盖对方的选择。

<a name="allocate"></a>

## 按指定版本创建沙箱

```bash
sandbox=$(goldenhoop templates allocate "$template" --version "$version" |
  jq -er '.sandbox.id') &&
  goldenhoop templates allocation "$sandbox" |
    jq '{version_id, version_sha256, sandbox:.sandbox.id, state:.sandbox.state,
         operation:.operation.state, startup:.startup}'
```

核对版本 ID 和内容摘要，确认 `operation=succeeded`、`state=running`。如果模板定义了启动命令，继续检查 `startup.id` 对应的执行结果。常驻服务还要通过应用自己的健康检查。已经分配的沙箱会继续使用原版本。

<a name="retire"></a>

## 用完或遇到错误时

- **发布超时或断线**，保留命令打印的操作 ID 和 `idempotency_key`。用 `goldenhoop operation` 加操作 ID 查询。重试时把相同的 `--idempotency-key` 和原请求交给同一条命令。`--no-wait` 只返回受理结果。
- **版本冲突**，先检查当前版本再决定是否重新发布。`pending`、`unknown` 或旧的 `legacy_unverified` 版本均不可用于新建沙箱。确认快照已就绪，后台服务也已完成对源沙箱的快照处理。
- **只想释放试用的沙箱**，保存工作成果后运行 `goldenhoop delete "$sandbox"`。以后还要复用模板时，到此即可。

要永久停用本次示例的版本和整个模板，先确认其他使用者也不再需要从它新建沙箱，再执行以下命令。停用模板和删除已经创建的沙箱是两项独立操作。

```bash
goldenhoop templates retire-version "$template" "$version"
goldenhoop templates retire "$template"
```

检查返回的版本状态为 `closed`，模板状态为 `retired`。状态不明时，保留原操作 ID，并按[排查步骤](troubleshooting.zh-CN.md)检查后台服务。
