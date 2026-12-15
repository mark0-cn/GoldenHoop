# 在 Kubernetes 上预留 Pod、执行命令并确认回收

[English](kubernetes-reservation.md) · [安装集群服务](kubernetes-installation.zh-CN.md) · [Firecracker 节点池](kubernetes-firecracker.zh-CN.md)

如果沙箱长时间停在启动中，先用沙箱 ID 找到 `PodAllocation`，再按记录里的 UID 查找原 Pod。**预留成功、允许调度、来宾可以接收命令**是三个不同的时间点。删除时也要分别确认 Kubernetes 对象已移除，节点上的实际进程已退出。

本文适用于维护 gVisor 或 Kata 节点的管理员和控制器开发者。需要配置公开 API 时，可以直接查看 [gVisor](#public-gvisor-profile) 或 [Kata](#public-kata-profile) 的运行环境。文末的[复现步骤](#verify-in-kind)会创建集群资源、改变测试节点的调度状态，应在独立的临时集群上执行。

## 先查沙箱停在哪一步

| 看到的状态 | 表示什么 | 应该检查什么 |
| --- | --- | --- |
| 有 `PodAllocation`，尚未派发 | 控制器收到预留意图，仍在检查权限、网络和隔离设置 | 命名空间 UID、RuntimeClass UID、准入策略与绑定、默认拒绝网络策略 |
| 已记录 `dispatching`，还查不到 Pod | 创建请求可能已经发出，回复或观察结果尚未返回 | 用原分配记录、代次和预期规格查找 Pod。保留终结器，避免再次创建 |
| Pod 带有调度门控（scheduling gate） | 已为工作负载保留一个不可随意修改的规格，调度器还不能分配节点 | 检查是否请求了激活、镜像摘要和启动检查容器是否匹配 |
| `Releasing` 或 `Released` | 前者正在解除门控，后者表示控制器已重新读取并确认门控移除 | 看原 Pod 是否已调度、初始化容器是否完成，再查工作负载和 agent 的实际状态 |
| 删除请求已受理，仍占用配额 | 可能还在等原 Pod 消失、节点退出回执或存储释放 | 分别核对[节点退出](#native-exit-confirmation)、[分配日志](#postgresql-dispatch-journal)和[卷回收](kubernetes-managed-volumes.zh-CN.md) |

## 为一套安装准备权限和策略

由集群管理员创建独立的工作负载命名空间。需要联网的 operator 和其他服务放在它外面。限制对分配对象、状态和 Pod 的写权限，只授予受信任的管理员和这套安装中相应的服务账号。普通非特权预留使用 `restricted`，需要监督进程的 gVisor 或 Kata 环境使用 `baseline`，同时启用 GoldenHoop 的准入策略。[准备命名空间和 RuntimeClass](kubernetes-installation.zh-CN.md#runtimeclass-for-gvisor-and-kata)

在 `scope.json` 中填入命名空间名 `namespace`、实际 UID `namespaceUid`、API 返回的安装 UUID `installationId`，以及由批准的 RuntimeClass 名称映射到对象 UID 的 `runtimeClasses`。同名对象重新创建后 UID 会变化。控制器每次操作都会核对实际身份。

### 生成清单

使用安装包中的 `goldenhoop-kube-operator`。下表除最后一项外都用于打印配置，先检查输出，再由管理员[应用这一套安装的清单](kubernetes-installation.zh-CN.md#应用选定的-scope)。

| 子命令 | 用途 |
| --- | --- |
| `crd` | 输出 `allocation_crd()` 生成的 PodAllocation 自定义资源定义，包含不可变的请求内容和独立的状态子资源 |
| `admission --scope scope.json` | 输出保护 Pod 创建、更新和解除门控的准入策略与绑定 |
| `network-policy --scope scope.json` | 输出工作负载命名空间的默认拒绝策略 |
| `rbac --scope scope.json` | 输出 operator 使用的服务账号和权限 |
| `node-reader-rbac --scope scope.json` | 输出可信执行节点使用的只读权限 |
| `control-admission --scope scope.json` | 限制控制端可提交的分配内容以及能确认的回执。先安装此策略，再给写入账号授权 |
| `control-rbac --scope scope.json` | 输出控制端写入账号的权限 |
| `run --scope scope.json` | 使用集群内的服务账号运行控制器。集群外部署时显式指定 `--kubeconfig` |

operator 使用的服务账号名为 `goldenhoop-reservations-<去掉连字符的安装 UUID>`。它监视本命名空间内的分配记录和带安装标签的 Pod，写入分配状态及终结器，创建和删除 Pod。它只能读取获准的命名空间和 RuntimeClass，可以列出本命名空间的网络策略，但不能修改策略、读取 Secret 或直接绑定 Pod。对 Pod 的修改也受准入策略约束。

控制端写入账号、operator 和节点只读账号应分别配置。写入账号可以读写获准的分配对象，不能改状态、读取工作负载 Pod 或 Secret、绑定 Pod 或使用 `pods/exec`。实际 Pod 变更由 operator 处理。缺少集群内凭据时，应显式提供对应身份的 kubeconfig。

### 派发前要通过哪些检查？

1. **身份和规格。** 控制器核对原命名空间、RuntimeClass UID 和 handler。预留 Pod 固定镜像摘要、CPU 和内存上限，带有调度门控以及受限的安全配置。
2. **网络策略。** 命名空间里只能有生成的 `goldenhoop-default-deny`，Pod 选择器为空，入站和出站都没有放行规则。Kubernetes 会合并不同策略授予的权限，多一份策略或扩大默认权限都会阻止新派发。回收已有对象不依赖重新发现这份策略。[Kubernetes 网络策略](https://kubernetes.io/docs/concepts/services-networking/network-policies/)
3. **两次服务端预演。** API 服务器要先按本安装的策略和绑定拒绝一份移除了门控的 Pod，再接受原本带门控的预览，并完整保留所有者和受限规格。两次检查都不实际创建 Pod。策略缺失或未生效时，分配留在未派发状态。[准入策略说明](https://kubernetes.io/docs/reference/access-authn-authz/validating-admission-policy/)

控制器先添加终结器（finalizer），用分配对象当前的 `resourceVersion` 记录 `dispatching`，再发出一次创建请求。重启后只接管归属、代次和规格都匹配的原 Pod。即便一直没收到 watch 事件，控制器也会按绝对到期时间处理任务。watch 事件只负责唤醒检查，每次修改前都要重新读对象。

## 在节点上配置隔离环境

### gVisor 仅允许回环网络

在 `scope.json` 中配置 `gvisorLoopback.runtimeClass`，选用 `runtimeClasses` 中一个明确批准的类。它的 handler 必须是 `runsc-loopback`。用[可信启动检查镜像](../images/kubernetes-guard/Dockerfile)的摘要填写 `gvisorLoopback.guardImage`，对应的分配请求在 `spec.loopbackGuardImage` 中固定同一个摘要。已有分配继续使用原摘要进行身份校验与回收。

在每个可调度节点上完成以下操作。

1. 为专用 runsc shim 配置 containerd 的 `ConfigPath`。先看配置文件版本，再选对应的 CRI 配置表。项目固定的 kind 镜像即使运行 containerd 2.x，配置文件仍是版本 2。[gVisor 配置](https://gvisor.dev/docs/user_guide/containerd/configuration/) · [containerd 配置版本](https://github.com/containerd/containerd/blob/v2.3.4/docs/cri/config.md#config-versions)
2. 在该 handler 的 `[runsc_config]` 中设置 `network = "none"` 和 `gvisor-marker-file = "true"`。运行时参数由管理员控制，不能让工作负载覆盖。按节点维护流程重启 containerd，再用 `crictl info` 核对实际生效的 handler。
3. 对需要激活的预留，在创建时将不可变的 `spec.activate` 设为 `true`。控制器先记录原 Pod UID 与 `Releasing`，再复查 RuntimeClass、网络策略和准入预演。只有本安装的服务账号可以针对该 UID 和最新资源版本解除门控。准入策略还会检查 guard 和与 Pod UID 一致的放行回执，工作负载与 guard 的容器规格均须保持原样。

新控制器可从同一 Pod 和放行回执恢复到 `Released`。这之后，启动检查容器还要在来宾里看到 gVisor 标记，并确认网络设备只有 `lo`。Kubernetes 等它成功退出后才会启动工作负载。仅从 API 读到默认拒绝策略，无法判断新 Pod 何时已受保护，也不能覆盖所有节点流量。[初始化容器的执行顺序](https://kubernetes.io/docs/concepts/workloads/pods/init-containers/)

### Kata 使用独立的断网配置

每个节点分配一段互不重叠的 IPv4 子网，在私网或基准测试网段内选择规范的 `/16` 至 `/29` 前缀。将 `subnet` 设为这个节点实际使用的 CIDR，再生成配置。

```bash
goldenhoop-kube-operator kata-detached-cni --subnet "$subnet"
```

在可信节点安装 CNI 的 `dummy` 和 `host-local` 插件，把生成的 conflist 放入 `/etc/cni/goldenhoop-kata-detached`。只将 `kata-qemu-runtime-rs` 这个 containerd handler 的 `cni_conf_dir` 指到该目录，并让它只选取这一份配置。在 Kata runtime-rs 的 `[runtime]` 中设置 `internetworking_model = "none"`。这样 containerd 可以给 Pod 分配地址，dummy 链路没有外部对端，来宾网卡也保持断开。

普通 Kata 预留仍然保留调度门控。生成 CNI 配置本身不会启动工作负载。单独测试启动授权时，使用获准的 `goldenhoop-kata-start-guard` 初始化镜像。它以没有挂载和凭据的方式执行 `/goldenhoop-kube-guard kata-hold`，等待可信节点核实原 Pod、Kata 虚拟机和断网状态。

节点本地的 `goldenhoop-kube-node-route authorize-kata-start` 只授权对应的原初始化进程。收到授权后重新查询原进程是否完成、工作负载是否已启动。确认消息丢失时先检查原 Pod。对外提供 Kata 还需要完成[受监督的 Kata 配置](#public-kata-profile)。

<a name="private-node-routing"></a>

## 通过私有网络联系原节点

控制端和可信 Linux 节点都使用本安装的 scope 和只读身份。控制端按 UID 查找已放行的 Pod，从实际调度结果取得节点名，再查询管理员维护的路由表。请求方无法通过 Pod IP、注解或传入目的地址来改变目标。

在控制端准备 `nodes.json`，把示例节点名、私网地址和证书名称换成实际值。`certificateSha256` 填该节点 DER 格式叶证书的 64 位十六进制 SHA-256 指纹。

```json
[
  {
    "node": "worker-1",
    "address": "192.0.2.10:38463",
    "tlsName": "worker-1.internal.example",
    "certificateSha256": "<64 hexadecimal characters of the DER leaf certificate hash>"
  }
]
```

连接使用双向 TLS。控制端验证节点 CA、DNS 名和叶证书指纹，节点验证控制端 CA 和获准的控制端叶证书指纹。两类身份使用不同的私有信任根，每个节点单独签发证书。轮换期间，节点可暂时同时接受新旧控制端证书指纹。更改信任配置后，重启相应的路由和节点服务。

### 在节点上启动监听服务

将 `controller_pin` 设为控制端叶证书的指纹，替换节点名、监听地址和文件路径。监听地址只用于受信任的基础设施网络。私钥、kubeconfig 和本机 containerd 套接字只交给相应的可信进程。

```bash
goldenhoop-kube-node-route --scope scope.json --kubeconfig reader.conf serve \
  --node worker-1 --listen 192.0.2.10:38463 --controller-ca controllers-ca.pem \
  --controller-certificate-sha256 "$controller_pin" \
  --certificate worker-1.pem --key worker-1.key
```

### 核实一条命令的结果

从原分配记录取得 `allocation` 和 `pod_uid`。前者是 `ghp-` 加去掉连字符的沙箱 ID，后者是该分配记录的原 Pod UID。以下两个例子分别适用于本机执行和通过节点路由执行，任选一条即可。

在实际运行该 Pod 的 Linux 节点上，由有权访问本机 containerd 的管理员执行。

```bash
goldenhoop-kube-node-exec --scope scope.json --kubeconfig reader-kubeconfig \
  --node worker-1 --allocation "$allocation" \
  --pod-uid "$pod_uid" --timeout-seconds 10 -- /usr/bin/id
```

在可信控制端通过节点路由执行。

```bash
goldenhoop-kube-node-route --scope scope.json --kubeconfig reader.conf exec \
  --routes nodes.json --node-ca nodes-ca.pem --certificate controller.pem \
  --key controller.key --allocation "$allocation" \
  --pod-uid "$pod_uid" --timeout-seconds 10 -- /usr/bin/id
```

节点会在检查本机运行时前后读取分配记录和 Pod，确认已经解除门控、guard 已成功结束，并核对节点名、安装身份、命名空间 UID、Pod UID、完整容器 ID 及 CRI 沙箱使用的 `runsc-loopback` handler。命令通过 [CRI ExecSync](https://github.com/kubernetes/kubernetes/blob/v1.36.4/staging/src/k8s.io/cri-api/pkg/apis/runtime/v1/api.proto) 发给原容器。

超时范围为 1 至 120 秒，输出上限为 1 MiB。拿到答复后检查 `exitCode`，标准输出与错误输出分别在 `stdoutBase64` 和 `stderrBase64`。即使工作负载返回非零退出码，CLI 仍可能正常输出这份结果。如果路由缺失或未登记，请修正登记信息。派发后丢失答复时，结果保持未知，路由不会自动重放命令。

<a name="supervised-agent-transport"></a>

### 用 agent 保留运行状态和事件

要使用 `AgentRequest` 和 `AgentReply`，创建预留时需启用 `supervised_agent` 和 `confirm_native_exit`。在安装范围的 `agentImage` 中固定管理员批准的镜像摘要。镜像必须包含 `/usr/local/bin/goldenhoop-agent`。普通非 root 预留仍沿用原来的运行方式。

监督进程需要来宾中的六项 Linux 权限来管理工作区和切换子进程身份。用户命令使用 UID 和 GID 1000。根文件系统只读，三个可写挂载都是有容量上限、以内存为后端的 `emptyDir`。Pod 不携带服务凭据，启动时仍要核对回环网络，删除时仍要确认实际退出。

将 containerd 的 CRI 流式接口限制在可信节点的 IPv4 回环地址。节点先核对原 Pod、容器和运行时身份，申请一次性 CRI exec 令牌，再核对一次。令牌只能执行固定的 agent `rpc` 命令。把请求写入 `request.json` 后，在控制端执行以下命令。

```bash
goldenhoop-kube-node-route --scope scope.json --kubeconfig reader.conf agent-rpc \
  --routes nodes.json --node-ca nodes-ca.pem --certificate controller.pem \
  --key controller.key --allocation "$allocation" \
  --pod-uid "$pod_uid" < request.json
```

请求从标准输入送入，只有 [CRI v4 流返回成功结束状态](https://github.com/kubernetes/cri-streaming/blob/v0.36.4/pkg/streaming/remotecommand/exec.go#L43-L68)后才接收结构化答复。流中断时保留未知结果。该路径无需开放 Pod 网络端口，也不会交给调用者任意执行 supervisor 命令的权限。

**核对宿主机任务数。** 如果预留声明了 `hostTaskLimit`，节点须运行 cgroup v2 并由 systemd 管理 Pod 控制组。为每个 kubelet 配置对应的 `podPidsLimit`，让节点服务能看到宿主机的 PID 和 cgroup 命名空间。获取令牌前和实际打开流前，节点都会从 CRI 进程定位原 gVisor Sentry，核对 Pod slice、containerd scope、Pod UID 和沙箱 ID，再逐项检查 `pids.max`、CPU 配额和内存上限。缺少控制器、无限制、配额不匹配或控制组被替换都会阻止派发。任务预算也计入运行时和监督进程的开销。即使命令被拒绝，仍要独立核对运行时身份和退出情况。[Kubernetes 节点 PID 限制](https://kubernetes.io/docs/concepts/policy/pid-limiting/)

**受监督的 Kata。** 在 Linux x86-64 上向已放行的 Kata 分配发送请求时，加上 `--kata`。节点还要核对原 QEMU 和 shim 进程。私有路由支持 ping、普通命令、事件和工作区文件，暂不支持会话和代码上下文。私有路由通过硬件检查后，仍需单独验证对外服务。

### 节点上还有资源吗？

原分配回执仍保留时，可向当时执行工作负载的节点发出只读查询。

```bash
goldenhoop-kube-node-route --scope scope.json --kubeconfig reader.conf observe \
  --routes nodes.json --node-ca nodes-ca.pem --certificate controller.pem \
  --key controller.key --allocation "$allocation" \
  --pod-uid "$pod_uid"
```

节点分别读取 CRI 沙箱和容器清单，核对原 Pod UID 后返回就绪沙箱数、运行中容器数和各自的记录总数。总数可能包含已停止对象的历史记录。两次读取并非同一时刻，即便运行数都为零，也不能据此确认回收或复用原名称。节点不可达、缺少调度结果或回执已确认并移除时，查询会报错。

<a name="control-plane-allocation-intents"></a>

## 控制端怎样记录请求，重启后从哪里继续？

Rust 的 `ControlReservations` 接口把一次预留分成几个可以恢复的步骤。给控制端授权前，先安装 `control-admission` 生成的策略。Pod 由 operator 管理，控制端通过分配对象发出请求。

1. 用 `prepare` 生成 `AllocationIntent`，保存固定的请求内容、独立提交 ID 和确定的名称。
2. 先持久化派发决定，再调用一次 `submit_once`。写入答复丢失时，用 `recover` 读取同一意图对应的对象。内容必须匹配。暂时找不到原对象时保持未决，不能重新创建。
3. 观察到 Kubernetes 分配对象的 UID 后，保存 `AllocationReceipt`。将它传给 `observe` 和 `request_collection`，以免误操作同名的替代对象。
4. 删除时提交原 UID 和刚读取的资源版本。分配对象会留在终止过程中，直到 operator 回收原 Pod 并移除自己持有的终结器。
5. 控制端还有一个单独的回执终结器。记下 `podObjectCollected` 后，调用 `acknowledge_api_collection`。准入策略只允许写入账号对已经终止中且已完成对象回收的原记录解除这项保留。

到这一步可以确认 Pod 对象已从 API 消失。判断工作负载是否真的停止时，还要看节点上的退出证据。节点失联或确认消息丢失时，仍要保留原记录。

<a name="native-exit-confirmation"></a>

### 怎样确认原进程已经退出？

为新的受保护 gVisor 预留设置 `ReservationRequest.confirm_native_exit`。先更新 CRD 和准入策略，再用 `goldenhoop-kube-operator run --scope scope.json --exit-routes exit-routes.json` 启动 Linux operator。该文件的 `routes` 使用[节点路由表](#private-node-routing)的格式，另填 `nodeCa`、`certificate` 和 `key` 的路径。文件留在可信的 operator 上。每个可调度节点都要有登记了证书指纹的节点服务，否则相应操作会停在等待确认阶段。

删除时，Pod 自己的终结器会把对象保留下来，让 kubelet 处理实际停止过程。根据原 Pod 的运行历史，需要的证据有所不同。

| 原 Pod 的情况 | 可以确认退出的条件 |
| --- | --- |
| 始终未绑定节点 | 重新读取原 UID，确认对象已经进入删除流程且仍未绑定。Kubernetes 不再为删除中的 Pod 绑定节点，此时回执可以没有节点退出记录 |
| 运行时已记录绑定 | 核对终止时的 Pod UID、资源版本和容器 ID。原节点服务的证书、节点启动 ID 和 containerd 套接字都要匹配，并确认该运行时已没有未结束的 CRI 记录。即使 kubelet 已清掉停止记录，也可按原绑定核验 |
| 从未记录运行时绑定 | 必须保留可核实的原生退出码和结束时间，同时看到 gVisor 沙箱已停止，并确认不存在未结束的 CRI 记录 |

operator 先保存退出回执，随后按原 UID 和最新资源版本移除 Pod 的终结器。若在这两步之间重启，可按已保存的回执继续。控制端等原 Pod 从 API 消失后才确认另一份对象回执。同名新 Pod 保持原状。[Kubernetes 对删除中 Pod 的绑定检查](https://github.com/kubernetes/kubernetes/blob/v1.36.4/pkg/registry/core/pod/storage/storage.go#L210-L218)

若既没有原始绑定又没有退出记录，系统会继续等待。节点重启、containerd 套接字更换或节点证书变化后，不能用新运行时的空清单替旧工作负载作证。原进程退出后，节点文件、挂载和存储服务记录还需分别回收，因此日志仍保留对原名称的占用。

<a name="postgresql-dispatch-journal"></a>

## PostgreSQL 怎样防止重复派发？

启用 `postgres` 构建功能后可使用 `DurableReservations`。由数据库管理员在控制端启动前安装 `ALLOCATION_JOURNAL_SCHEMA` 对应的[分配日志表](../crates/kubernetes/src/allocation-journal-v1.sql)。升级时先停止旧写入进程，执行当前版本的 SQL，再让所有写入进程使用同一套规则。

使用可写、开启 `fsync` 的 PostgreSQL 服务。运行账号对两张日志表需要 `SELECT`、`INSERT` 和 `UPDATE` 权限。由管理员配置 SQLx 连接池，远程连接使用 `sslmode=verify-full`。即使会话默认异步提交，授权或确认外部操作的事务仍需同步提交。

| 中断或重试发生在何时 | 从日志恢复时怎么做 |
| --- | --- |
| 准备请求时 | `prepare` 保存精确意图和绝对到期时间。同一沙箱、同一代次的参数变化会被拒绝 |
| 取消比准备更早到达 | `fence_collection` 与 `prepare` 锁定同一个数据库键。若先提交了关闭记录，迟到的准备请求无法再开启这一代。若准备先完成，则撤销未派发的意图，或保留已派发的原决定等待核对 |
| 已决定创建，但 Kubernetes 未返回结果 | 创建决定只记录一次。后续进程只能查原提交。找不到原对象时继续保留名称，即使收到停止请求，也不能重新提交 |
| 删除请求中断 | `request_collection` 先写入停止决定，随后才能向 API 请求删除。`reconcile` 保存原 UID 和回收观察结果后再确认回执。确认消息丢失时，新进程可从数据库继续 |
| Kubernetes 返回版本冲突 | 保留原决定和 UID，重新读取资源版本后再核对。不确定的答复既不能授权再次创建，也不能证明已回收 |

公开 API 的沙箱操作和执行历史使用自己的元数据存储。即使公开服务使用 SQLite，Kubernetes 分配日志仍需单独配置 PostgreSQL。[元数据库配置](control.zh-CN.md#postgresql-metadata)

<a name="public-gvisor-profile"></a>

## 对外提供 gVisor 沙箱

在 Linux 服务器上准备前述 CRD、准入规则、默认拒绝策略、operator、节点路由和各自的身份。核对 scope 的安装 UUID 与通过认证的 `GET /healthz` 一致。两份 kubeconfig 应使用不同账号，连接同一台已验证 TLS 证书的 Kubernetes API 服务器。

从源码构建时，在仓库根目录执行以下命令。

```bash
cargo build --locked -p goldenhoop-control --features kubernetes
```

在可信 worker 上创建 `/etc/goldenhoop/kubernetes.json`。把文件路径换成实际的绝对路径，将 `podPidLimit` 设为每个可调度节点上 kubelet 的固定值。凭据和私钥都留在工作负载之外。

```json
{
  "scope": "/etc/goldenhoop/scope.json",
  "writerKubeconfig": "/etc/goldenhoop/writer.conf",
  "readerKubeconfig": "/etc/goldenhoop/node-reader.conf",
  "journalUrlFile": "/etc/goldenhoop/private/journal.url",
  "routes": "/etc/goldenhoop/nodes.json",
  "nodeCa": "/etc/goldenhoop/nodes-ca.pem",
  "certificate": "/etc/goldenhoop/worker.pem",
  "key": "/etc/goldenhoop/private/worker.key",
  "podPidLimit": 256
}
```

若已启动 `goldenhoopd api` 并使用本机 SQLite，确认 `goldenhoopd` 在 `PATH` 中，再指定同一数据库启动一个 worker。使用 PostgreSQL 元数据的服务请按[集群服务配置](kubernetes-installation.zh-CN.md#installer-service-role)启动。

```bash
goldenhoopd --database /var/lib/goldenhoop/control.sqlite worker \
  --runtime kubernetes --kubernetes-config /etc/goldenhoop/kubernetes.json
```

在 `GET /v1/profiles` 中核对 `kubernetes-gvisor`。worker 须实际启动受监督的 Pod，验证 agent 协议并回收探测实例，才能报告 `available`。创建请求使用固定的 agent 镜像摘要，CPU 至少 50 毫核，内存为整 MiB，`pids` 等于 kubelet 的固定任务上限。沙箱仅使用回环网络，运行环境不可用时不会改用 Docker。

按[安装验证步骤](kubernetes-installation.zh-CN.md#verify-the-installation)写入文件、执行命令并核实删除。命令、可续读事件和文件接口都使用原分配 UID 和原 Pod UID。worker 重启后先恢复原 PostgreSQL 预留。gVisor 还支持[批量任务](sandbox-batches.zh-CN.md)和[预热池](sandbox-pools.zh-CN.md)。CSI 卷的声明和实际存储由[托管卷服务](kubernetes-managed-volumes.zh-CN.md)独立管理。

<a name="public-kata-profile"></a>

## 对外提供 Kata 沙箱

为 Kata 单独准备一套安装范围，在 worker 配置中设置 `"isolation": "kata"`，去掉 `podPidLimit` 和 `managedVolumes`。在 scope 的 `kataDetached` 里指定 `runtimeClass`、`guardImage`，并在 `kataDetached.agent` 中填入 `image` 和 `guestTaskLimit`。准入策略会核对类的 UID、启动检查镜像、监督进程镜像和来宾任务上限。

1. 确认原日志中已没有其他运行环境占用的分配记录。若仍有记录，worker 会拒绝切换。
2. 等私有来宾探测成功并确认探测虚拟机已回收，再检查 `kubernetes-kata` 是否可用。
3. 创建时提交 scope 中的监督进程镜像，`pids` 必须等于 `guestTaskLimit`。显式删除和到期删除都要等原虚拟机的回收回执获确认，才能报告完成。

[公开 Kata 硬件验收](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m5-kubernetes-kata-public-46579946163.json)使用 PostgreSQL 保存公开元数据和预留日志，使用 RustFS 保存结果文件。它核对了 worker 数据库会话中断后的原虚拟机、执行记录和文件内容，以及两种删除路径。若要在 Kubernetes 里直接调度原生微虚拟机，请参阅[独立的 Firecracker 节点配置](kubernetes-firecracker.zh-CN.md#public-worker)。

<a name="verify-in-kind"></a>

## 在临时集群上复现各项检查

以下每组测试只使用专门创建的资源。为 kind 显式指定专用 kubeconfig，其中只保留该测试集群的 context。先核对 API 地址和集群名，再运行标记为 `ignored` 的测试。无论成功或失败，最后都要清理本组创建的 kind 集群、网络、数据库、访问文件和临时证书。生产集群的调度、证书和资源不适合用来做这些试验。

### 1. 从预留、准入和回收开始

新建名为 `gh-m5-res-<唯一后缀>` 的临时 kind 集群。把下面两个占位值换成 kubeconfig 的实际路径与匹配的 context，在仓库根目录运行。后续各组提到的「预留测试」都指这条 Cargo 命令。

```powershell
$env:GH_KIND_FIXTURE_KUBECONFIG = '<disposable kubeconfig path>'
$env:GH_KIND_FIXTURE_CONTEXT = 'kind-gh-m5-res-<unique>'
cargo test -p goldenhoop-kubernetes real_api_preserves_original_reservation_and_collects_only_owned_uid -- --ignored --nocapture
```

基础测试只把 RuntimeClass 用作调度输入，无需真的安装 gVisor。检查调度器是否保留原始预留、过期后是否只回收原 UID。operator 还要用自己的服务账号完成启动恢复、watch 派发与到期清理，并被拒绝访问未授权资源。准入测试应拒绝篡改门控或身份，缺少策略时应停止派发。[kind 预留记录](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m5-kubernetes-reservation-kind.json) · [watch 和 RBAC](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m5-kubernetes-operator-kind.json) · [准入检查](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m5-kubernetes-admission-kind.json)

### 2. 分开检查网络策略和启动瞬间的隔离

**网络策略收敛后。** 使用支持网络策略的 CNI 和临时单节点 `gh-m5-res-*` 集群。用[已验证的 gVisor 发行包](https://gvisor.dev/docs/user_guide/install/)安装 runsc，将 `gvisor-bin` 与它放在同一目录，配置节点的 `runsc` CRI handler。在节点预载含 Python 3 的可信镜像，例如用 `tests/fixtures/network.Dockerfile` 构建的 `goldenhoop-network-fixture:test`。

在 Bash 中，将 `config` 和 `context` 设为测试配置文件和 context，`operator` 指向编译后的控制器程序，`probe_image` 填已预载的探测镜像。

```bash
python3 -B tests/kubernetes_runtime_policy_contract.py \
  --kubeconfig "$config" --context "$context" --operator "$operator" --image "$probe_image"
```

测试在 gVisor 内和另一个命名空间各启动一个可信 TCP 探针，按 Pod UID 核对 containerd 记录，比较策略生效前后的双向连接。这项结果只覆盖实际观察到的 TCP 路径。要确认工作负载第一条指令执行之前就已隔离，还要做下一项检查。

**从启动开始。** 新建 `gh-m5-res-loop-*` 集群，按前文配置 `runsc-loopback`。另配一个启用 gVisor 标记的普通 `runsc` handler，保留默认 runc，作为两项反例。让节点能够按准确的 OCI 摘要找到 guard 镜像。设置 `GH_KIND_LOOPBACK_GUARD_IMAGE` 后，更新集群对应的环境变量，运行预留测试。

把输出中 `goldenhoop-loopback-init=` 后面的 JSON 单独保存成文件，令 `guard_json` 指向它，再执行下面的命令。检查只有满足标记和回环设备要求的工作负载才通过启动检查。[启动验证记录](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m5-kubernetes-loopback-kind.json)

```bash
python3 -B tests/kubernetes_loopback_startup_contract.py \
  --kubeconfig "$config" --context "$context" --guard-json "$guard_json" \
  --runtime-class gh-reservation-gvisor --image "$probe_image"
```

### 3. 验证命令路由和节点退出

按下表逐项扩展预留测试。镜像变量都要填预载镜像的摘要引用，二进制路径指向 kind **节点内部**的实际文件。

| 想验证的行为 | 需要额外准备什么 | 成功标志 |
| --- | --- | --- |
| 解除门控、重启和到期清理 | 在 guard 变量之外，把 `GH_KIND_ACTIVATION_WORKLOAD_IMAGE` 设为用 `tests/fixtures/kubernetes-activation.Dockerfile` 构建的镜像 | operator 通过自己的服务账号放行工作负载，观察到回环通信。重启前后仍是原容器，到期后原 CRI 沙箱和容器已回收 |
| 节点本地执行 | 把 Linux 版 `goldenhoop-kube-node-exec` 安装到控制平面节点，设置 `GH_KIND_NODE_EXEC_BINARY` | 临时只读账号的越权请求被拒绝，对原 Pod 的命令返回可核对的退出码与输出 |
| 跨节点路由 | 新建 `gh-m5-route-*` 双节点集群。在此测试集群内禁止普通工作节点接收新调度，并移除控制平面节点的 `NoSchedule` 污点。两台节点按相同路径安装路由程序，另设 `GH_KIND_NODE_ROUTE_BINARY`、`GH_KIND_NODE_ROUTE_PRIMARY_IP`、`GH_KIND_NODE_ROUTE_SECONDARY_IP` | Pod 在控制平面节点运行，请求从另一节点发起。核对拒绝派发、到期前后清单以及同名替换对象。关闭原监听器后，查询应报错 |
| 控制端恢复 | 在普通预留测试中，设 `GH_KIND_CONTROL_WORKLOAD_IMAGE` 为激活测试镜像 | 删除请求发出时停止 operator，重启后核对 API 回执、实际沙箱和容器状态。确认回执可移除，旧 UID 无法操作替代对象 |

**单独验证实际退出。** 在配置了 gVisor 回环 handler 的单节点 `gh-m5-res-*` 测试集群上，设置 guard 镜像、kubeconfig 和 context，以及下列变量。

- `GH_KIND_NATIVE_EXIT_IMAGE` 指向激活测试镜像。
- `GH_KIND_NODE_ROUTE_BINARY` 设为 `/usr/local/bin/goldenhoop-kube-node-route`。
- `GH_KIND_EXIT_OPERATOR_BINARY` 设为 `/usr/local/bin/goldenhoop-kube-operator`。

在节点内安装两个程序并运行预留测试。它先记录运行中的原容器，在节点服务不可达时重启 operator，等 kubelet 删除原 CRI 记录后，再恢复经过认证的节点服务，核对保留的退出回执。

若要同时验证 agent，把镜像变量换成 `GH_KIND_SUPERVISED_AGENT_IMAGE`，指向含 Rust agent 的镜像。测试会跨多个 CRI 帧收发二进制文件，并通过不同连接读取同一条命令的状态和事件。要验证资源上限，设置 `GH_KIND_SUPERVISED_TASK_LIMIT=256`，确保 kubelet 使用 `podPidsLimit: 256`。测试核对三项限制，临时放宽本次测试 Pod 的 PID 上限，确认请求被拒绝，恢复原值后再确认可访问。

### 4. 验证分配日志和公开 API

**日志并发与重连。** 在预留测试的基础上设置 `GH_KIND_CONTROL_WORKLOAD_IMAGE` 和 `GH_KIND_POSTGRES_FIXTURE_URL`，后者指向回环地址上的临时 PostgreSQL 数据库 `goldenhoop_fixture`。为 Cargo 测试启用 `postgres`。两套独立的连接池会分别在丢失真实 API 回复和保存回收结果后重新连接。另一个测试覆盖准备前取消、并发写入以及重连后拒绝迟到请求。

```bash
cargo test -p goldenhoop-kubernetes --features postgres real_api_preserves_original_reservation_and_collects_only_owned_uid -- --ignored --nocapture
cargo test -p goldenhoop-kubernetes --features postgres real_postgres_fences_unopened_generation -- --ignored --nocapture
```

**公开 API 使用 SQLite。** 沿用 `podPidsLimit: 256` 的受监督测试，在控制平面节点的 `/usr/local/bin` 安装 Linux 版 `goldenhoopd`、operator 和节点路由程序。在节点内启动仅回环可达的临时 PostgreSQL，装好分配日志表。将数据库 URL 和测试用 API 令牌分别存入私有目录 `/run/goldenhoop-gateway-contract/` 的 `journal-url` 与 `token` 文件。

在该节点上用测试令牌启动 API。下面的环境变量只用于这次测试。

```bash
GOLDENHOOP_API_TOKEN="$(cat /run/goldenhoop-gateway-contract/token)" \
  goldenhoopd --database /run/goldenhoop-gateway-contract/public.sqlite api \
  --bind 127.0.0.1:38182
```

在运行 Rust 测试的终端，把 `GH_KIND_GATEWAY_BINARY` 设为 `/usr/local/bin/goldenhoopd`，将 `GH_KIND_GATEWAY_INSTALLATION` 设为 API 返回的安装 UUID。运行预留测试，核对 worker、operator 和节点监听服务实际处理的 Kubernetes 对象。[公开接口验证记录](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m5-kubernetes-public-gateway-kind.json)

**公开 API 使用 PostgreSQL。** 新建单节点 `gh-m5-res-pg-<唯一后缀>` 集群，沿用相同的 handler、镜像摘要和 PID 上限。让 kind 使用与集群同名、标签为 `goldenhoop.check=<集群名>` 的专用 Docker 网络，将节点端口 9000 映射到测试主机 `127.0.0.1` 上一个空闲端口。预载[控制服务测试指定的 PostgreSQL 和 RustFS 镜像](control.zh-CN.md#actual-test)。

将 `cluster` 设为测试集群名，`config` 指向它的 kubeconfig，`bin_dir` 指向已构建的 Linux 版 worker、operator 和节点路由程序所在目录。`guard_image`、`agent_image` 填本次测试的两个镜像摘要引用。

```bash
python -B tests/kubernetes_postgres_contract.py --cluster "$cluster" \
  --kubeconfig "$config" --linux-bin-dir "$bin_dir" \
  --guard-image "$guard_image" --agent-image "$agent_image"
```

测试程序会启动 API、临时 PostgreSQL 和 RustFS。数据库只在测试节点的回环地址可达，API、worker 和分配日志共用这个测试数据库。执行过程中原 worker 的数据库会话会被终止。检查接手的 worker 能否恢复原 Pod 和执行历史，最后核对保留的 S3 对象和实际运行资源都已释放。

要覆盖批量任务和预热池，将 Linux CLI 放在同一目录，并在上一条命令后加 `--cases lifecycle`。批量任务要核对并发请求、CLI 操作、派发后重启、原成员关系、工作区隔离和逐项回收。预热池要等原 worker 租约过期，重启后领取同一只预热 Pod，再检查并发领取和退出回收。各项结果还要经过[集群组合验收](development/verification.zh-CN.md#retained-acceptance-by-milestone)。

## 主容器启动前取消

预热池退役时，补充实例可能还在初始化。对于正在删除、没有原生运行绑定、GPU 和数据卷的受监督 gVisor Pod，控制器可以记录 `termination.initCancelled`。必须核实原 Pod 已到终态，kubelet 报告的是当前代，初始化未完成，运行环境已清空，守护容器失败，主容器仍在等待且没有容器 ID、镜像 ID、重启和历史运行记录。原节点还要通过已认证连接确认该 Pod UID 在容器运行时已无资源。控制器先落库再释放 Pod，不会把守护容器的退出码当成用户任务的退出码。

升级时同步更新 GoldenHoop 的 PodAllocation CRD、Operator 和控制服务。先比对生成的 CRD 与现用定义，再核对 UID 和资源版本。原有退出凭据继续有效。节点失联、状态过旧或主容器可能已运行时，保留预留记录，等待正常退出核验。不要手工移除终结器。
