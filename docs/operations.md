# Manage an installation

<a name="installation-quotas-and-recovery"></a>

[简体中文](operations.zh-CN.md) · [Troubleshooting](troubleshooting.md) · [Install more components](interactive-installation.md)

<a name="manage"></a>

## Open the management menu

Rerun the original installer on the Linux server. For the shell version, run `sudo bash goldenhoop-install.sh` from the directory containing the script. The installer opens **管理中心** when it finds an installation. You can also choose **自定义安装 → 管理已有安装** (custom installation → manage).

| Task | Choose |
| --- | --- |
| Find the console address, token file location and Windows tunnel command | **查看连接** (connection details). For a joined worker, use the control node. |
| Check availability and errors | **服务状态与日志** (status and logs). After checking the API, [run a command](getting-started.md#first-sandbox). |
| Start, stop, restart or repair local services | **启停与重启** (service controls). Pause submissions and wait for work to finish. [Prepare desktops](#desktop-maintenance) first. |
| Change [resource limits](#quota) or [manage nodes](#nodes) | **资源配额** (quota) or **集群节点管理** (cluster nodes) |
| [Save data](#backup), upgrade or [roll back](#upgrade) | **备份与恢复** (backup and recovery) or **升级版本** (upgrade) |
| Connect an AI assistant, build images or enable desktop networking | **配置 Agent 工具** (configure agent tools). See [agent workspaces](agent-workspaces.md). |
| Add components or [remove a local service](#remove) | **添加或移除组件** (add or remove components) |

After a cluster interruption, select **自动修复并继续安装** (repair and resume) or press **M** to manage other services. Connection and quota actions appear for ready services. If several are available, choose the target endpoint before changing quotas. Check external clusters using their kubeconfig. Repairing a local Docker installation reuses existing credentials and volumes. For read-only inspection, choose **服务状态与日志**.

<a name="tokens"></a>

## Issue a key to a user or application

As administrator, [open the console](getting-started.md#console) with the installation's bootstrap token and choose **API 密钥** (API keys).

1. Choose read-only, read and execute, or read, write and execute. For one existing sandbox, enter its ID. Applications creating their own sandboxes need the corresponding installation-wide permissions.
2. Set the lifetime and select **签发密钥** (issue key). The token appears once. Deliver it securely and keep the key ID for later.
3. When rotating, verify an authorized action with the new token. Enter the old ID under **查询与撤销** (inspect and revoke), check its scope with **检查密钥**, then select **撤销密钥** (revoke).

<a name="quota"></a>

## Adjust the installation budget

Choose **资源配额** in the management menu or **运行概览 → 调整配额** in the console. The defaults are 16 sandboxes, 16 CPU cores, 32 GiB of memory and 4096 processes in total. Installation-wide read keys can inspect the limits. Use the bootstrap token for changes.

For the CLI, [connect to the service](clients.md), then run `goldenhoop quota get`. Set `INSTALLATION_ID` and `REVISION` to the returned installation ID and revision. Adjust this example and save it as `quota.yaml`.

```yaml
quota:
  max_sandboxes: 500
  cpu_cores: 256
  memory_gib: 1024
  max_pids: 131072
```

```bash
goldenhoop quota set quota.yaml --installation "$INSTALLATION_ID" --revision "$REVISION"
goldenhoop quota get
```

The last query should show the revised limits. Capacity returns once resource cleanup is confirmed. A decrease below current reservations or a concurrent edit will reject the update. Read the values again before retrying. CPU is in millicores and memory in bytes under `used` and `available`. Actual placement also depends on available node capacity.

<a name="nodes"></a>

## Add, maintain and remove workers

To add a host, [join the dedicated K3s cluster](interactive-installation.md#join-node). The following actions apply to worker nodes joined and confirmed by this installer.

- **Temporary maintenance.** On the control node choose **集群节点管理 → 在控制节点管理工作节点和加入文件**. Cordon the node, drain workloads and uncordon after maintenance. Evictions honor Pod disruption budgets. Standalone Pods, temporary local volumes and unsupported volumes may block eviction. Handle DaemonSet and mirror Pods separately.
- **Permanent removal.** After the administrator confirms the node has no Pods, generate a removal request on the control node and securely transfer it to the worker. On the worker, choose **集群节点管理 → 从集群移除这台工作节点** (remove this worker) and supply the request file. The installer checks service identity and an empty container runtime, disables autostart, stops the node service and writes a receipt.
- **Confirm removal.** Securely return the receipt to the control node and confirm removal. The installer uses the original Node UID to delete the node object. Data stays on the worker. After interruption or a mismatch, keep the node cordoned while reviewing both records.

<a name="monitoring"></a>

## Check health and capacity

Use **运行概览** (overview) and **集群与节点** (cluster and nodes) in the console. To estimate how much work you can admit, [collect node usage and reserve capacity](agent-workspaces.md#cluster-capacity).

| Endpoint | What to look for |
| --- | --- |
| `/livez` | `204` means the API responds. |
| `/readyz` | Use a read key. `204` means metadata and the worker are ready. For `503`, [check logs](troubleshooting.md#logs). |
| `/metrics` | Use a dedicated installation-wide read key. Scrape one active endpoint per installation. |

Load the [Prometheus rules](../packaging/monitoring/alerts.yaml) and import the [dashboard](../packaging/monitoring/grafana.json) into Grafana. See [monitoring](diagnostics.md#monitor-operations) for scrape settings, metrics and OpenTelemetry tracing.

<a name="backup"></a>

## Choose what to back up

| Situation | Under **备份与恢复** (backup and recovery), choose |
| --- | --- |
| Restore or upgrade an installer-managed Docker service | [受管 Docker 数据卷、备份与回滚](#upgrade) (Docker volumes, backup and rollback) |
| Back up configuration, databases, files, snapshots, volumes or object storage | [整体备份、恢复到新目录或隔离演练](#full-backup) (full backup, staging or drill) |
| Restart, hand off or recover a dedicated desktop host | [独立桌面的快照、归档与移交](#desktop-maintenance) (desktop snapshots and handoff) |

<a name="full-backup"></a>

## Prepare a consistent recovery set

Choose **整体备份** (full backup) or use the CLI on a trusted Linux backup host. Create a private repository outside all sources with `install -d -m 0700 /srv/recovery`. Keep it on protected storage separate from the installation. Record the real UUID reported by authenticated `/healthz`. Adapt the paths and save the plan as `/etc/goldenhoop/recovery.yaml` with mode 0600.

```yaml
installation_id: 11111111-1111-4111-8111-111111111111
repository: /srv/recovery
sqlite: /var/lib/goldenhoop-api/control.db
directories:
  config: /etc/goldenhoop
  artifacts: /var/lib/goldenhoop-worker/artifacts
```

The plan defines the entire scope. Include a `config` directory and add every required `snapshots`, `volumes`, `pvc` and `node_disks` directory under its own name. Mount retained PVCs and node disks as consistent offline copies. Use ordinary files and directories with UTF-8 names. Symlinks and special files are rejected. Protect the backups as credentials and retain the manifest ID separately.

For a PostgreSQL and S3 installation replace the top-level `sqlite` field with the following fields. Use libpq services in a private `PGSERVICEFILE`, matching `psql`, `pg_dump` and `pg_restore` tools, and a local digest-pinned PostgreSQL image on the drill host. Set `GOLDENHOOP_ARTIFACT_ACCESS_KEY`, `GOLDENHOOP_ARTIFACT_SECRET_KEY` and optionally `GOLDENHOOP_ARTIFACT_SESSION_TOKEN` for capture. Only the installation's object prefix is copied. Optional top-level `witnesses` maps payload paths such as `directories/pvc/marker` or `objects/<uuid>` to expected SHA-256 hex digests.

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

### Pause writes, create and verify

Drain and stop all writers, including both control replicas, workers, guests, storage jobs and external clients. Keep the database servers and object store available. Close SQLite cleanly after checkpointing. Any WAL, SHM or rollback journal blocks capture. Keep writes paused until create succeeds. The `--quiesced` flag confirms you have already paused those writes. The commands require `jq`. Wait for each one to succeed before proceeding.

```bash
plan=/etc/goldenhoop/recovery.yaml
id=$(goldenhoop backup create --config "$plan" --quiesced | jq -er .id) || exit 1
goldenhoop backup list --config "$plan"
goldenhoop backup verify "$id" --config "$plan"
goldenhoop backup drill "$id" --config "$plan"
```

Verify checks the manifest, inventory, object namespace, configured directory roles, witnesses and database readability. Drill restores a private copy, checks SQLite integrity or loads both PostgreSQL archives into a network-isolated Docker server, compares installation identity, pending operations, uncollected sandboxes and the allocation ledger, and removes the rehearsal. Record the JSON result and `elapsed_ms`.

For local artifact storage, map `directories.artifacts` to the root containing `goldenhoop/<installation_id>/`. Creation compares every available artifact with the digest committed in the database, including when no witnesses are configured. A missing or damaged original blocks publication of the backup.

### Restore to a fresh directory

Check that `id` identifies the intended backup and choose a new absolute path. The command stages files there. Running services still use their original data.

```bash
goldenhoop backup restore "$id" --config "$plan" --destination "/srv/restore-$id"
```

Review its `payload/directories` and `payload/objects` against the original mounts and `goldenhoop/<installation_id>/` prefix. Rebuild in isolation with `payload/metadata.sqlite` or load `metadata.dump` and `journal.dump` into clean databases using `pg_restore --exit-on-error --single-transaction` for each. Reapply ownership, access controls and storage bindings. Fence the old installation before restarting a single writer. Check the original UUID, reconcile unsettled IDs, read a retained witness and run a create/execute/delete cycle before opening traffic.

## Schedule the latest backup drill

On the recovery host install the verified client at `/usr/local/bin/goldenhoop` and prepare the same plan. Run from the source tree. The timer runs Sundays at 03:00 local time and catches up missed runs. Monitor the service exit status and backup age separately. A drill uses an existing backup and needs space for another copy.

```bash
sudo install -m 0644 packaging/systemd/goldenhoop-backup-drill.{service,timer} /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl start goldenhoop-backup-drill.service
sudo journalctl -u goldenhoop-backup-drill.service -n 20
sudo systemctl enable --now goldenhoop-backup-drill.timer
```

<a name="upgrade"></a>

## Upgrade and roll back

For native systemd services, follow the [offline SQLite upgrade guide](single-host-upgrade.md). For clusters, [back up cluster data](kubernetes-installation.md#recovery) first. The steps below apply to an installer-managed service using local Docker volumes.

1. Pause submissions and drain sandboxes and warm pools. Choose **备份与恢复 → 受管 Docker 数据卷、备份与回滚 → 备份** (back up Docker volumes). The installer stops services and saves configuration, credentials, SQLite and artifacts. Record the backup ID and choose **校验备份** (verify backup). Limit access to `/var/lib/goldenhoop-installer/docker-backups` to administrators because it contains credentials.
2. Use the **target release** installer. Choose **升级版本 → 受管 Docker 备份与升级**. Select **备份并准备升级** (back up and stage an upgrade) or **恢复到新卷** (restore to new volumes). The target service image migrates a database copy with networking disabled. Save its candidate ID.
3. To proceed, choose **启用候选并启动** (activate and start). Verify the installation ID and a saved file, run a new workload and confirm cleanup. The previous configuration and volumes remain available. To abandon an unused candidate, discard it and use the original installer to repair and start the original service.

To **rehearse rollback**, choose **仅切换到候选，继续停写** (switch while offline). Check the volume mapping and installation record. With the same ID, choose **回滚尚未启动的切换** (roll back before starting), then use the original installer to repair and start the service. Both sets of volumes must be unmounted with unchanged digests. Starting a service can introduce writes that a rollback would lose.

<a name="desktop-maintenance"></a>

## Restart or hand off a desktop host

[Hibernate desktops](desktop.md#resume) and wait for other tasks to release their resources. Choose **启停与重启 → 可休眠桌面 → 准备重启** (prepare restart). Wait for `drained` before restarting the server. Choose **启动或修复** (start or repair) when it comes back, then resume the workspace from the console.

For a dedicated desktop choose **备份与恢复 → 独立桌面的快照、归档与移交**. A compatible target needs exclusive transfer of the original storage, retaining device identity, file identity and paths. You can archive checkpoints to S3-compatible storage and fetch missing objects using the retained local manifest. See [handoff requirements](firecracker-installation.md#plan-a-dedicated-desktop-restart-or-handoff).

<a name="remove"></a>

## Uninstall local services and keep data

Pause submissions, confirm sandbox cleanup and finish backups. Choose **添加或移除组件 → 移除本机服务，保留数据** (remove local service, keep data). Check the target before confirming. Docker retains volumes and credentials. Firecracker removes the launcher and retains data. Return to **服务状态与日志** to check the service has stopped. To remove a cluster installation, [verify ownership first](kubernetes-installation.md#remove).
