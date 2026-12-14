# 升级前先在 SQLite 副本上验证

[English](single-host-upgrade.md) · [备份和恢复](operations.zh-CN.md#backup)

本页适用于 Linux 上直接运行的 GoldenHoop 服务。如果你通过向导安装了 Docker 服务，请走[受管 Docker 升级和回退](operations.zh-CN.md#upgrade)。

这里用目标版本的 `goldenhoopd` 读取停写后的 SQLite 数据，并在新目录里生成原始备份、迁移后的数据库和检查结果。你还需要单独备份配置、凭据、结果文件和数据卷。检查完成后，是否切换服务由管理员决定。

## 1. 记下实例 ID，停止写入

1. 暂停接收新任务。等沙箱都已释放、预热池已关闭，所有命令、卷的挂载与卸载、存储操作都已结束。使用桌面时先按[重启或移交桌面服务器](operations.zh-CN.md#desktop-maintenance)操作。
2. 从带令牌访问的 `/healthz` 记录 `installation_id`，再停止 API 和 worker。确认进程已经退出。保留原来的 `control.worker.lock` 文件。
3. 检查数据库旁边是否还有 `-wal`、`-shm` 或 `-journal` 文件。如果有，用原版本恢复并正常关闭数据库。已提交的数据可能还在[预写日志](https://sqlite.org/wal.html)里，手工删除这些文件可能丢失数据。

## 2. 用新版本准备数据库副本

先核对目标程序的来源和 SHA-256。在管理中心选 **升级版本 → SQLite 离线迁移检查**，按提示输入目标程序的绝对路径、摘要、原实例 ID、原数据库版本、数据库路径和全新的输出路径。

手动操作时，在本机文件系统上建一个只有管理员可访问的目录。执行命令的账号需要能读取原数据库并获取 worker 锁。下面展示了数据库结构从 29 迁移到 33 的例子。请把程序路径、`<original-uuid>` 和原数据库版本换成实际值，给每次检查使用新的目录名。

```sh
sudo install -d -o root -g root -m 0700 /var/lib/goldenhoop-upgrade
sudo /path/to/verified/goldenhoopd --database /var/lib/goldenhoop-api/control.db \
  prepare-sqlite-upgrade --installation <original-uuid> --from-schema 29 \
  --output /var/lib/goldenhoop-upgrade/verify-29-to-33
```

## 3. 核对结果和备份

| 输出文件 | 要检查什么 |
| --- | --- |
| `backup.sqlite3` | 与停写后的源文件逐字节相同。按原数据库的保密级别保管。 |
| `migrated.sqlite3` | 新版本完成迁移的副本。 |
| `upgrade.json` | 实例 ID、迁移前后版本和两个文件摘要。核对沙箱、操作、执行、重复请求、结果文件、卷及挂载记录数量。 |

如果程序被强制中止，可能留有 `.goldenhoop-upgrade-*` 临时目录。先确认进程已经结束，再只处理能确定属于这次检查的临时目录，重新运行检查。已有结果也要复核两个文件的摘要。

## 4. 决定是否切换

在隔离环境先验证旧记录和保存的文件，再创建、运行、删除一个新沙箱。正式切换前保留原程序和全部数据。旧程序需要使用原数据库。新服务开始写入后，直接还原旧备份会丢失后续更改，恢复前先核对差异。

<a name="version-change-acceptance"></a>

## 已验证的范围

仓库中的升级检查使用旧源码提交 `40cf9eb7b18b48330749566cff857c152911ba46` 的数据库结构 29，目标为 33。它在真实的 gVisor 沙箱中保存结果，检查迁移后的实例 ID、历史请求、文件内容和新任务，并在新版本接收请求前演练回退。部署时仍应按你实际使用的两个版本检查兼容性，另行验证外部数据卷和集群数据。[发布验证说明](development/release.zh-CN.md)
