# 在 Kubernetes 上给 gVisor 沙箱启用持久卷

[English](kubernetes-managed-volumes.md) · [安装集群服务](kubernetes-installation.zh-CN.md) · [手册首页](README.zh-CN.md)

任务结束后还想把数据留给下一个沙箱，可以让 GoldenHoop 在集群里申请文件系统卷。每个卷有自己的 ID，挂载到沙箱的 `/workspace/volumes/` 下。**每个卷同一时间只能交给一个沙箱，即使两个沙箱都只读。** 目前这条 Kubernetes 路径提供持久存储，卷快照需使用其他支持 `volume_snapshot` 的运行环境。

已经配置好服务的管理员可以直接[检查功能并试用](#verify)。首次部署需要集群和 PostgreSQL 管理权限。以下步骤在受信任的 Linux 管理机上进行，适用于启用了受保护工作负载的 `kubernetes-gvisor`。

<a name="prerequisites"></a>

## 先检查集群和存储驱动

按[集群安装指南](kubernetes-installation.zh-CN.md#runtimeclass-for-gvisor-and-kata)准备 gVisor 的运行环境配置文件（`scope`）、专用命名空间、批准的 Agent 和 guard 镜像。继续使用该指南中的 `config`、`context`、`scope`、`install` 和 `work` 变量，分别表示管理员 kubeconfig、集群上下文、已有配置文件、安装包目录和本次工作的私有目录。

```bash
k() { kubectl --kubeconfig "$config" --context "$context" "$@"; }
read -rp 'Approved StorageClass: ' storage
k get storageclass "$storage" -o json > "$work/storage.json" &&
  jq '{uid:.metadata.uid, provisioner, volumeBindingMode, reclaimPolicy, allowVolumeExpansion}' "$work/storage.json"
driver=$(jq -er '.provisioner' "$work/storage.json")
k get csidriver "$driver" -o json > "$work/driver.json" &&
  jq '{uid:.metadata.uid, attachRequired:.spec.attachRequired, tokenRequests:.spec.tokenRequests}' "$work/driver.json"
```

- **StorageClass** 要使用 CSI 驱动，绑定方式为 `Immediate`，回收策略为 `Delete`，扩容关闭。驱动必须能按请求容量分配 `Filesystem`、`ReadWriteOnce` 类型的卷，并在持久卷（PV）上启用 CSI 删除保护。若驱动会自动把小容量请求向上取整，请先检查它能否通过 4 MiB 的启动测试。
- **CSIDriver** 要求 `attachRequired=false`，`tokenRequests` 为空或省略。节点应能在 kubelet 的挂载命名空间核对原始 CSI 挂载。
- **命名空间** 使用这套 GoldenHoop 工作负载的专用命名空间。用于挂载的卷必须与 Pod 的命名空间、命名空间 UID 和安装 ID 一致。重建同名对象后，先核对新的 UID。

<a name="scope"></a>

## 把存储绑定到这套安装

以下命令从刚才查询的对象中提取 UID，生成带有 `managedVolumes` 的新配置文件。先核对 `$scope` 指向正确的 gVisor 配置，保存生成结果后再检查安装 ID 和范围。

```bash
volume_scope="$work/gvisor-with-volumes.json"
jq --slurpfile sc "$work/storage.json" --slurpfile driver "$work/driver.json" '
  .managedVolumes = {
    installationId, namespace, namespaceUid,
    storageClass:$sc[0].metadata.name, storageClassUid:$sc[0].metadata.uid,
    provisioner:$sc[0].provisioner, mountDriverUid:$driver[0].metadata.uid
  }' "$scope" > "$volume_scope"
jq '.managedVolumes' "$volume_scope"
```

生成集群资源清单，逐项核对目标命名空间和服务账号。

```bash
manifest="$work/gvisor-volume-manifests.json"
"$install/bin/goldenhoop-kube-operator" installation-manifests \
  --profile pod --scope "$volume_scope" --kubeconfig "$config" --context "$context" > "$manifest" &&
  jq -r '.items[] | [.kind, (.metadata.namespace // "-"), .metadata.name] | @tsv' "$manifest"
```

确认无误后执行 `k apply --server-side -f "$manifest"`。完整清单会先安装准入策略，再授权专用的卷写入服务账号。为控制器、节点读取服务和 worker 配置同一份新 scope。卷写入方只需要管理原来的持久卷声明（PVC）并读取相关存储身份，工作负载、Secret 和 PV 修改权限由其他组件管理。

如果只部署独立的卷服务，`volume-admission --scope volumes.json` 和 `volume-writer-rbac --scope volumes.json` 分别生成策略和权限。此处 `volumes.json` 只包含上面的 `managedVolumes` 对象本身。先应用策略再应用权限。省略 `mountDriverUid` 的独立配置会禁止 Pod 挂载这些声明。

<a name="postgresql-journal"></a>

## 在分配日志库里配置挂载和释放

暂停所有写入分配记录与卷记录的服务。由数据库管理员确认 `psql` 当前连接指向 worker 的 `journalUrlFile` 所指定的分配日志库。三个文件要在**同一个日志库**中依次执行，最后一个文件的触发器需要同时访问前两张表。远端连接需验证服务器证书，数据库需可写并启用 `fsync`。

```bash
psql -X -c 'SELECT current_database(), current_user, pg_is_in_recovery()' -c 'SHOW fsync'
```

确认数据库正确、`pg_is_in_recovery` 为假且 `fsync` 为 `on` 后，在新部署中运行以下命令。已有同版分配表时，核对版本后从卷日志开始。

```bash
psql -X -v ON_ERROR_STOP=1 -1 \
  -f "$install/sql/allocation-journal-v1.sql" \
  -f "$install/sql/volume-journal-v1.sql" \
  -f "$install/sql/volume-leases-v1.sql"
```

卷管理账号需要对 `goldenhoop_kube_volumes_v1` 有 `SELECT`、`INSERT` 和 `UPDATE` 权限。分配和清理事务中的触发器还要能锁定原卷并读写 `goldenhoop_kube_volume_leases_v1`。如果看到 `Kubernetes volume lease triggers are absent`，先核对连接的日志库、三份 SQL 的执行顺序和权限。

<a name="worker"></a>

## 给 worker 配置独立身份和配额

在 worker 的 Kubernetes 配置文件中加入下列字段，把路径改为卷写入服务账号专用的 kubeconfig。它必须连接原有 API 服务器，文件与写分配记录、读取节点信息的 kubeconfig 分开保管。这里配置的是访问凭据和配额，前面的 scope 保存的是集群对象身份。

```json
{
  "managedVolumes": {
    "writerKubeconfig": "/etc/goldenhoop/kubernetes/volume-writer.kubeconfig",
    "limits": {"count": 32, "capacity_bytes": 17179869184}
  }
}
```

这个例子限制为 32 个卷、总计 16 GiB。正在申请和等待清理的卷也占配额。启动服务后，worker 会先用一个沙箱写文件，再让另一个沙箱只读挂载，检查原内容且确认写入被拒绝。两个测试 Pod、挂载和底层存储都回收后，才会公布 `managed_volumes` 能力。

<a name="verify"></a>

## 检查功能并试用

在[已连接服务](clients.zh-CN.md#connect)的管理终端执行下面的命令。出现 `kubernetes-gvisor` 的配置才表示这个运行环境已准备好。

```bash
goldenhoop profiles | jq -e '.[] | select(.id=="kubernetes-gvisor" and
  .availability=="available" and (.capabilities | index("managed_volumes")))'
```

先按[新建持久卷](managed-volumes.zh-CN.md#create)设置 `api` 函数、`base` 和卷 ID 变量 `volume`。创建卷时把请求里的 `profile` 改为 `kubernetes-gvisor`，等 `GET /v1/volumes/{id}` 显示 `ready`。把 `GOLDENHOOP_IMAGE` 设为批准的 Agent 镜像摘要。下面假设集群允许 250 毫核和 384 MiB 内存，`pids` 应填节点实际配置的 `podPidLimit`。

在同一终端用下面的函数替换单机示例中的 `mount_sandbox`。它将同一个卷挂载到集群沙箱的 `/workspace/volumes/data` 目录。

```bash
read -rp 'Kubelet Pod PID limit: ' pids
mount_sandbox() {
  jq -n --arg image "$GOLDENHOOP_IMAGE" --arg volume "$volume" \
    --argjson ro "$1" --argjson pids "$pids" '{
      profile:"kubernetes-gvisor", image:$image, ttl_seconds:180,
      resources:{cpu_millis:250, memory_bytes:402653184, pids:$pids},
      required_capabilities:["commands","files","managed_volumes"],
      volumes:[{volume_id:$volume, mount_name:"data", read_only:$ro}]
    }' > sandbox.json &&
    api "$base/sandboxes" -H "Idempotency-Key: $2" --data-binary @sandbox.json
}
write_key=$(cat /proc/sys/kernel/random/uuid)
mount_sandbox false "$write_key" > writer.json &&
  jq '{sandbox:.sandbox.id, operation:.operation.id}' writer.json
```

从[查看写入沙箱状态](managed-volumes.zh-CN.md#mount)那一步继续。写入文件后删除原沙箱，确认 `cleanup=complete`，再用[只读挂载步骤](managed-volumes.zh-CN.md#reuse)创建第二个沙箱。读回相同内容且写入失败，说明持久存储和只读挂载都已生效。

<a name="recovery-and-collection"></a>

## 挂载冲突或删除迟迟没完成

- **创建请求断线**。保留原卷 ID 和请求键。服务会核对原 PVC 名称和内容。如果 Kubernetes 可能已经收到了请求，但尚未找到原 PVC，先恢复原连接并继续查原卷状态。
- **新沙箱挂载冲突**。核对前一个 Pod 已退出并消失，原节点能报告 CSI 挂载和元数据已清除，日志库已确认释放。节点失联期间会继续保留挂载占用。先恢复原节点的访问，再查沙箱状态。
- **需要永久释放存储**。先备份数据并删除相关沙箱，再按[卷 ID 删除持久卷](managed-volumes.zh-CN.md#cleanup)。服务会核对原 PVC 和 PV 的 UID，等待两者都已消失。确认 `state=collected` 和 `cleanup=complete` 后再移除存储控制器、凭据或命名空间。保留 `ghv-` 声明上的删除保护，交给控制器完成清理。

需要逐项排查 CSI 驱动与集群配置时，可以参考[英文原文的独立测试集群和验证命令](kubernetes-managed-volumes.md)。
