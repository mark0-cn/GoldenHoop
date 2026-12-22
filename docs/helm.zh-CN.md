# 用 Helm 部署 Kubernetes 管理服务

[English](helm.md) · [安装集群](interactive-installation.zh-CN.md#cluster) · [集群管理员指南](kubernetes-installation.zh-CN.md)

需要桌面或 QEMU 虚拟机时，请直接看[单节点统一工作台](#单节点统一工作台)。默认配置只运行命令工作负载，并关闭桌面接口。

已有可运行沙箱的 Kubernetes 集群，想让 API 和执行任务的后台服务（worker）也在集群里运行，可以用本页的方法。两者通过本机地址通信，Chart 会把它们放进同一个 Pod。默认启动两个副本，一个处理请求，另一个准备接手。

## 1. 准备命名空间和镜像

1. 按[集群安装指南](kubernetes-installation.zh-CN.md#prerequisites)准备专用工作负载命名空间、运行时、节点连接、相应的 Operator、PostgreSQL 元数据库和分配记录数据库，以及兼容 S3 的存储。
2. 另建一个运行管理服务的命名空间。下文用 `control`。迁移现有服务时，先暂停新任务并停止原 API 和 worker，避免同时接收请求。
3. 用[经过校验的 Kubernetes 安装包](kubernetes-installation.zh-CN.md#verify-the-release-bundle)构建管理镜像。使用[管理服务 Dockerfile](../packaging/helm/Dockerfile)，构建目录是包含 `bin/` 的那一层。推送镜像到自己的仓库，把完整的 `镜像名@sha256:摘要` 赋给 `CONTROL_IMAGE`。同样为 HAProxy 3.x 配置 `PROXY_IMAGE`。

## 2. 准备凭据和证书

用已有的密钥管理流程，在 `control` 中创建以下 Secret。Chart 只引用名称。

| 默认 Secret 名称 | 需要的内容 |
| --- | --- |
| `goldenhoop-api` | `api-token`、`metadata-url` 和数据库需要的 CA 文件 |
| `goldenhoop-worker` | 同一个 `metadata-url`、`worker.json`、授权范围配置、读写分开的 kubeconfig、分配记录库地址、节点连接、证书和密钥 |
| `goldenhoop-s3` | `endpoint`、`bucket`、`region`、`access-key` 和 `secret-key` |
| `goldenhoop-gateway` | 含证书链和私钥的 `server.pem`，以及校验其他副本使用的 `ca.crt` |

配置文件里的路径写成 `/private/键名`。TLS 证书应同时覆盖服务域名和副本间通信域名。本例使用 `lab-gh.control.svc.cluster.local` 和 `lab-gh-peer.control.svc.cluster.local`。如果集群 DNS 后缀不同，设置 `clusterDomain`。

## 3. 部署并验证

在有集群管理权限的电脑上，进入对应版本的源码根目录，确认当前 context，再用 Helm 3 执行下面的命令。升级期间会临时多出一个 Pod，请提前预留资源。

```bash
helm upgrade --install lab packaging/helm/goldenhoop --namespace control \
  --set-string image="$CONTROL_IMAGE" --set-string proxyImage="$PROXY_IMAGE" \
  --atomic --wait --timeout 15m
kubectl -n control get pods,services,pdb
```

检查两个 Pod、服务和 Pod 中断预算（PDB），再用 `helm history lab -n control` 查看部署版本。用 HTTPS 服务地址连接，核对原安装 ID 和可用运行时。按[验证安装](kubernetes-installation.zh-CN.md#verify-the-installation)写入文件、执行命令并确认沙箱已释放，之后再开放新任务。

- 两个及以上副本默认允许一个 Pod 因计划维护暂时不可用。滚动更新允许多启动一个 Pod，同时要求已有服务保持可用。只运行一个副本时设置 `replicas=1`，此时没有中断预算。
- 不需要列出整个集群的节点时，可设 `observeNodes=false`。配置链路跟踪时，把 `traceEndpoint` 指向包含 `/v1/traces` 的 HTTPS 地址。查看[监控和告警](diagnostics.zh-CN.md#monitor-operations)。

## 4. 升级、回退和主备切换

换版本或更换凭据时，继续使用 `--atomic --wait`。轮换凭据时，更新相关 Secret 的名称以触发重新部署。Helm 3 会撤回失败的升级，首次安装失败时会移除这次创建的发布资源。外部数据库、分配记录、S3 和持久卷需要[单独备份](operations.zh-CN.md#full-backup)。

两个副本用 PostgreSQL 中同一把锁决定谁处理任务。备用副本先检查自身配置、实例 ID、分配记录库和 S3。只有拿到锁的副本才会执行沙箱启动检查。HAProxy 通过专用网络检查各副本，用 TLS 验证身份，把流量发给当前主副本。切换时若请求中断，用原来的请求键和参数找回结果。

演练时使用独立测试集群。移除当前主 Pod，等待新副本的运行时就绪，再核对安装 ID、原先保留的文件、新任务和资源释放情况。若要检查错误配置的回退，再核对 `helm history` 与当前 Pod。开发环境可以用 Helm 3 和 PyYAML 运行 `python3 tests/helm_contract.py` 做离线检查。

## 单节点统一工作台

需要用同一套登录、项目和配额管理开发环境与可休眠桌面时，选择这套部署。API 和 Kubernetes worker 在**同一个 Pod** 中运行，Operator 单独部署。节点路由、桌面 worker、Firecracker 管理器和 HTTPS 入口保留在节点上。替换控制面 Pod 时访问会短暂中断。单节点发生故障时，需要先恢复节点。

### 核对现有安装

1. 先按[集群安装指南](kubernetes-installation.zh-CN.md)部署由 Kubernetes 调度的沙箱和桌面。核对安装 ID、节点名和 UID、桌面镜像摘要、工作负载命名空间、节点私网地址、集群 API 地址。确认 KVM、systemd 254 以上、cgroup v2 和桌面资源预留均可用。下方工具用于安装器的默认回环端口、单个已登记的 gVisor 节点和专用 PostgreSQL、S3。外部存储或多节点需另行核对连接路径。
2. 沿用项目 ID、服务凭据加密密钥和已有授权。备份 PostgreSQL、分配日志、对象、镜像登记目录、节点磁盘、内存快照、K3s 数据及配套密钥，在隔离环境里检查恢复结果。使用 QEMU 时，登记目录需要所选节点上独立的可写持久卷。另算虚拟机磁盘容量。整机保留需要先验证 CSI 克隆。
3. 两个程序和 Chart 使用同一个经过审核的提交。构建机需为采用合并 `/usr` 目录的 Linux amd64 系统，配备 binutils、CA 证书和项目要求的 Rust 工具链。输出目录使用源码目录以外的私有空目录。

```bash
export GOLDENHOOP_BUILD_REVISION="$(git rev-parse HEAD)"
cargo build --release --locked -p goldenhoop-control --bin goldenhoopd --features kubernetes
cargo build --release --locked -p goldenhoop-kubernetes --bin goldenhoop-kube-operator --features runtime
```

将这两个程序、`haproxy`、`viewer.json` 以及 `control.json` 中登记的 `goldenhoop-<平台>-<sha256>[.exe]` 客户端放入 `$INPUT`。提供核准的 `SHA256SUMS`，摘要与文件名之间用两个空格。构建目录中不得包含安装密钥。固定构建机系统软件版本，HAProxy 需支持 TLS、DNS 和健康检查。

```bash
python3 packaging/helm/build_shared_images.py --input "$INPUT" --output "$WORK/images" \
  --revision "$GOLDENHOOP_BUILD_REVISION" --repository "$REGISTRY/goldenhoop"
```

将 `control.tar` 和 `transport.tar` 导入节点上 Kubernetes 使用的 containerd 命名空间，或发布到已批准的镜像仓库。逐一核对 `images.json` 中的镜像清单摘要。两个命名空间都要能读取镜像。把其中的 `proxyImage` 赋给 `PROXY_IMAGE`。

### 准备连接与角色凭据

在原节点上以安装目录的拥有者身份执行，准备 Python 3.10 以上、PyYAML，先执行 `umask 077`。`WORK` 为权限 0700 的绝对路径。私有输入均使用 `PRIVATE_ROOT` 下的绝对路径。`OPERATOR_CONFIG` 使用专门授予资源预留权限的 kubeconfig。不要把管理员 kubeconfig 交给工作负载或 Operator。下例的发布名为 `lab`，命名空间为 `control` 和 `data`。`DATA_INSTANCE` 取自存储 Pod 的 `app.kubernetes.io/instance` 标签，确认 `postgres` 和 `s3` 能选中预期的 Pod。

```bash
python3 packaging/helm/project_shared.py --private-root "$PRIVATE_ROOT" \
  --service "$SERVICE" --exit-routes "$EXIT_ROUTES" --operator-kubeconfig "$OPERATOR_CONFIG" \
  --installation "$INSTALLATION_ID" --api-server "$APISERVER" --node-name "$NODE" \
  --node-uid "$NODE_UID" --node-address "$NODE_IP" --output "$WORK/roles"
python3 packaging/helm/render_transport.py --release lab --control-namespace control \
  --data-namespace data --data-instance "$DATA_INSTANCE" --node-address "$NODE_IP" \
  --dns "$CLUSTER_DNS_IP" --proxy-image "$PROXY_IMAGE" --output "$WORK/links"
```

两条命令只在本地生成文件。私下检查输出内容。Pod 启动时会将配置复制到私有内存，轮换凭据时更换 Secret 名称触发更新。

| 位置 | 需要准备的内容 |
| --- | --- |
| 控制面命名空间 | `roles` 中每个目录单独建一个 Secret，分别填写 `apiSecret`、`workerSecret`、`shared.operatorSecret` 和 `storageSecret`。无法核实节点观察身份时设置 `observeNodes=false`。 |
| 控制面的 `tlsSecret` | `server.pem`、`ingress-ca.crt`、`desktop-ca.crt`、`desktop-client.pem`、`storage-ca.crt`、`storage-client.pem` |
| 数据服务的 `postgres-private-tls` 和 `s3-private-tls` | 分别准备独立的 `server.pem` 和 `storage-ca.crt`，将对应的 `.cfg` 文件以 `link.cfg` 为键名放入。 |
| 节点服务 | 使用 `host.cfg` 和 `WorkingDirectory=%d`，通过 systemd 加载 `ingress-ca.crt`、`ingress-client.pem`、`desktop-ca.crt`、`desktop.pem`、`storage-ca.crt`、`host-storage-client.pem`。 |

入口、桌面、存储分别使用独立 CA。各 PEM 含证书链和私钥。服务端证书的 DNS 名称必须匹配 `names.json`，自定义集群域名时一并调整。CA 私钥留在 Pod 外。以实际挂载路径执行 `haproxy -c`。确认缺少客户端证书时连接会被拒绝。本机的 PostgreSQL 和 S3 地址保持不变，跨 Pod 连接由 HAProxy 验证证书及服务域名。

### 切换和验收

1. 核对 `transport.json` 和两份策略性合并补丁，在服务端预演。应用私有 Service、NetworkPolicy，逐个执行 `kubectl -n data patch statefulset NAME --type=strategic --patch-file FILE`。每次等待更新完成，核对 PVC 标识、数据库或 S3 的健康状态。检查其他网络策略是否额外放行了访问，工作负载不得直连原始存储端口。
2. 暂停新请求，核实没有待处理分配，停止原 API、两个 worker、Operator 和存储端口转发。保存原配置。节点路由绑定 `$NODE_IP:18443`，该端口和桌面端口 18444 只允许受信连接。用低权限系统用户加载 `host.cfg`，在本机 17893、17432、17900 提供服务。保留桌面调度、Firecracker 管理器、存储配置，为节点执行服务指定 `worker --shared-worker --runtime firecracker --desktop-rpc-port 17894` 和原有参数。任何时候只能有一个活动的桌面执行服务。
3. 准备 `$WORK/values.yaml`，将以下占位符替换成实际摘要和标识。仅在已配置 QEMU 时填写 `shared.registryClaim`，保留原登记目录的内容，挂载后应位于 `/registry/data`。该卷与 PostgreSQL、S3 的卷分开。

```yaml
image: "<control repository>@sha256:<digest>"
proxyImage: "<transport repository>@sha256:<digest>"
replicas: 1
apiSecret: lab-api-v1
workerSecret: lab-worker-v1
storageSecret: lab-s3-v1
tlsSecret: lab-transport-v1
shared:
  enabled: true
  build: "<40 lowercase hex characters from GOLDENHOOP_BUILD_REVISION>"
  operatorSecret: lab-operator-v1
  nodeName: "<registered hostname label>"
  nodeUID: "<registered Kubernetes node UID>"
  nodeAddress: "<private IPv4>"
  desktopImage: "sha256:<approved rootfs digest>"
  nodeTLSName: desktop.gh.internal
  postgresService: postgres-private.data.svc.cluster.local
  s3Service: s3-private.data.svc.cluster.local
  registryClaim: ""
```

```bash
helm upgrade --install lab packaging/helm/goldenhoop -n control -f "$WORK/values.yaml" --wait --timeout 15m
kubectl -n control rollout status deployment/lab-gh
kubectl -n control rollout status deployment/lab-gh-operator
```

通过已认证接口核对安装 ID、`shared_control`、`build_revision` 和就绪的执行环境。用原 HTTPS 地址重新连接。用临时项目验证保存和恢复版本、桌面休眠与唤醒、浏览器预览及资源回收。空闲时替换控制面 Pod，重新发起请求。本地 worker 登记与数据库尚未匹配时，入口可能短暂返回 503。检查通过后再恢复流量。保留节点的版本配置和加密的凭据恢复副本，删除临时明文文件。

**回退时**先停止入口和新部署的两个 Deployment，确认原服务能安全接管同一份数据，再恢复节点路由、存储连接、Operator、API 和对应的开机启动设置。若已产生新写入，先核对变更或在隔离环境恢复一致的备份。Helm 回退无法恢复外部证书、数据库记录、持久卷和节点磁盘。

## 存储与恢复核对

统一部署时，将已绑定的两个卷的申请量写入 `shared.storagePlan`。用整数 MiB 填写 `postgres_mib` 和 `object_mib`。只有确认数据库、对象存储和登记卷共用同一节点文件系统后，才把 `shared_local_path` 设为 true。控制台分别显示申请量和实测余量。独立强制限容的卷会预留一半用于日志、元数据和维护。不要为修改 PVC 声明而重建正在使用的数据服务。

停止写入后，把系统盘登记记录纳入备份，并给备份进程提供需要保留的基础盘、工作盘和恢复点的只读文件。不要挂载客体分区。按逻辑磁盘 UUID 在私有恢复配置的 `system_disks` 下逐项填写已绑定的 PVC UID、绝对路径和**原始盘内容**的 SHA-256。项目数据库、对象存储和 Firecracker 记录也要来自同一恢复集。

```yaml
system_disks:
  "<逻辑磁盘 UUID>":
    claim_uid: "<已绑定的 PVC UID>"
    source: /private/readonly/disk.img
    sha256: "<核实过的原始盘 SHA-256>"
```

确认所有写入者已停止后，运行 `goldenhoop backup create --quiesced --config "$PLAN"` 并保存返回的 ID。切换前使用 `goldenhoop backup drill "$ID" --config "$PLAN"` 演练。恢复到**新目录**时，系统会逐个重建并核对 `system-disks/<uuid>/disk.img`。重新绑定 PVC、安装凭据、核对节点和开机验收仍需由管理员完成。记得在另一台主机上保留独立副本。

批量创建涉及数据库结构升级。首次启动前先备份数据库。需要返回旧程序时，先停写，再一起恢复对应版本的数据库、服务配置和盘登记记录。禁止把历史 Kubernetes 对象 UID 直接套用到新卷上。

<a name="vm-web"></a>

## 为仅桌面镜像启用网页访问

使用专用 KubeVirt 命名空间。IPv4 网络插件必须实际执行双向 NetworkPolicy，并能阻止访问宿主节点。启用前用一次性 Pod 验证直连会被拒绝。如果有放宽隔离的其他策略、到网关途中会改写源 Pod 地址，或命名空间管理权限交给了不可信用户，请保持关闭。

```yaml
shared:
  enabled: true
  registryClaim: qemu-registry
  vmWeb:
    enabled: true
    namespace: goldenhoop-qemu
    providerAccount: goldenhoop-qemu
```

使用实际的 QEMU 命名空间和服务账号。已配置 `shared.diskCopy` 时可沿用其中的同名字段。图表新增内部 IPv4 服务，禁止外部主动连接虚拟机，限制联网桌面只能连接控制 Pod 的专用 DNS 和网页端口。服务账号只增加查询该服务和列出虚拟机命名空间网络策略的权限。统一 API 启动时核对服务和隔离策略，Worker 接入 [KubeVirt 网卡](https://kubevirt.io/user-guide/network/interfaces_and_networks/#masquerade)前再次核对。核对失败时拒绝联网申请。

请用临时桌面验证离线、拦截、放行及撤销，再向用户提供服务。整个运行期间均需保留隔离策略。关闭功能或回退图表前先停止已联网的虚拟机。操作方法见[桌面使用说明](agent-workspaces.zh-CN.md#qemu-disks)。

<a id="desktop-tools"></a>

## 为 Windows 启用文件上传和原生快照

仅用于统一工作台的单写登记卷。控制 Pod 和 KubeVirt 启动 Pod 必须位于同一台 Linux x86-64 节点。需使用本机文件系统、标准 kubelet 路径、UID 107 的非特权 KubeVirt、libvirt 的 QEMU 客户端库和支持 QMP 原生快照任务的 QEMU。节点工具读取指定启动 Pod 的本地套接字，降权后才连接 libvirt。控制 Pod 不挂载 kubelet 目录。请保持登记卷仅对控制面可写。

先核实 `REGISTRY` 指向该 PVC 上含 `installation` 的真实目录，所有者为 65532，组和其他用户均无访问权限。将 `QEMU_NAMESPACE`、`INSTALLATION_ID` 设为当前的 QEMU 命名空间和安装 UUID。下面是首次安装示例。在同一版源码目录构建，Ubuntu 节点需安装 `libvirt0`。数据卷须先于套接字挂载，独立磁盘应为套接字添加 `RequiresMountsFor=` 和 `ConditionPathIsMountPoint=` 指向实际挂载点。

```bash
cargo build --release --locked -p goldenhoop-control --features kubernetes --bin goldenhoop-desktop-node
test -n "$QEMU_NAMESPACE" && test -n "$INSTALLATION_ID" && test -n "$REGISTRY" && sudo test -f "$REGISTRY/installation" || exit 1
sudo install -Dm0755 target/release/goldenhoop-desktop-node /usr/local/libexec/goldenhoop-desktop-node
sudo install -m0644 packaging/systemd/goldenhoop-desktop-tools{.socket,@.service} /etc/systemd/system/
sudo ln -sT "$(sudo realpath -e "$REGISTRY")" /var/lib/goldenhoop-desktop-tools
printf '%s\n' "GH_DESKTOP_NAMESPACE=$QEMU_NAMESPACE" "GH_DESKTOP_INSTALLATION=$INSTALLATION_ID" \
  GH_DESKTOP_UPLOAD_MIB=256 GH_DESKTOP_RESERVE_MIB=16384 |
  sudo tee /etc/goldenhoop-desktop-tools.conf >/dev/null
sudo systemctl daemon-reload
sudo systemctl enable --now goldenhoop-desktop-tools.socket
sudo stat -c '%u:%g:%a %F' "$REGISTRY/desktop-node.sock"
```

确认输出为 `65532:65532:600 socket`。将以下示例合并到原有 Helm 配置，保留其他参数。每个文件的上限取两端配置的较小值。节点实际可用空间需足以写入内存并留出示例中的 16 GiB。32 GiB 是所有原生快照的内存预留总额，每个快照按虚拟机配置内存计入全局、账号、模板配额。磁盘发生新写入时还会增加占用。精简置备环境还须核对外层数据存储余量。值设为 0 可分别关闭对应功能。

```yaml
shared:
  desktopTools:
    enabled: true
    snapshotMemoryMiB: 32768
    uploadMiB: 256
```

用独立的临时桌面[验证文件与原生快照](agent-workspaces.zh-CN.md#qemu-disks)。仅支持单一临时 QCOW2 系统盘，基础卷只读。文件上传需要 Windows 内启用 QEMU Guest Agent 文件操作、`guest-exec` 和 `guest-exec-status`。节点只执行固定的临时目录、校验和文件收发操作。使用独立的磁盘复制或桌面联网服务账号时，可通过 `shared.desktopTools.screenshots=true` 启用测试截图，通过 `shared.desktopTools.pauseControl=true` 单独授权暂停和继续运行。仅授予该命名空间下对应子资源的权限。停用前先处理正在使用的桌面，再关闭 Helm 选项和套接字。原生快照无法替代离机备份。

### Windows 项目盘与休眠

更新 API、Worker 和桌面节点工具，确认专用 KVM 节点有 `/usr/bin/qemu-img` 和 `/usr/sbin/mkntfs`，libvirt 支持通过 Unix 套接字传递文件描述符。开启下面的选项前，核对 QEMU 服务账号、注册卷、存储余量和快照预算。使用同一块持久卷的 API 和 Worker 必须能访问节点套接字。先用可丢弃桌面验证。

```yaml
shared:
  desktopTools:
    enabled: true
    privateDisks: true
    pauseControl: true
    screenshots: true
    snapshotMemoryMiB: 32768
    uploadMiB: 256
```

仅为需要收集测试画面的环境启用 `screenshots`。虚拟机在 Kubernetes 完成调度后以暂停状态启动，挂接经过校验的写入层和鼠标设备后才继续运行。每个项目盘独立计费，休眠还预留快照名额和内存对应的磁盘预算。休眠状态和项目盘保存在 QEMU 注册卷。升级 QEMU、KubeVirt 或更换节点前，请先唤醒、备份并正常停止休眠中的桌面。跨架构、跨版本和跨节点恢复没有保证。

<a id="offline-system-disks"></a>

## Windows 离线系统盘复制

这是统一控制面单副本部署的可选能力，默认关闭。需要先配置 QEMU 专用命名空间和登记卷，使用文件系统类型的 PVC，并启用网络策略与 Kubernetes 准入策略。将下列字段合并到原有配置，按实际情况填写命名空间、服务账号、安装 ID 和登记卷名称。

```yaml
shared:
  enabled: true
  registryClaim: qemu-registry
  diskCopy:
    enabled: true
    namespace: goldenhoop-qemu
    providerAccount: goldenhoop-qemu
    installation: "<installation-uuid>"
```

复制程序使用当前控制面已经校验的镜像摘要，以用户和组 107 运行。它使用独立服务账号，不挂载令牌，禁止网络访问。存储类需允许把两个卷挂载到同一节点。来源盘始终只读，复制账号需有读取权限和在目标盘创建文件的权限。复制时跳过全零区段，写满的磁盘仍需完整虚拟容量。请设置存储配额并为将来的写入预留空间。

先核对[准入策略和绑定](https://kubernetes.io/docs/reference/access-authn-authz/validating-admission-policy/)，再给复制服务授予创建 Pod 的权限。策略应限定到专用服务账号，确认检查结果对应当前版本、无表达式警告，绑定操作为 Deny。新增角色只允许查询、创建和删除 Pod。用不同的启动命令做服务端预检，必须被拒绝。升级镜像或停用功能前等待当前复制任务结束。撤销功能时先删除角色绑定，再移除准入限制。

先用一次性测试盘验证来源卷与新卷的身份、版本默认私有、指定用户授权及撤销。确认复制 Pod 和测试资源完成回收。备份时把工作盘、个人快照、已保存的版本卷、登记目录与数据库一起纳入。只回退 Helm 无法恢复磁盘内容。使用方法见[工作区手册](agent-workspaces.zh-CN.md#qemu-disks)。
