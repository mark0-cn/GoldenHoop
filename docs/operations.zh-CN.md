# 管理已安装的 GoldenHoop

<a name="实例配额与灾难恢复"></a>

[English](operations.md) · [常见问题](troubleshooting.zh-CN.md) · [安装其他组件](interactive-installation.zh-CN.md)

<a name="manage"></a>

## 打开管理中心

在安装服务的 Linux 服务器上重新运行原版本的向导。用脚本安装时，在保存脚本的目录里执行 `sudo bash goldenhoop-install.sh`。向导发现已有安装后，会显示管理中心。也可以从 **自定义安装 → 管理已有安装** 进入。

| 你要做什么？ | 在管理中心选 |
| --- | --- |
| 找回控制台地址、令牌文件位置和 Windows 连接命令 | **查看连接**。只有工作节点时，请去控制节点查看。 |
| 查服务是否正常、找出哪里出错 | **服务状态与日志**。看到 API 运行中后，再[实际执行一次命令](getting-started.zh-CN.md#first-sandbox)。 |
| 启动、停止、重启或修复本机服务 | **启停与重启**。先停止接收任务，等现有任务结束。桌面先[准备重启](#desktop-maintenance)。 |
| 修改[资源配额](#quota)或[管理工作节点](#nodes) | **资源配额** 或 **集群节点管理** |
| [保存数据](#backup)、换版本或[回退](#upgrade) | **备份与恢复** 或 **升级版本** |
| 给 AI 助手添加工具、准备镜像或给桌面联网 | **配置 Agent 工具**，见[接入说明](agent-workspaces.zh-CN.md)。 |
| 安装其他组件、[移除本机服务](#remove) | **添加或移除组件** |

集群安装中断时，先选 **自动修复并继续安装**，或按 **M** 管理其他服务。服务就绪后，管理中心才会显示 **查看连接** 和 **资源配额**。有多个服务时，修改配额前先选目标地址。外部集群请用对应的 kubeconfig 核对。修复单机 Docker 服务时会沿用原凭据和数据卷。只想查看状态时，选 **服务状态与日志**。

<a name="tokens"></a>

## 给同事或应用发放密钥

管理员用安装时生成的令牌[打开控制台](getting-started.zh-CN.md#console)，在左侧点 **API 密钥**。

1. 按需要选择「只读」「读取和执行」或「读写和执行」。统一入口签发的密钥可用于沙箱和云电脑。只操作一个现有任务时，选择对应资源。需要创建新任务时选择全部资源并授予写入权限。
2. 设置有效期，点 **签发密钥**。令牌只显示一次。通过安全渠道提供令牌，另存密钥 ID。
3. 换密钥时先用新令牌验证一次获准的操作，再从 **已签发的密钥** 点击 **管理 → 撤销密钥**。旧单实例密钥仍按原范围使用，可通过密钥 ID 查询和撤销。

## 让 Agent 使用当前服务

打开 **Agent Skill**，点 **复制安装提示**，把这句话发给支持 Skill 的 Agent。提示里的链接取自当前浏览器地址。Agent 要能访问同一个入口并信任服务证书。通过密钥管理工具设置 `GOLDENHOOP_ENDPOINT` 和 `GOLDENHOOP_API_TOKEN`，无需在对话里粘贴令牌。页面会根据环境目录和运行状态更新能力说明，实际可用权限以 Agent 自己的密钥为准。

### 用 Skill 运行真实任务

1. 打开 **Agent Skill**，点 **复制安装提示**。Agent 可从同目录的 `manifest.json` 获取文件列表和摘要，核验 `bundle.tar` 后再启用。也可点击 **下载完整技能包**，自行查看文件。下载地址包含实际入口前缀，分享前确认对方能访问该地址。
2. 在 Agent 所在设备配置 `GOLDENHOOP_ENDPOINT` 和 `GOLDENHOOP_API_TOKEN`。私有 HTTPS 证书可在 Python 中通过 `GOLDENHOOP_CA_FILE` 指定已核验的 PEM 文件，Node.js 启动前可使用 `NODE_EXTRA_CA_CERTS`。Rust 客户端需要系统信任服务证书。
3. 在技能目录执行 `python scripts/doctor.py`，或在已配置的客户端执行 `goldenhoop mcp --check`。检查过程中不会创建沙箱。若本地文件与服务提供的版本不同，先查看差异再更新。网页展示的是当前登录权限，独立 Agent 要以自己的检查结果为准。
4. 例如要汇总表格，给 MCP 客户端设置 `GOLDENHOOP_TRANSFER_DIR`，指向仅用于本次任务的本地目录。客户端只显示有权使用的工具。上传和下载使用相对路径，每个文件最多 16 MiB。下载会验证内容并拒绝覆盖已有文件。

可以向 Agent 发送“在数据分析沙箱中按月汇总 sales.xlsx，核对总额，把汇总表和图表保存到 summary.xlsx”。首次运行需要读取、写入、执行和创建资源的授权。只读密钥可以查看权限和状态。

### 通过 SDK 指定环境

使用与当前服务匹配的 SDK。Python 可以直接运行下例，退出 with 时会确认本次创建的沙箱已回收。

```python
from goldenhoop import GoldenHoop

with GoldenHoop.from_env() as client:
    report = client.capabilities()
    with client.sandboxes.create(environment="python") as box:
        result = box.run(["python3", "--version"])
        assert result.execution["exit_code"] == 0
        print(result.stdout.decode())
```

已有目标使用 `client.sandboxes.connect(id)`，关闭借用句柄只会断开连接。异步 Python 及 Rust 使用 `create_environment(name, key)`，拿到受理回执后跟踪操作到完成。TypeScript 使用 `createEnvironment(name, key)` 或 `withEnvironment(name, callback)`。可通过 `environment_batch` 和 `environment_pool` 批量申请或创建预热池，TypeScript 对应 `environmentBatch` 和 `environmentPool`。每个新请求使用独立幂等键，重试保留原参数和键。

`GET /v1/capabilities` 返回当前密钥的操作范围、授权、就绪状态、环境名称与可选配额估算。已登记的环境可通过统一入口的 `POST /v1/environments/{name}/sandboxes` 创建，默认请求体为 `{}`。批处理和预热分别使用 `/sandbox-batches` 和 `/sandbox-pools` 后缀，参数为 `{"replicas": 2}`。单实例如未登记环境，继续使用已核实的运行时和镜像。访问受限时不要改用管理员凭据。

## 查看节点资源和可用名额

**集群与节点** 显示节点健康状态、采样时间和资源用量。专用 K3s 从已核对身份的本机采集 CPU、内存、系统盘和 KVM 状态。远程节点可使用[容量采样](agent-workspaces.zh-CN.md#集群容量)。估算的沙箱和云电脑数量共用节点。预热中和等待回收的资源也会占用名额。

<a name="quota"></a>

## 在线调整配额

在管理中心选 **资源配额**，或打开控制台的 **运行概览 → 调整配额**。新实例默认最多 16 个沙箱，总共可用 16 核 CPU、32 GiB 内存和 4096 个进程。整个实例的只读密钥可以查询。修改时使用安装时生成的管理员令牌。

用命令行修改时，先[连接服务](clients.zh-CN.md)，执行 `goldenhoop quota get`。记下实例 ID 和修订号，分别设置为 `INSTALLATION_ID` 和 `REVISION`。按需要修改下面的示例，保存为 `quota.yaml`。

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

最后一次查询应显示新上限。系统确认资源已释放后，可用名额才会恢复。如果新上限低于已占用的资源，或另一位管理员先保存了修改，本次更新会被拒绝。重新查询，核对后再提交。`used` 和 `available` 中的 CPU 以毫核表示，内存以字节表示。集群实际能运行多少任务还要看节点容量。

<a name="nodes"></a>

## 添加、维护和移除工作节点

添加机器请看[把新节点加入专用 K3s](interactive-installation.zh-CN.md#join-node)。下面的步骤只适用于由向导加入并确认过的工作节点。

- **临时维护**。在控制节点选 **集群节点管理 → 在控制节点管理工作节点和加入文件**。先封锁调度，再排空已有任务，维护完成后恢复调度。排空遵守 Kubernetes 的 Pod 中断预算。独立 Pod、临时本地卷或不支持的卷可能会阻止排空。DaemonSet 和镜像 Pod 需要单独处理。
- **永久移除**。管理员确认该工作节点上的 Pod 已全部移走后，在控制节点生成移除请求，通过安全渠道传到目标机。在目标机选择 **集群节点管理 → 从集群移除这台工作节点**，按提示填写请求文件的位置。向导核对服务身份，确认容器运行时中没有沙箱和容器后，禁用自动启动、停止节点服务，并生成一个证明服务已停止的文件。
- **确认移除**。把这个确认文件安全传回控制节点，选择确认移除。向导按原 Node UID 删除节点对象，目标机上的数据目录会保留。若记录不匹配或操作中断，先保持节点暂停调度，核对两端记录。

<a name="monitoring"></a>

## 查看服务状态和容量

日常先看控制台 **运行概览** 和 **集群与节点**。想知道还能接多少任务，可以[按节点采集用量、设置预留资源](agent-workspaces.zh-CN.md#集群容量)。

| 接口 | 如何判断 |
| --- | --- |
| `/livez` | 返回 `204` 表示 API 进程能响应。 |
| `/readyz` | 用只读密钥查询。`204` 表示数据库和 worker 就绪，`503` 时先查[日志](troubleshooting.zh-CN.md#logs)。 |
| `/metrics` | 给 Prometheus 配置专用的实例只读密钥，每套服务采集一个正在工作的入口。 |

需要告警时，加载[Prometheus 规则](../packaging/monitoring/alerts.yaml)，再把[监控面板](../packaging/monitoring/grafana.json)导入 Grafana。采集配置、指标含义和 OpenTelemetry 跟踪见[监控指南](diagnostics.zh-CN.md#monitor-operations)。

<a name="backup"></a>

## 先选要备份的内容

| 场景 | 在「备份与恢复」里选 |
| --- | --- |
| 向导安装的 Docker，准备恢复或升级 | [受管 Docker 数据卷、备份与回滚](#upgrade) |
| 服务配置、数据库、文件、快照、数据卷或对象存储 | [整体备份、恢复到新目录或隔离演练](#full-backup) |
| 独立桌面主机重启、移交或从存储取回快照 | [独立桌面的快照、归档与移交](#desktop-maintenance) |

<a name="full-backup"></a>

<a name="创建一致的恢复集"></a>

## 同时备份配置、数据库和文件

在可信的 Linux 备份主机上使用 **整体备份** 或命令行。执行 `install -d -m 0700 /srv/recovery` 创建私有仓库，使用独立于生产数据的受保护存储，并与所有源目录分开。从认证后的 `/healthz` 获取真实实例 UUID，按实际路径修改示例，保存到 `/etc/goldenhoop/recovery.yaml`，权限设为 0600。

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

### 把统一入口纳入备份

使用新版安装器配置统一入口后，在每个成员的备份计划顶层加入 `gateway_owner: /opt/goldenhoop-access/owner.json`。安装器记录入口标识、成员清单和路由数据库位置。没有此字段的单实例计划不会备份入口。每个成员使用独立的备份目录。入口备份含访问凭据和 TLS 私钥，请存放在加密且仅管理员可访问的存储中。

备份期间同时停止统一入口和所有成员的写入。对每个成员依次执行下方的创建和演练命令。双服务部署使用 `goldenhoop backup verify-set "$id" --config "$plan" --peer-config "$desktop_plan" --peer-id "$desktop_id"` 核对整组备份。更多成员按相同顺序成对追加两个参数。缺少成员、入口快照不同或文件损坏都会导致检查失败。恢复时先还原同组的所有成员和对应的 `payload/gateway` 文件，在隔离环境检查旧请求、资源归属和已撤销密钥，再接通入口。

### 暂停写入，创建并检查备份

先暂停新任务，等已有任务结束。停止所有可能写数据的 API、worker、虚拟机和存储作业，保留数据库和对象存储的读取能力。SQLite 应完成检查点并正常关闭。如果还留有 WAL、SHM 或回滚日志，请用原版本恢复后正常关闭数据库。`--quiesced` 表示你已经完成停写。等备份创建成功后再恢复写入。下面的命令需要 `jq`，每步成功后再继续。

```bash
plan=/etc/goldenhoop/recovery.yaml
id=$(goldenhoop backup create --config "$plan" --quiesced | jq -er .id) || exit 1
goldenhoop backup list --config "$plan"
goldenhoop backup verify "$id" --config "$plan"
goldenhoop backup drill "$id" --config "$plan"
```

`verify` 会检查文件、对象路径、标记文件和数据库是否可读。`drill` 会在临时副本中检查 SQLite 完整性，或在断网的临时 Docker 容器中恢复两套 PostgreSQL 数据库。核对实例 ID、未完成的操作、仍占资源的沙箱和分配记录后，演练会清理临时副本。保留 JSON 结果和 `elapsed_ms`，便于估算恢复时间。

如果任务结果保存在本机，请把 `directories.artifacts` 指向包含 `goldenhoop/<installation_id>/` 的根目录。备份时会根据数据库里保存的校验值逐一检查结果文件。文件缺失或损坏时，备份会停止。

### 恢复到新目录

确认 `id` 指向正确的备份，选择一个尚不存在的绝对路径。以下命令把文件放入新目录，线上服务仍使用原来的数据。

```bash
goldenhoop backup restore "$id" --config "$plan" --destination "/srv/restore-$id"
```

将其中的 `payload/directories` 和 `payload/objects` 分别映射回原卷和 `goldenhoop/<installation_id>/` 前缀。在隔离环境使用 `payload/metadata.sqlite`，或用 `pg_restore --exit-on-error --single-transaction` 分别将 `metadata.dump` 和 `journal.dump` 导入空数据库。恢复属主、访问控制和存储绑定。隔离旧实例后只启用一个写入方，核对原 UUID、未完成操作和保留数据，实际创建、执行、删除一个沙箱后再开放流量。

## 每周演练最新备份

在演练主机把已校验的 CLI 放到 `/usr/local/bin/goldenhoop`，准备好上述配置。在源码根目录执行以下命令。定时器按本地时间每周日 03:00 运行，错过时会补跑。单独监控服务退出码与最新备份的时间。演练读取已有备份，需预留一份完整副本的空间。

```bash
sudo install -m 0644 packaging/systemd/goldenhoop-backup-drill.{service,timer} /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl start goldenhoop-backup-drill.service
sudo journalctl -u goldenhoop-backup-drill.service -n 20
sudo systemctl enable --now goldenhoop-backup-drill.timer
```

<a name="upgrade"></a>

## 升级和回退

**原生 systemd 服务**使用[单机 SQLite 离线升级步骤](single-host-upgrade.zh-CN.md)。**集群**先按[集群恢复指南](kubernetes-installation.zh-CN.md#recovery)备份。下面的流程适用于向导安装、使用本机 Docker 数据卷的服务。

1. 暂停提交，等待现有沙箱和预热池释放。选 **备份与恢复 → 受管 Docker 数据卷、备份与回滚 → 备份**。向导会停止服务，备份配置、凭据、SQLite 和结果文件。记下备份编号，选 **校验备份**。备份目录 `/var/lib/goldenhoop-installer/docker-backups` 含有凭据，限管理员读取。
2. 使用**目标版本**向导，选 **升级版本 → 受管 Docker 备份与升级**。选 **备份并准备升级**，或从已有备份 **恢复到新卷**。向导在断网环境用新版本试着迁移数据库副本。记下新副本的编号，菜单里称为「候选编号」。
3. 确认升级时选 **启用候选并启动**。核对安装 ID 和保存的文件，再运行一次新任务并检查资源释放。原配置和卷会保留。若还没有启用新副本，可以放弃它，使用原版本向导修复并启动原服务。

**演练回退**时选 **仅切换到候选，继续停写**。检查卷映射和安装记录，用同一编号选 **回滚尚未启动的切换**，然后用原版本向导修复并启动。两套卷都要处于未挂载状态，数据摘要要与切换前一致。启动服务就可能产生新的写入，这时直接换回旧数据会丢失之后的修改。

<a name="desktop-maintenance"></a>

## 重启或移交桌面服务器

统一控制台的 **存储 → 恢复点** 会单独列出已用快照。升级桌面程序或重启前，先保存当前工作，等对应运行实例回收完成，按编号核对并清理不再需要的已用快照。保留下次需要唤醒的快照。若出现 `unsettled or unbound checkpoint at desktop handoff`，请停止升级，检查快照和来源实例，恢复原服务后再处理。不要手工删除底层文件或改写回收记录。

先[休眠桌面](desktop.zh-CN.md#resume)，等其他任务释放。选 **启停与重启 → 可休眠桌面 → 准备重启**。等结果显示 `drained` 后，再重启服务器。回来后选 **启动或修复**，再从控制台恢复工作区。

移交独立桌面时，选 **备份与恢复 → 独立桌面的快照、归档与移交**。目标机需要兼容，原存储必须独占移交，保留设备、文件身份和路径。可以将快照归档到兼容 S3 的存储，也可以用保留的本地清单取回缺失的对象。详见[移交要求](firecracker-installation.zh-CN.md#plan-a-dedicated-desktop-restart-or-handoff)。

<a name="remove"></a>

## 卸载服务，保留数据

先停止提交任务，确认沙箱都已释放并完成备份。在管理中心选 **添加或移除组件 → 移除本机服务，保留数据**。核对目标是 Docker 还是 Firecracker 后确认。Docker 会保留卷和凭据。Firecracker 会移除启动工具，保留数据。回到 **服务状态与日志** 核对服务已停止。要移除集群中的安装，按[集群卸载步骤](kubernetes-installation.zh-CN.md#remove)核对资源归属。
