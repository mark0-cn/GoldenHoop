# Install GoldenHoop with the interactive installer

[简体中文](interactive-installation.zh-CN.md) · [First steps](getting-started.md) · [Manage an installation](operations.md)

<a name="start-installer"></a>

## Start the installer online

On the **Linux server that will run sandboxes**, follow the [download instructions](download.md#installer). Check the version at the top. If your menu lacks **单机沙箱** (single host) or the option to create K3s, follow the [release instructions](download.md#installer) or [use a development build with these options](download.md#development).

Use the arrow keys and Enter or type a number. **D** shows host checks, **S** switches between online and offline sources, and **0** goes back or exits. At a text prompt, enter `:back` to return home. Completed installations open the [management menu](operations.md#manage). An interrupted cluster installation opens the recovery menu with the namespace and last step.

### Resume an interrupted installation

Choose **自动修复并继续安装** (repair and resume), review the target and ports, and confirm. The installer rechecks completed steps. For an existing cluster, select the original kubeconfig and node again. Press **S** to switch to the matching offline release.

Starting with beta.5, Ubuntu 22.04 and 24.04 both have K3s and combined dependency packs. Online installs verify and import the PostgreSQL and RustFS images from the release, skipping cached images. External storage needs neither download.

For a beta.4 failure at CRD creation with a missing `GLIBC_2.38`, use the newer installer. It verifies the original programs, managed K3s and resource ownership, backs up the old programs and records, and reuses the namespace and ports. **回滚未完成的本机程序部署** rolls back local staging before storage creation and keeps cluster resources. Once data exists, resume with the original version and use the [upgrade guide](operations.md#upgrade).

<a name="requirements"></a>

## Choose a deployment

The server requires Linux x86-64 and administrator access. With an existing service URL and token, [connect from your computer](getting-started.md#console).

| Goal | Choose | Check first |
| --- | --- | --- |
| Run commands and work with files | [单机沙箱 — single host](#single-host) | Port 18080. Docker and gVisor work without KVM. |
| Return to a running desktop later | [可休眠桌面 — resumable desktop](#desktop) | Port 17892, KVM, cgroup v2, systemd 254 or later, 3 GiB for `/opt` and 12 GiB for `/var/lib`. |
| Create or use a cluster | [Kubernetes 集群 — Kubernetes](#cluster) | Fresh hosts and a private network, or administrator access and a prepared cluster node. |
| Run separate local and cluster services | [单机和集群同时安装 — both](#both) | Each service has its own token and storage. |
| Use two runtimes with one API or install individual components | [自定义安装 — custom](#custom) | Check the component's KVM, Docker or cluster requirements. |

Before confirming, check the host, ports, directories and software changes. For Kubernetes also check the cluster, node, namespace and storage. Use **0** to go back if a target is wrong. To inspect the host separately, run `bash goldenhoop-install.sh --check`.

<a name="single-host"></a>

### Single-host sandboxes

Choose **单机沙箱**. On Ubuntu 22.04 and 24.04 with internet access the installer can add Docker Engine, Compose v2 and gVisor's `runsc`. It uses an existing Docker service where available. If it needs to register `runsc`, review the proposed Docker changes before approving the reload.

Wait for the file upload, execution, readback and cleanup checks. Then [open the console and run your first command](getting-started.md#console). To run the API and worker directly under systemd, use the [manual single-host guide](single-host-installation.md).

<a name="desktop"></a>

## Connect to the desktop

Choose **可休眠桌面**. The installer checks read and write access to `/dev/kvm` and prepares Firecracker, the desktop image and browser viewer. A systemd 249 host can run container sandboxes. For a desktop, upgrade the operating system or choose a host that meets the requirements.

Open the [desktop page](http://127.0.0.1:17892/desktop/) on the host. From another computer, follow [Connect from Windows, hibernate and resume](desktop.md#windows).

<a name="cluster"></a>

## Create a Kubernetes cluster

Choose **Kubernetes 集群**. If you have no cluster, the installer can set up K3s, a Kubernetes distribution for one or more servers.

- **One server** — choose **在这台服务器上安装 K3s 和 GoldenHoop**. Use a clean systemd host with a private IPv4 address and a default route. Review the Pod and Service networks, ports and dedicated namespace. The installer sets up its own containerd and gVisor, with persistent volumes for PostgreSQL and S3-compatible storage.
- **Several servers** — choose **用多台服务器新建 K3s** on the control node. Complete that installation, then [join each worker](#join-node). The nodes need direct private Layer 2 connectivity for `host-gw`.

A full installation runs a real gVisor sandbox and checks commands, file operations and cleanup. Keep the API address and token file location. To continue after an interruption, use the original installer version, cluster, namespace, node and storage. The installer checks the previous records before reusing the installation identity, data and token.

<a name="existing-cluster"></a>
<a name="connect-an-existing-cluster"></a>

## Set up Kubernetes

On the **Linux x86-64 node that will execute sandboxes**, select **Kubernetes 集群 → 部署到已有 Kubernetes 集群** (deploy to an existing cluster). This installs the full GoldenHoop service for gVisor.

1. Prepare `kubectl` and a trusted kubeconfig. Full setup requires static credentials and server certificate verification. Check the context to identify the cluster that will change.
2. Check this node's name, a RuntimeClass using `runsc-loopback` and the containerd CRI socket. Set a fixed kubelet Pod PID limit in advance. The cluster network plugin must enforce ingress and egress NetworkPolicy.
3. For new PostgreSQL and S3 services, choose a StorageClass that can provision persistent volumes. To use external storage, give the absolute path to a root-private JSON file containing `metadataUrlFile`, `journalUrlFile`, `s3Endpoint`, `s3Bucket`, `s3Region`, `s3AccessKeyFile` and `s3SecretKeyFile`. Verify TLS certificates for remote connections.
4. Enter a new dedicated namespace. Review the cluster and node again. Installation uses administrator access. The node service, operator, worker and storage port forwards use separate scoped credentials.

For Kata, Firecracker or individual components, [select a cluster role](#roles). The [Kubernetes administrator guide](kubernetes-installation.md) includes prerequisites and verification commands.

<a name="join-node"></a>

## Join a worker to a dedicated K3s cluster

1. **Control node** — generate a join file after setup. You can also create a credential and bind it to a target later under **管理中心 → 集群节点管理 → 在控制节点管理工作节点和加入文件** (manage workers and join files). Supply an unused node name, the target's 32 lowercase hex digits from `/etc/machine-id` and its private IPv4 address.
2. **Transfer the file securely**. The join credential lasts ten minutes and can be reused until it expires or is revoked. The file also contains a long-lived management key. Use a root-owned directory with mode `0700` and file mode `0600`. Avoid symlinks and ancestors writable by other users.
3. **New node** — run the same installer and select **Kubernetes 集群 → 将当前服务器加入已有的专用 K3s** (join this server). Have the installer prepare dependencies or provide `runsc`, K3s and offline images. For an isolated network, [select the offline bundle](#offline) first.
4. **Back on the control node**, select **确认加入并撤销凭据** (confirm and revoke the credential) under **集群节点管理**. The installer checks the node name, machine ID, private address and `Ready` state, records the Node UID and revokes the credential. After an interruption keep the join record and check revocation.

`Ready` confirms K3s membership. To run GoldenHoop work on the new node, [configure the node service and route](kubernetes-installation.md#run-the-api-and-worker-together-using-the-signed-installer) and [verify a workload there](kubernetes-installation.md#verify-the-installation).

<a name="both"></a>

## Install on a host and a cluster

Choose **单机和集群同时安装**. Select the local service first, then a new single-node or multi-node K3s deployment or an existing cluster. The two services have separate API endpoints, tokens and storage. To run two runtimes behind one local endpoint, choose **双运行时** below.

| Local service | Local address | Requirements |
| --- | --- | --- |
| 单机沙箱 — command sandboxes | `127.0.0.1:18080` | Docker, Compose, gVisor |
| 可休眠桌面 — desktop | `127.0.0.1:17892` | A [desktop-capable KVM host](#desktop) |
| 双运行时 — both runtimes | `127.0.0.1:17892` | Both sets of requirements |
| Firecracker 命令模式 — commands | `127.0.0.1:17892` | Same KVM requirements as a desktop, Docker optional |

Review both plans and confirm. The installer sets up the local service before rechecking and applying the cluster plan. If the cluster step fails, the local service may already be running. Check the management menu and records under `/var/lib/goldenhoop-installer/cluster-plans/`. Test creation, file access, commands and deletion on each endpoint using its own token and profile.

<a name="custom"></a>

## Custom installation

| Option | When to use it |
| --- | --- |
| 双运行时 — two runtimes | One local API and SQLite database serve `local-gvisor` and `local-firecracker`. Choose the runtime when creating a sandbox. |
| Firecracker 命令模式 — command mode | Run commands in a VM without a viewer. This uses the same port as the desktop, so choose one. |
| 只安装指定的集群组件 — individual role | [Install one cluster component](#roles), optionally alongside a local service. |
| 可信开发模式 — trusted development | Explicitly enable `local-runc-dev` for your own trusted code. |
| 导入或导出部署计划 — import or export | [Repeat a deployment on similar hosts](#batch). |
| Agent 工具 — agent tools | [Configure MCP, build templates or adjust desktop networking](agent-workspaces.md). |
| 管理已有安装 — manage an installation | [Check, restart, back up, upgrade or remove services](operations.md#manage). |

<a name="roles"></a>

## Choose an individual cluster role

Under **自定义安装 → 只安装指定的集群组件**, choose **只安装集群组件** (cluster only) or **同时安装本机服务** (add a local service too), then **gVisor**, **Kata** or **Firecracker**. Each installation uses one backend. gVisor and Kata require matching RuntimeClasses. Firecracker runs command sandboxes in a registered KVM node pool. For a resumable desktop, use the local desktop installation.

| Component | Prepare | What happens next |
| --- | --- | --- |
| 管理范围 — scope | Administrator kubeconfig, exact context, dedicated namespace and network plugin enforcing NetworkPolicy | Applies and verifies permissions and policies. Prepare the services next. |
| Pod Operator | PodAllocation CRD, dedicated identity and private node access for gVisor or Kata | The program and permissions are ready. Supply private configuration and start it under supervision. |
| 单个节点 — one node | gVisor or Kata runtime, or KVM, verified VM disk and placement journal for Firecracker | Configure mutual TLS and start the node service on that host. |
| API 和 worker | Required services running, systemd, PostgreSQL, S3, limited worker credentials and a root-owned `0600` config | Starts both services and checks identity, heartbeat and profile. [Run a real task](kubernetes-installation.md#verify-the-installation). |

Firecracker uses the node service directly. Run `goldenhoop-kube-firecracker-node` on every eligible host. The worker connects over mutual TLS. See [node pool setup](kubernetes-installation.md#firecracker-kvm-node-pool) and [service configuration](kubernetes-installation.md#run-the-api-and-worker-together-using-the-signed-installer).

<a name="offline"></a>

## Install a specific version or work offline

On a connected machine, follow the [offline download checklist](download.md#offline) for an installer and `goldenhoop-offline-linux-amd64-<version>.tar.gz` from one release. Put dependency packages for the target Ubuntu release in the same directory. Select Docker dependencies for single-host sandboxes, K3s for full cluster setup, or the combined package when deploying both a cluster and a local Docker service.

Start the installer on the target server, press **S** and enter the absolute path of the offline archive. After the version and manifest match, choose your deployment. The installer checks individual files before use and uses a local package source. Offline K3s still needs a private address and default route. Press **S** again to return to online downloads.

To prepare custom dependencies, run `sudo python3 scripts/prepare_installer_offline.py --help` from matching sources on a connected Ubuntu host. Use the target's dpkg status and [signed Ubuntu snapshots](https://snapshot.ubuntu.com/). Verify the produced SHA-256 independently and pass `--offline-deps "$dependencies" "$sha256"` to the installer. The K3s pack includes pinned executables, system images and the PostgreSQL and S3 images.

<a name="batch"></a>

## Repeat an installation on similar hosts

Choose **自定义安装 → 导入或导出部署计划 → 生成可复用配置** (export a plan). Select local components and optionally a separate K3s installation. The plan records only the version, components and namespace. Copy it to the target with root ownership and mode `0600` under root-controlled directories.

Choose **按配置安装** (install from plan), review and confirm. For unattended deployment, review the plan before running `sudo bash goldenhoop-install.sh --apply-plan /root/goldenhoop.json`. Each host repeats port, dependency and ownership checks. For an existing cluster, review its identity on the target node.

For an existing managed Docker service, choose **导出或核对受管 Docker 的现有配置** under the deployment plan menu. From the management menu, use **添加或移除组件 → 添加安装 → 自定义安装**. The configuration records the version, runtime, Compose digest and image identity. Use a root-owned directory with mode `0700` and file with mode `0600`. Reapplication checks the local installation record and Compose file, reusing the original credentials and volumes. To restore data, use a [backup](operations.md#backup).

<a name="back-up-or-upgrade-a-managed-docker-installation"></a>
<a name="restart-an-existing-installation"></a>

## Already installed?

Open the [management menu](operations.md#manage) for connection details, logs and restart options. Before upgrading, review [backup and recovery](operations.md#backup) and [upgrade and rollback](operations.md#upgrade).
