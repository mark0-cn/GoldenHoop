# 沙箱删了，怎样取回任务写的文件？

[English](artifacts.md) · [连接服务](clients.zh-CN.md)

任务把分数写进了 `/workspace/result.txt`。沙箱五分钟后过期，你明天还要这个文件。趁沙箱还在运行，把文件保存为产物（artifact）。等产物变为 `available`，就可以删除沙箱。以后下载用的是**产物 ID**，原来的工作区路径会随沙箱一起消失。

一个产物保存一个文件，上限 **16 MiB**。如果下一次任务还要挂载并修改整块数据，用[托管卷（英文）](managed-volumes.md)；如果要接着运行原来的命令，见[从内存快照恢复](public-snapshot-restoration.zh-CN.md)。

<a name="public-contract-and-clients"></a>

## 保存结果，删除沙箱，再下载

准备 Bash、jq 和 Linux 发布包中的 CLI。把 CLI 装在**接收下载文件的机器**上；如果用的是快速开始里的 `docker compose exec` 命令，文件会写进服务容器。先[配置服务地址和令牌](clients.zh-CN.md#cli)。下面使用 `local-gvisor` 和执行节点已缓存的 Debian 镜像，也可以换成管理员提供的 profile 和镜像。

先为这个例子创建一个沙箱，再写入结果。加上 `--require artifacts` 后，如果 worker 的产物存储不可用，创建时就会报错。

```bash
set -o pipefail
sandbox_id=$(goldenhoop create --profile local-gvisor --image debian:bookworm-slim \
  --require artifacts --ttl 300 | jq -er '.sandbox.id')
goldenhoop exec "$sandbox_id" -- /bin/sh -c 'printf "score=42\n" > /workspace/result.txt'
```

保存时传相对于工作区的路径 `result.txt`。CLI 会先把恢复所需的信息打印到 stderr，再等待存储端确认内容。下面从返回的 JSON 里取出产物 ID；沙箱删除后仍能用它下载。

```bash
artifact_id=$(goldenhoop artifact-capture "$sandbox_id" result.txt --name result.txt \
  --idempotency-key save-score | jq -er 'select(.state == "available") | .id')
```

保存成功后，删除刚创建的沙箱，确认 worker 已经回收它：

```bash
goldenhoop delete "$sandbox_id" >/dev/null &&
  goldenhoop get "$sandbox_id" | jq -e '.state == "terminated" and .cleanup == "complete"'
```

看到 `true` 后，把结果下载到新的本地目录：

```bash
download_dir=$(mktemp -d)
goldenhoop artifact-download "$artifact_id" "$download_dir/result.txt" &&
  cat "$download_dir/result.txt"
```

文件里应该只有一行 `score=42`。CLI 在写入前核对大小和 SHA-256；目标文件已存在时不会覆盖。确认不再需要存储端的副本后，单独删除产物：

```bash
goldenhoop artifact-delete "$artifact_id" --idempotency-key remove-score |
  jq -e '.state == "deleted" and .cleanup == "complete"'
```

下载到本机的文件会保留。看完结果后，可以删除这个文件，再删除刚才创建的空目录。

<a name="durable-recovery-and-cleanup"></a>

## 中途断线，先查哪条记录？

- **没收到保存请求的回复：**对同一沙箱用原路径、显示名称和幂等键重试。即使沙箱已过期，完全相同的请求也会返回原产物。已经拿到 ID 就直接运行 `goldenhoop artifact-get "$artifact_id"`；只记得来源沙箱，可以用 `goldenhoop artifact-list --sandbox "$sandbox_id"` 找回记录。
- **worker 重启了，保存还没完成：**先保留源文件。worker 会先查存储里是否已经有那份内容；若对象确实不存在，才回到运行中且未过期的沙箱重读。文件改过就不能替代原内容；沙箱暂停时可能需要先恢复。可以[顺着 worker 的恢复过程排查](development/storage.zh-CN.md)。
- **查得到记录却下载失败：**元数据在控制数据库里，下载还需要 worker 在线并能访问原存储。先查这两项，再决定是否需要重跑任务。
- **删除失败或回收状态不明：**查看产物的 `state`、`cleanup` 和 `error`。服务受理删除后便停止接受新的下载；worker 确认对象不存在，才会记为回收完成。迟到的写入由后续清理处理。一个安装实例最多保留 **256** 份产物，尚未确认回收的也占名额。

## 从 HTTP 或 SDK 调用

| 请求 | 拿到响应后做什么 |
| --- | --- |
| `POST /v1/sandboxes/{id}/artifacts`，正文为 `{"path":"result.txt","name":"result.txt"}` | 从 `202` 响应保存产物 ID 和操作 ID。等到 `available` 再释放源沙箱。 |
| `GET /v1/artifacts/{id}` | 查状态、字节数、SHA-256 和回收结果。 |
| `GET /v1/artifacts/{id}/content` | 读取校验过的文件内容，类型是 `application/octet-stream`。 |
| `GET /v1/artifacts?sandbox_id=UUID&limit=100` | 按来源分页列出产物。需要下一页时把 `next_cursor` 作为 `after` 传回。 |
| `DELETE /v1/artifacts/{id}` | 等待返回的操作结束，再确认产物状态为 `deleted`、回收状态为 `complete`。 |

保存和删除都要带 `Idempotency-Key`。显示名称默认为 `artifact.bin`，不能用路径作为名称。Rust 和 Python SDK 的 `capture_artifact` 会等到产物可下载，`artifact_bytes` 负责校验下载内容。关闭沙箱租约或取消本地等待，都不会删除已保存的产物。

<a name="configuration"></a>

## 为 worker 配置存储

单机使用 SQLite 时，默认把产物放到数据库旁的私有目录 `artifacts`。需要换目录，应在**首次使用前**设置 `--artifact-root` 或 `GOLDENHOOP_ARTIFACT_ROOT`。在 Unix 上，存储根目录不能给同组或其他用户任何权限，也不能是符号链接。上级目录要由管理员控制，不要把这个目录挂进沙箱。

使用兼容 S3 的存储时，先创建专用桶，再给 worker 设置 `--artifact-backend s3`、`--artifact-endpoint`、`--artifact-bucket` 和 `--artifact-region`。远程端点须用 HTTPS；只有回环地址允许 HTTP。在 worker 的环境里设置 `GOLDENHOOP_ARTIFACT_ACCESS_KEY` 和 `GOLDENHOOP_ARTIFACT_SECRET_KEY`，临时凭据还要设置 `GOLDENHOOP_ARTIFACT_SESSION_TOKEN`。worker 不会读取环境中已有的 AWS 身份，也不会因为 S3 连不上而改存本地。PostgreSQL 部署要求使用 S3；集群配置见 [Kubernetes 安装](kubernetes-installation.zh-CN.md)。

可以为同一后端轮换凭据。已有数据库不能直接换存储目录、端点、区域或桶：数据库中的产物 ID 仍指向原来那批对象。

<a name="actual-validation"></a>

worker 会先实际写入、读取、列举和删除对象，再对外声明支持产物。[存储测试](../tests/artifact_contract.py)使用固定版本的 RustFS，其他兼容 S3 的实现仍需在目标环境验证。开发者改动恢复或清理逻辑时，可从[存储架构](development/storage.zh-CN.md)和[公共 API 测试](../tests/api_contract.py)入手。
