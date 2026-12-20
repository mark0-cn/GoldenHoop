<a name="kubernetes-installation-foundation"></a>

# 在 Kubernetes 上安装 GoldenHoop

[English](kubernetes-installation.md)

先看你要完成哪一步。刚开始部署时，向导会帮你检查主机和集群。已经拿到地址和令牌，可以直接[从客户端连接](clients.zh-CN.md)。

| 你现在的情况 | 下一步 |
| --- | --- |
| 还没有 Kubernetes | [在一台或多台服务器上安装 K3s](interactive-installation.zh-CN.md#cluster) |
| 已有 Kubernetes，需要部署整套 gVisor 服务 | [选择现有集群、节点和存储](interactive-installation.zh-CN.md#existing-cluster) |
| 给已有 K3s 增加机器 | [加入工作节点](interactive-installation.zh-CN.md#join-node) |
| 选择 Kata、Firecracker，或单独安装某个组件 | [核对组件分工](interactive-installation.zh-CN.md#roles)，然后按下面的步骤手动配置 |
| 已完成部署 | [运行一次真实任务](#verify-the-installation) · [排错](#排错) · [备份和恢复](#recovery) · [卸载](#remove) |

下文面向手动部署的集群管理员。先确定沙箱在哪些节点运行，再决定哪些程序负责创建和清理它们。如果向导已经完成整套安装，可以跳过手动配置，使用安装结果中的地址和令牌[连接服务](clients.zh-CN.md)。

<a name="prerequisites"></a>

## 安装前准备

先确定命令要在哪里执行。下表的 profile 填在客户端的 `create` 请求里；“安装参数”只用于生成集群资源清单。一次安装选择其中一行。

| 命令运行在哪里 | 客户端 profile | 安装参数 | 执行节点需要什么 |
| --- | --- | --- | --- |
| gVisor Pod | `kubernetes-gvisor` | `pod` | 使用 `runsc-loopback` 的 RuntimeClass、可信的 guard 和 agent 镜像、固定的 kubelet PID 上限 |
| Kata 虚拟机内的 Pod | `kubernetes-kata` | `pod` | KVM/QEMU、使用 `kata-qemu-runtime-rs` 的 RuntimeClass、断开外部网络的 CNI、可信的 guard 和带 supervisor 的工作镜像 |
| 原生 Firecracker 微虚拟机 | `kubernetes-firecracker` | `firecracker` | 注册过的 KVM 节点池、可信的节点管理器、固定的 guest 根磁盘，以及仅用于占位的 Pod 镜像 |

新建专用 K3s、加入节点和制作离线包都使用 `v1.37.3+k3s1`，客户端按 Kubernetes 1.37 API 构建。修复 beta.4 时会保留已核验的 1.36.7 集群。接入已有集群不会替管理员升级集群。

[开发工作区](agent-workspaces.zh-CN.md#project-work)在线扩容依赖 Kubernetes 1.37 的[内存卷扩容功能](https://kubernetes.io/docs/tasks/configure-pod-container/resize-container-resources/)。这是需要显式启用的 Alpha 功能。新建集群时向导会给 API 服务器、调度器、控制器管理器和 kubelet 配置 `InPlacePodVerticalScalingMemoryBackedVolumes=true`。已有集群需在相关组件启用开关，执行节点使用 cgroup v2 和标准 kubelet 挂载目录，并配套更新控制器、准入策略、命名空间 Role 和节点服务。仅允许 operator 在专用命名空间对 `pods/resize` 执行 `patch`。控制服务和节点读取账号不获得修改 Pod 的权限。以节点实测的容量确认生效。

执行节点使用 Linux x86-64。准备能验证集群证书的管理员 kubeconfig，启用 Pod Security 准入，并确认 CNI 确实执行入站和出站 NetworkPolicy。给本次安装单独建一个工作负载命名空间，不允许其他应用往里写。这里会实施默认拒绝策略，API、worker 和可信的节点服务要放在它外面。

下文使用 Bash、支持 `attestation verify` 的 `gh`、`jq`、`curl`、GNU `tar`/`sha256sum` 和 `kubectl`。三种运行方式都需要 PostgreSQL 保存沙箱分配记录。本例另用 PostgreSQL 存放 API 元数据、用兼容 S3 的存储保留文件；这两项不能替代分配记录。

<a name="verify-the-release-bundle"></a>

## 下载并校验发行包

从[发布页](https://github.com/mark0-cn/GoldenHoop/releases/tag/v0.1.0-beta.5)选择 Kubernetes 压缩包。下面固定到预发布版本 `v0.1.0-beta.5`；部署其他版本时，换成你选定的 tag。命令会新建下载和解包目录，先验发布清单的签名，再核对归档、包内文件和对应的源码提交。

```bash
set -euo pipefail
tag=v0.1.0-beta.5
repo=mark0-cn/GoldenHoop
archive=goldenhoop-kubernetes-linux-amd64.tar.gz
work=$(mktemp -d)
install="$work/bundle"
mkdir "$install"
cd "$work"
gh release download "$tag" --repo "$repo" -p "$archive" -p "$archive.sha256" -p GOLDENHOOP-RELEASE.json
approval=$(jq -er .approval_commit GOLDENHOOP-RELEASE.json)
gh attestation verify GOLDENHOOP-RELEASE.json --repo "$repo" \
  --signer-workflow "$repo/.github/workflows/release-linux.yml" \
  --signer-digest "$approval" --source-ref refs/heads/main --source-digest "$approval"
digest=$(jq -er --arg name "$archive" --arg tag "$tag" 'select(.tag == $tag) | .files[$name].sha256' GOLDENHOOP-RELEASE.json)
printf '%s  %s\n' "$digest" "$archive" | sha256sum --strict --check -
sha256sum --strict --check "$archive.sha256"
tar --no-same-owner -xzf "$archive" -C "$install"
(cd "$install" && sha256sum --strict --check SHA256SUMS)
test "$(cat "$install/SOURCE_REVISION")" = "$(jq -er .source_commit GOLDENHOOP-RELEASE.json)"
```

安装期间保留这个目录。如果要把进程交给服务管理器长期运行，先将已验证的目录复制到固定位置。包内有 API、worker、CLI、节点程序、guest 程序和 `sql/` 下的建表脚本。运行时本身、集群凭据、数据库账号和 TLS 密钥由你提供。

开发者测试尚未发布的改动时，可以从**该提交通过的打包检查**下载 `goldenhoop-kubernetes-linux-amd64-candidate`，核对随附的校验和，并把 `SOURCE_REVISION` 与实际受测提交比对。从源码构建的步骤见 [Linux 打包配置](https://github.com/mark0-cn/GoldenHoop/blob/main/.github/actions/ci-installation/action.yml)。安装已发布版本不用找 CI 运行编号，也不用编译。

## 安装和配置

### 取得安装 UUID，核对命名空间

在可信的控制主机上准备 [PostgreSQL 元数据库](control.zh-CN.md#postgresql-metadata)。`metadata_url_file` 指向存放连接 URL 的文件，`token_file` 指向 API 初始令牌文件。两者都应归 API 进程账号所有，权限设为 `0600`；远程数据库连接须验证证书。用下面的命令启动 API，交给服务管理器监护：

```bash
"$install/bin/goldenhoopd" --postgres-url-file "$metadata_url_file" api \
  --bind 127.0.0.1:8080 --token-file "$token_file"
```

在这台主机的管理终端设置并导出 `GOLDENHOOP_ENDPOINT=http://127.0.0.1:8080` 和 `GOLDENHOOP_API_TOKEN`（使用前面的令牌）。从其他机器连接时用 HTTPS 或隧道。先从 API 取安装 UUID；全新安装此时还没有 worker，`worker_ready: false` 是正常的。

```bash
health() {
  printf 'Authorization: Bearer %s\n' "$GOLDENHOOP_API_TOKEN" |
    curl --fail --silent --show-error --noproxy '*' --header @- \
      "${GOLDENHOOP_ENDPOINT%/}/healthz"
}
instance=$(health | jq -er .installation_id)
printf 'installation: %s\n' "$instance"
```

将 `config` 设为管理员 kubeconfig 的路径，`context` 设为目标集群的上下文，`ns` 设为新建的专用命名空间。gVisor 和 Kata 的 supervisor 需要命名空间标签 `pod-security.kubernetes.io/enforce=baseline`；Firecracker 和不带 supervisor 的普通 Pod 预留使用 `restricted`。

```bash
k() { kubectl --kubeconfig "$config" --context "$context" "$@"; }
k get nodes
```

首次安装时，将 `enforcement` 设为上面对应的 `baseline` 或 `restricted`，选一个未占用的命名空间名称。下面的 `create` 将标签和命名空间一起创建；如果名称已被占用，它会失败，不会修改原命名空间。复查已有安装时跳过这段。

```bash
k create namespace "$ns" --dry-run=client -o json |
  jq --arg level "${enforcement:?set the Pod Security level for this runtime}" \
    '.metadata.labels["pod-security.kubernetes.io/enforce"] = $level' |
  k create -f -
```

核对命名空间身份和已有的策略：

```bash
k get namespace "$ns" -o json | jq '{uid: .metadata.uid, enforcement: .metadata.labels["pod-security.kubernetes.io/enforce"]}'
k -n "$ns" get networkpolicies
```

记下命名空间 UID，稍后要填入 scope。删掉命名空间再用原名重建，得到的是另一个 UID。首次安装的命名空间不应已有 NetworkPolicy；重复应用时可以存在安装程序生成的那条默认拒绝策略。如果这里有其他应用的策略，应换命名空间，不要删别人的策略。

<a name="runtimeclass-for-gvisor-and-kata"></a>

### gVisor 和 Kata：先准备 RuntimeClass

把 `class` 设为批准使用的 RuntimeClass 名称，在**每个可能接收任务的节点**配置相应 handler。gVisor 的 loopback handler 要设 `network = "none"`、`gvisor-marker-file = "true"`。Kata 要给每个节点分配互不重叠的子网，给它的 handler 单独配置 detached CNI，并在 Kata 中设 `internetworking_model = "none"`。两个 handler 和 guard 的配置见 [Pod 预留指南](kubernetes-reservation.zh-CN.md)。先注册 PodAllocation CRD，再给写入方授权：

```bash
"$install/bin/goldenhoop-kube-operator" crd | k apply --server-side -f -
k wait --for=condition=Established crd/podallocations.goldenhoop.io --timeout=60s
k get runtimeclass "$class" -o json | jq '{uid: .metadata.uid, handler}'
```

设置 `installer_profile=pod`，准备一个 JSON scope 文件，并让 `scope` 指向它的绝对路径。两种 profile 都需要 `namespace`、`namespaceUid`、`installationId`（刚从 API 读到的 UUID）和 `runtimeClasses`（类名到实测 UID 的映射）。[gVisor](kubernetes-reservation.zh-CN.md#public-gvisor-profile) 另填 `gvisorLoopback.runtimeClass`、`gvisorLoopback.guardImage` 和 `agentImage`；[Kata](kubernetes-reservation.zh-CN.md#public-kata-profile) 另填 `kataDetached.runtimeClass`、`kataDetached.guardImage`，以及 `kataDetached.agent` 中的 `image` 和 `guestTaskLimit`。镜像使用可信的摘要。生成清单时会检查这个类的身份，不会替你在节点上安装运行时。要启用[托管卷](kubernetes-managed-volumes.zh-CN.md)，还需固定 StorageClass、CSI 驱动的 UID，并使用回收策略为 `Delete` 的 StorageClass。

例如，下面生成的是不带托管卷的 gVisor scope。将 `guard_image` 和 `agent_image` 分别设为两份获准镜像的摘要引用，再从目标集群直接读取对象 UID：

```bash
scope="$work/gvisor-scope.json"
jq -n --arg ns "$ns" --arg ns_uid "$(k get namespace "$ns" -o jsonpath='{.metadata.uid}')" \
  --arg instance "$instance" --arg class "$class" --arg uid "$(k get runtimeclass "$class" -o jsonpath='{.metadata.uid}')" \
  --arg guard "$guard_image" --arg agent "$agent_image" \
  '{namespace:$ns, namespaceUid:$ns_uid, installationId:$instance, runtimeClasses:{($class):$uid},
    gvisorLoopback:{runtimeClass:$class, guardImage:$guard}, agentImage:$agent}' > "$scope"
```

<a name="firecracker-kvm-node-pool"></a>

### Firecracker：注册 KVM 节点池

这条路径跳过 CRD 和 RuntimeClass。Kubernetes 调度的是一个用来预留容量的 Pod；实际启动微虚拟机的是该节点上的管理器。启用 Node authorizer 和 NodeRestriction。由集群管理员给装好可信管理器、KVM 和指定 guest 文件的节点打池标签。将 `pool` 设为池标签的值，检查成员：

```bash
pool_label=goldenhoop.io.node-restriction.kubernetes.io/firecracker-pool
k get nodes -l "$pool_label=$pool" -o custom-columns='NODE:.metadata.name,UID:.metadata.uid'
```

设置 `installer_profile=firecracker`，让 `scope` 指向 JSON 文件。`installation` 填 API 的 UUID，`namespace`、`namespaceUid` 填专用命名空间，`pool` 填节点池，`reservationImage` 填占位镜像摘要，`eligibleNodes` 填上面读到的节点名与 UID 的映射。客户端创建沙箱时使用的是 **guest 根磁盘摘要**，不是占位镜像。按 [Firecracker 节点配置](kubernetes-firecracker.zh-CN.md#public-worker) 注册每个节点的双向 TLS 路由，并配置专用日志库。

<a name="应用选定的-scope"></a>

### 应用这套服务的权限和网络策略

如果从发行包构建工作镜像，`target` 对 gVisor 使用 `packaged-agent`，对 Firecracker 的 guest 根文件系统使用 `packaged-microvm-rootfs`；`trusted_image` 填构建时使用的标签。Kata 使用包内静态 agent 和 guard 构建相应的可信镜像。把最终的镜像或磁盘摘要固定在对应配置中。

```bash
docker build --target "$target" --build-context "goldenhoop_bundle=$install" \
  --file "$install/config/agent.dockerfile" --tag "$trusted_image" "$install"
```

生成清单时，程序会向当前集群核对命名空间以及 RuntimeClass 或节点的 UID，还不会修改集群。浏览输出中的资源类型、命名空间和名称，确认属于本次安装后再应用：

```bash
manifest="$work/scope-manifests.json"
"$install/bin/goldenhoop-kube-operator" installation-manifests \
  --profile "$installer_profile" --scope "$scope" --kubeconfig "$config" --context "$context" > "$manifest"
jq -r '.items[] | [.kind, (.metadata.namespace // "-"), .metadata.name] | @tsv' "$manifest"
```

```bash
k apply --server-side -f "$manifest"
```

如果核对后集群对象有变，先重新生成清单。保存实际应用的清单和 scope，以后可以据此查出这套安装创建了哪些服务账号、授权和策略。

<a name="installer-service-role"></a>

### 用向导启动集群 API 和 worker

完整的管理范围（角色 1）必须已经应用。同一实例的执行节点要先运行对应的节点服务，gVisor 和 Kata 还要运行 Pod Operator。Firecracker 直接使用已注册的节点监听进程，不部署 Pod Operator。组件菜单中的角色 4 会启动 API 和 worker；角色 2、3 仅准备所选程序和权限。

在可信的 Linux x86-64 服务机上安装 `kubectl`、`psql`、Python 3 和 systemd。为这个实例选一个独占的回环端口，准备管理员已建好表的 PostgreSQL 元数据库和分配日志库、可通过签名 `HeadBucket` 检查的 S3 桶、权限分开的 worker 与 reader kubeconfig，以及节点 mTLS 路由。非回环的 PostgreSQL 连接使用 `sslmode=verify-full`。不要拿另一个实例的元数据库或令牌来填这一项。

向导会要求输入服务配置 JSON 的绝对路径。文件应由 root 所有、权限为 `0600`；密钥写入配置指向的私有文件，不要把密钥本身填在路径字段中。示例：

```json
{
  "bind": "127.0.0.1:8080",
  "metadataUrlFile": "/etc/goldenhoop/metadata-url",
  "tokenFile": "/etc/goldenhoop/api-token",
  "workerConfig": "/etc/goldenhoop/worker.json",
  "s3Endpoint": "https://artifacts.example.internal",
  "s3Bucket": "goldenhoop-a",
  "s3Region": "us-east-1",
  "s3AccessKeyFile": "/etc/goldenhoop/s3-access-key",
  "s3SecretKeyFile": "/etc/goldenhoop/s3-secret-key"
}
```

其中 `workerConfig` 只配置本实例选定的后端，`tokenFile` 保存至少 32 个字符的专用 API 令牌。向导确认计划后会启动 `goldenhoop-cluster-<安装 UUID>.service`；若未就绪，保留原计划，查看这项 systemd 服务的日志。计划目录中的 `service-observation-*.json` 记录了检查时的实例 ID、worker 心跳和运行时配置。下一步按[验证安装](#verify-the-installation)实测一次。

### 接通 worker 和节点服务

先暂停写入分配记录的进程。请数据库管理员在分配日志库中按顺序执行包内脚本。

1. gVisor 和 Kata 使用 `sql/allocation-journal-v1.sql`。Firecracker 使用 `sql/node-vm-journal-v1.sql`。
2. 如果 gVisor 使用[托管卷](kubernetes-managed-volumes.zh-CN.md)，再在**同一个分配日志库**中依次执行 `sql/volume-journal-v1.sql` 和 `sql/volume-leases-v1.sql`。最后一个脚本需要同时访问分配记录表和数据卷表。
3. 给服务账号分配[所需的日志表权限](kubernetes-reservation.zh-CN.md#postgresql-dispatch-journal)。检查后台服务的 `journalUrlFile` 指向分配日志库，`metadata_url_file` 指向 API 元数据库，然后恢复写入。

gVisor/Kata 要以安装专用的身份启动 operator，并在执行节点运行[节点路由服务](kubernetes-reservation.zh-CN.md#private-node-routing)；Firecracker 则启动[注册节点的监听进程](kubernetes-firecracker.zh-CN.md)。按所选 profile 为 worker 配置同一集群的两份 kubeconfig：一份有权写入预留记录，另一份只读。集群外的进程要使用 Kubernetes 身份时，用集群 CA 和为对应服务账号签发的短效 TokenRequest 凭据，并在到期前续期。不要把 kubeconfig、数据库凭据或节点 TLS 密钥挂到工作负载里。

把 `worker_config` 设为 [gVisor](kubernetes-reservation.zh-CN.md#public-gvisor-profile)、[Kata](kubernetes-reservation.zh-CN.md#public-kata-profile) 或 [Firecracker](kubernetes-firecracker.zh-CN.md#public-worker) worker 配置的绝对路径。给 worker 配好 [S3 端点、桶和凭据](artifacts.zh-CN.md#configuration)，并设 `GOLDENHOOP_ARTIFACT_BACKEND=s3`。用服务管理器启动以下进程，让它能通过同一回环网络访问 API 的内部接口：

将 `worker_metadata_url_file` 指向连接**同一元数据库**的文件。API 和 worker 若以同一 Unix 用户运行，可以沿用 `metadata_url_file`；若账户不同，要为 worker 单独准备归它所有、权限为 `0600` 的文件。把 API 文件改成组可读仍会被拒绝。

```bash
"$install/bin/goldenhoopd" --postgres-url-file "$worker_metadata_url_file" worker \
  --runtime kubernetes --kubernetes-config "$worker_config"
```

<a name="verify-the-installation"></a>

### 核对哪些节点能接收命令任务

向导托管的单节点部署只登记本机执行路由。新加入的 K3s 节点显示就绪后，还需要部署执行服务。使用已准备好的多节点 gVisor 集群时，在每台目标节点运行私有节点服务，给 operator 和 worker 配置经过证书校验的路由，再选择服务角色并启用节点观察。向导会核实路由，将节点 UID 和 RuntimeClass 选择条件写进安装计划。替换节点或修改选择条件后，重新核对并应用计划。

打开「集群与节点」，在节点详情中检查命令任务路由。容量估算只计入符合条件且有有效采样的节点，最终落点由 Kubernetes 决定。验收时让两台节点分别执行新任务并核对 Pod 绑定。休眠的原生桌面仍需在通过身份核验的原主机上使用原磁盘恢复。

### 沙箱和云电脑共用一个控制面

在支持 KVM 的 Ubuntu 24.04 x86-64 节点上打开安装向导，进入 **Kubernetes**，选 **5 Kubernetes 统一调度沙箱和可休眠云电脑**。需要 cgroup v2、systemd 254 以上和可用的 `/dev/kvm`。需要 Python、Rust 等开发环境时，选择加载信任的镜像归档。安装后只需使用集群 API 令牌登录一次。局域网 HTTPS 入口使用选择的服务器 IP。

| 操作 | 谁负责 |
| --- | --- |
| 登录、创建项目、签发密钥、管理配额 | 同一个 API 通过 PostgreSQL 记录项目版本、操作、授权、工作区和配额 |
| 创建命令沙箱或开发环境 | Kubernetes Worker 向集群提交 gVisor 工作负载 |
| 启动或恢复桌面 | 桌面 Worker 等待 Kubernetes 将预留 Pod 调度到指定节点，核实身份后才允许节点上的 Firecracker Manager 使用 KVM |
| 连接桌面或预览应用 | HTTPS 入口转发到唯一的控制 API，并管理浏览器连接和短期预览链接 |

在「运行概览」调整一次配额即可。普通沙箱、开发沙箱、云电脑和闲置预热实例共用上限。终止后要等资源回收完成才归还名额。桌面还受 KVM 节点实际容量限制。桌面休眠记录保留在 PostgreSQL，磁盘和内存快照仍依赖原节点存储。数据库备份无法代替快照备份。

向导会在同一台主机上启动一个 API 和两个执行进程。要把 API、Kubernetes worker 和 Operator 放到集群中运行，同时保留桌面调度，请按[单节点统一工作台](helm.zh-CN.md#单节点统一工作台)操作。每种执行角色同时只有一个活动进程。进程失联后，另一类任务继续使用自己的执行器。管理员可检查 `/healthz` 中的 `shared_control`、`profiles_ready` 和 `/v1/quota` 中的安装 ID。两项运行环境都就绪时应看到 `kubernetes-gvisor` 和 `local-firecracker`。后者是桌面执行器的内部标识，仍须通过 Kubernetes 调度检查。

**已有安装**请先验证备份并排空任务。原独立桌面和网关的 SQLite 记录不会自动导入，原密钥也不会扩大权限。不要将旧安装的 ID 直接改成新 ID。首次以分角色模式运行后，数据库会拒绝旧式独占 Worker。回退需要恢复切换前相互匹配的服务、元数据和节点存储。

## 验证安装

在客户端终端，将 `profile` 设为开头表中的公开名称（例如 `kubernetes-gvisor`）。先核对 API 的安装 UUID，确认 worker 有心跳，再看选定的 profile 能不能用：

```bash
cli="$install/bin/goldenhoop"
health | jq -e --arg id "$instance" 'select(.installation_id == $id and .worker_ready == true)'
"$cli" profiles | jq -e --arg p "$profile" '.[] | select(.id == $p and .availability == "available")'
```

`available` 表示 worker 已联系到实际的 guest，并确认探测用沙箱回收完毕。接着以调用方身份试一次。`image` 填获准的工作镜像摘要或 Firecracker 根磁盘摘要；`cpu`（毫核）、`memory`（字节，整 MiB）、`pids` 和 `ttl`（秒）按该安装允许的资源和时限取值。gVisor 的 `pids` 必须等于 kubelet 固定上限，Kata 则必须等于 `guestTaskLimit`。下面使用含 `/bin/cat` 的 guest，令牌需要能创建、执行命令和删除测试沙箱。

```bash
key=$(cat /proc/sys/kernel/random/uuid)
created=$("$cli" create --profile "$profile" --image "$image" --ttl "$ttl" \
  --cpu-millis "$cpu" --memory-bytes "$memory" --pids "$pids" --idempotency-key "$key")
id=$(jq -er '.sandbox.id' <<<"$created")
printf '%s\n' "$id" > "$work/sent"
passed=false
if "$cli" file-put "$id" "$work/sent" verify.txt &&
   "$cli" exec "$id" -- /bin/cat /workspace/verify.txt > "$work/observed" &&
   cmp "$work/sent" "$work/observed"; then
  passed=true
fi
"$cli" delete "$id"
"$cli" get "$id" | jq -e 'select(.state == "terminated" and .cleanup == "complete")'
test "$passed" = true
```

检查输出里的沙箱 ID 是否与刚创建的 ID 一致。这样能核实文件确实写到了这个沙箱，命令也能把内容读出来。最后确认**同一个沙箱**的 `state` 是 `terminated`、`cleanup` 是 `complete`。如果创建超时，记下终端里已经显示的沙箱 ID、操作 ID 和请求键。先查询原请求，确实没收到操作编号时再用同一个键重发相同请求。

## 排错

| 现象 | 下一步 |
| --- | --- |
| 无法生成 scope 清单，提示命名空间、类或池不符 | 将实际 UID、Pod Security 标签、handler 或池标签与 scope 对照。若对象已被重建，先核对原工作负载；把新 UID 填进旧记录不能恢复它。 |
| API 能访问，profile 却不可用 | 查看 `"$cli" profiles` 中的 `reason`。先查 worker 的数据库和私有节点路由，再查 gVisor 的 guard 和 handler、Kata 的 CNI 和 guard，或 Firecracker 节点的 KVM 和固定 guest 文件。系统不会自动降级到其他运行时。 |
| 删除后资源一直没有释放 | 用 `"$cli" get "$id"` 查沙箱，知道删除操作 ID 时再用 `"$cli" operation "$operation_id"` 查该操作。保留原 worker、分配库和节点，核对原始预留记录或 VM 回执。不要为了消掉状态而移除 finalizer、删命名空间或清空分配库，否则 worker 可能再也确认不了原资源是否已回收。 |

<a name="recovery"></a>

## 备份和恢复

需要统一备份数据库、对象存储和磁盘时，请先看[整体备份和恢复演练](operations.zh-CN.md#full-backup)。以下是集群额外要核对的内容。

先暂停新任务，等正在处理的操作结束。记下仍未解决的 ID，再停止 API 和 worker。要让数据库、S3 对象和磁盘副本对应同一时刻，先停止写入这些数据的虚拟机和其他程序。

用 `pg_dump --format=custom` 备份元数据库和分配记录数据库。另行保存 S3 对象及其原始名称和校验值、授权范围配置、节点身份、持久卷或虚拟机磁盘、服务配置。如果使用了密钥库，还需要原密钥。

用 `pg_restore --exit-on-error` 恢复到空数据库，将对象恢复到原 S3 端点和桶；worker 会拒绝已改变的存储命名空间。先用恢复出的元数据和原运行时状态启动一个 worker，在重新接入流量前核对安装 UUID、profile 和未完成的 ID。[存储恢复测试](development/verification.zh-CN.md#what-acceptance-covers)在真实 Docker 沙箱上替换过 PostgreSQL 和 S3；你所在集群的分配库、PVC 和节点磁盘仍需单独做恢复演练。

<a name="remove"></a>
<a name="退役这套安装"></a>

## 从集群卸载 GoldenHoop

先停止接收新任务，保留 worker 和节点服务，直到本次安装的沙箱都已确认回收。再决定保留或导出哪些持久产物和卷：删除沙箱不等于同意丢弃这些数据。停服务后，照保存的清单核实当前归属，再移除该安装的授权和策略。不要连带删除共享 CRD、RuntimeClass、StorageClass 或其他安装的资源。只有在 UID 仍等于最初创建的专用命名空间、里面也没有要保留的东西时，才删除该命名空间。

## 已验证的配置

[发布验收](development/release.zh-CN.md#what-release-acceptance-verifies)在全新的 kind 集群中检查安装对象和授权，另行测试发行包的 gVisor、Kata、Firecracker 路径。只应用清单还没有在你的集群里跑过 guest，也没有验证卷或灾难恢复。
