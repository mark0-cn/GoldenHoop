# 实例配额与灾难恢复

[English](operations.md)

## 在线调整配额

在支持这项功能的安装向导中选 **13**，或进入控制台概览点击 **调整配额**。使用 CLI 时先安全设置 `GOLDENHOOP_ENDPOINT` 和 `GOLDENHOOP_API_TOKEN`。全局只读凭据可以查询，修改需要管理员引导令牌。把下面的示例保存为 `quota.yaml`，从查询结果取出实例 ID 和修订号，分别设置 `INSTALLATION_ID` 和 `REVISION`。

```yaml
quota:
  max_sandboxes: 500
  cpu_cores: 256
  memory_gib: 1024
  max_pids: 131072
```

```bash
goldenhoop quota get
goldenhoop quota set quota.yaml --installation "$INSTALLATION_ID" --revision "$REVISION"
```

初始上限为 16 个沙箱、16 核、32 GiB 内存、4096 个进程。变更存入实例数据库。申请时在同一事务中检查配额和预留量，回收未确认的沙箱仍占用配额。任何一项低于已预留量，或其他管理员已提交不同修改，整次更新都会被拒绝。重新查询并核对后再改。`used` 和 `available` 的 CPU 单位为毫核，内存单位为字节。实际可调度数量还受节点和运行时限制。

## 创建一致的恢复集

在可信的 Linux 备份主机上选向导 **14** 或使用 CLI。执行 `install -d -m 0700 /srv/recovery` 创建私有仓库，使用独立于生产数据的受保护存储，并与所有源目录分开。从认证后的 `/healthz` 获取真实实例 UUID，按实际路径修改示例，保存到 `/etc/goldenhoop/recovery.yaml`，权限设为 0600。

```yaml
installation_id: 11111111-1111-4111-8111-111111111111
repository: /srv/recovery
sqlite: /var/lib/goldenhoop-api/control.db
directories:
  config: /etc/goldenhoop
  artifacts: /var/lib/goldenhoop-worker/artifacts
```

备份范围由配置逐项指定。必须提供 `config`，按实际情况加入 `snapshots`、`volumes`、`pvc` 和 `node_disks` 等目录。将保留的 PVC、节点磁盘的一致离线副本分别挂载到指定路径。目录仅收录 UTF-8 文件名的普通文件和目录，遇到符号链接或特殊文件会中止。备份可能含凭据，另行保管清单 ID。

使用 PostgreSQL 和 S3 时，把顶层 `sqlite` 换成下面的字段。用私有 `PGSERVICEFILE` 指定两套 libpq 服务，安装匹配的 `psql`、`pg_dump` 和 `pg_restore`，在演练主机预载由摘要固定的 PostgreSQL 镜像。创建时设置 `GOLDENHOOP_ARTIFACT_ACCESS_KEY`、`GOLDENHOOP_ARTIFACT_SECRET_KEY`，临时凭据还需 `GOLDENHOOP_ARTIFACT_SESSION_TOKEN`。只读取本实例的对象前缀。可选顶层字段 `witnesses` 将 `directories/pvc/marker`、`objects/<uuid>` 等相对路径映射到预期的 SHA-256 十六进制值。

```yaml
postgres:
  metadata_service: gh_meta
  journal_service: gh_journal
  drill_image: "postgres@sha256:<digest>"
s3:
  endpoint: https://storage.example.org
  region: us-east-1
  bucket: sandbox-artifacts
```

先排空流量，停止两端控制服务、worker、虚机、存储作业和其他写入方，保持数据库服务和对象存储可读。SQLite 要先完成检查点并正常关闭，残留 WAL、SHM 或回滚日志会阻止备份。`--quiesced` 表示管理员已完成停写，直到创建成功才能恢复写入。逐条执行，每步成功后再继续。

```bash
plan=/etc/goldenhoop/recovery.yaml
id=$(goldenhoop backup create --config "$plan" --quiesced | jq -er .id) || exit 1
goldenhoop backup list --config "$plan"
goldenhoop backup verify "$id" --config "$plan"
goldenhoop backup drill "$id" --config "$plan"
goldenhoop backup restore "$id" --config "$plan" --destination "/srv/restore-$id"
```

校验会核对清单、文件、对象命名空间、目录角色、标记文件和数据库可读性。演练会创建临时副本，检查 SQLite 完整性，或在断网的临时 Docker 容器中实际还原两套 PostgreSQL 数据库。核对实例身份、未完成操作、待回收沙箱和分配日志后，清理演练副本。保留 JSON 结果和 `elapsed_ms` 作为恢复耗时记录。

恢复目标必须是新的绝对路径。将其中的 `payload/directories` 和 `payload/objects` 分别映射回原卷和 `goldenhoop/<installation_id>/` 前缀。在隔离环境使用 `payload/metadata.sqlite`，或用 `pg_restore --exit-on-error --single-transaction` 分别将 `metadata.dump` 和 `journal.dump` 导入空数据库。恢复属主、访问控制和存储绑定。隔离旧实例后只启用一个写入方，核对原 UUID、未完成操作和保留数据，实际创建、执行、删除一个沙箱后再开放流量。

使用本地产物存储时，把 `directories.artifacts` 指向包含 `goldenhoop/<installation_id>/` 的根目录。即使没有配置标记文件，创建时也会按数据库中已提交的摘要核对每一份可用产物。源文件缺失或损坏会阻止生成备份。

## 每周演练最新备份

在演练主机把已校验的 CLI 放到 `/usr/local/bin/goldenhoop`，准备好上述配置。在源码根目录执行以下命令。定时器按本地时间每周日 03:00 运行，错过时会补跑。单独监控服务退出码与最新备份的时间。演练读取已有备份，需预留一份完整副本的空间。

```bash
sudo install -m 0644 packaging/systemd/goldenhoop-backup-drill.{service,timer} /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl start goldenhoop-backup-drill.service
sudo journalctl -u goldenhoop-backup-drill.service -n 20
sudo systemctl enable --now goldenhoop-backup-drill.timer
```
