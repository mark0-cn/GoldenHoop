# Install GoldenHoop with the interactive installer

[简体中文](interactive-installation.zh-CN.md) · [First steps](getting-started.md) · [Manage an installation](operations.md)

<a name="start-installer"></a>

## Start the installer online

On the **Linux server that will run sandboxes**, follow the [download instructions](download.md#installer). Check the version at the top. If your menu lacks **1 Single-host sandbox** or the option to create K3s, follow the [release instructions](download.md#installer) or [use a development build with these options](download.md#development).

Use the arrow keys and Enter or type a number. **D** shows host checks, **S** switches between online and offline sources, and **0** goes back or exits. At a text prompt, enter `:back` to return home. Completed installations open the [management menu](operations.md#manage). An interrupted cluster installation opens the recovery menu with the namespace and last step.

<a name="downloads"></a>

### Language and download sources

If the opening menu shows **L** and **N**, press **L** to select English or Simplified Chinese. The installer uses the system locale. For scripts, put `--lang en` or `--lang zh-CN` before the other options. For unrecognized locales, interactive sessions default to English and redirected input defaults to Chinese. Piped input keeps the legacy numeric menu. Both the shell script and the Linux executable support these options. For beta.5, use the menu numbers in this guide. <!-- historical-release -->

Press **N** to add an HTTPS mirror, test the sources or switch back to official sources. Press **S** to choose a local offline bundle. Changing language keeps your source selection. A failed download can be retried after switching networks or mirrors.

For an internal mirror, copy the original files under `https://mirror.example.org/goldenhoop/v<version>/`. Enter the base URL without the version directory. Keep the release filenames and include `k3s`, `k3s-airgap-images-amd64.tar.zst` and `gvisor.tar.bz2` there for upstream dependencies. To use more than one mirror, repeat **N → 1** or run the following command with your own addresses.

```bash
sudo bash goldenhoop-install.sh --lang en \
  --mirror https://mirror.example.org/goldenhoop \
  --mirror https://backup.example.org/goldenhoop
```

Each file is verified against the installer digest. The installer first checks `/var/cache/goldenhoop/<version>/` when run as root. It tests the actual file at each source, tries the fastest first and switches on failure. Range-enabled sources support resume and up to four parallel transfers for large files. Other sources restart with one connection. A stalled connection triggers a retry after 45 seconds. A slow download that keeps receiving data can continue beyond 15 minutes.

### Resume an interrupted installation

Choose **1 Repair and resume**, review the target and ports, and confirm. The installer rechecks completed steps. For an existing cluster, select the original kubeconfig and node again. Press **S** to switch to the matching offline release.

Starting with beta.5, Ubuntu 22.04 and 24.04 both have K3s and combined dependency packs. Online installs verify and import the PostgreSQL and RustFS images from the release, skipping cached images. External storage needs neither download.

For a beta.4 failure at CRD creation with a missing `GLIBC_2.38`, use the newer installer. It verifies the original programs, managed K3s and resource ownership, backs up the old programs and records, and reuses the namespace and ports. Before creating storage, you can choose **4 Roll back local staging** to restore the original programs and keep cluster resources. Once data exists, resume with the original version and use the [upgrade guide](operations.md#upgrade).

<a name="requirements"></a>

## Choose a deployment

The server requires Linux x86-64 and administrator access. With an existing service URL and token, [connect from your computer](getting-started.md#console).

| Goal | Choose | Check first |
| --- | --- | --- |
| Run commands and work with files | [1 Single-host sandbox](#single-host) | Port 18080. Docker and gVisor work without KVM. |
| Return to a running desktop later | [2 Resumable desktop](#desktop) | Port 17892, KVM, cgroup v2, systemd 254 or later, 3 GiB for `/opt` and 12 GiB for `/var/lib`. |
| Create or use a cluster | [3 Kubernetes cluster](#cluster) | Fresh hosts and a private network, or administrator access and a prepared cluster node. |
| Run separate local and cluster services | [4 Single host and cluster](#both) | Each service has its own token and storage. |
| Use two runtimes with one API or install individual components | [5 Custom installation](#custom) | Check the component's KVM, Docker or cluster requirements. |

Before confirming, check the host, ports, directories and software changes. For Kubernetes also check the cluster, node, namespace and storage. Use **0** to go back if a target is wrong. To inspect the host separately, run `bash goldenhoop-install.sh --check`.

<a name="single-host"></a>

### Single-host sandboxes

Choose **1 Single-host sandbox**. On Ubuntu 22.04 and 24.04 with internet access the installer can add Docker Engine, Compose v2 and gVisor's `runsc`. It uses an existing Docker service where available. If it needs to register `runsc`, review the proposed Docker changes before approving the reload.

Wait for the file upload, execution, readback and cleanup checks. Then [open the console and run your first command](getting-started.md#console). To run the API and worker directly under systemd, use the [manual single-host guide](single-host-installation.md).

<a name="lan-access"></a>

## Open the console from your private network

Choose **LAN HTTPS** at the end of installation or press **H** in the wizard for an existing installation. If your released wizard predates this option, use the [SSH tunnel](getting-started.md#console).

1. Select the services to manage. Multiple installations can share an entry point and a dedicated administrator token. Existing tokens remain scoped to their individual endpoints.
2. Pick the server's private IPv4 address and the allowed clients. Choose the current SSH client for access from one computer. Check the range before allowing a subnet.
3. Supply a certificate for the IP or create a self-signed server certificate restricted to that IP. Confirm the address and port. The wizard leaves firewall settings unchanged.
4. For a self-signed certificate, retrieve `/opt/goldenhoop-access/server.cer` over a trusted SSH connection. On Windows, compare `Get-FileHash .\server.cer -Algorithm SHA256` with the server fingerprint. Follow your organization's policy to trust only that certificate for the current user. Keep private keys on the server.
5. Open the HTTPS URL printed by the wizard. Administrators can read the unified token in a private server terminal using `sudo cat /opt/goldenhoop-access/admin-token`. Sign in once across services. Reloading the browser clears this login.

When adding services, explicitly keeping the token gives every holder administrative access to those services too. Removing or replacing installations requires a new token.

### Schedule both sandboxes and desktops with Kubernetes

On a fresh host, open the cluster menu and choose **Use Kubernetes to schedule sandboxes and resumable desktops**. This creates a dedicated K3s installation. It requires Linux x86-64, KVM, cgroup v2 and systemd 254 or later. For an existing cluster, see the [installation guide](kubernetes-installation.md).

- Choose the base shell and desktop or add a trusted archive. The archive directory must contain administrator-verified, root-private `environments.json` and `environments.tar` files. See [supervised images](agent-workspaces.md#scheduled-images).
- Choose unified HTTPS login. Users select an environment. The cluster schedules development workloads as supervised gVisor Pods using approved image digests.
- Every desktop boot or resume needs a fresh reservation Pod. The worker checks the scheduler assignment, running holder, Node UID and local boot identity before starting Firecracker. Hibernation releases the reservation. A scheduling failure stops the launch. Resuming requires access to the original snapshot on the designated node.
- The overview combines allocation counts. Use **Manage quota** to set the separate command and desktop limits. Both are also subject to actual node capacity.

### Single-host Docker environments

When connecting a managed single-host Docker sandbox, choose to prepare all eight environments. The initial build downloads dependencies and may use several GiB of storage. Existing tags are preserved. The unified entry records immutable IDs of owner-labelled Linux amd64 catalog images. Unavailable environments are listed separately. After building or importing images, update the selected services under **H** to refresh that inventory.

Users can open **Images and templates → Developer environments** and start a sandbox with a terminal in one click. Defaults are capped at one CPU, 1 GiB and 20 minutes, subject to the runtime limits. Choose **Details** to customize resources. Developer environments run on local gVisor. Kubernetes and cloud desktops keep their own images. The VS Code environment includes `code-server` and the browser image includes Chromium and Playwright.

<a name="desktop"></a>

## Connect to the desktop

Choose **2 Resumable desktop**. The installer checks read and write access to `/dev/kvm` and prepares Firecracker, the desktop image and browser viewer. A systemd 249 host can run container sandboxes. For a desktop, upgrade the operating system or choose a host that meets the requirements.

Open the [desktop page](http://127.0.0.1:17892/desktop/) on the host. From another computer, follow [Connect from Windows, hibernate and resume](desktop.md#windows).

<a name="cluster"></a>

## Create a Kubernetes cluster

Choose **3 Kubernetes cluster**. If you have no cluster, the installer can set up K3s, a Kubernetes distribution for one or more servers.

- **One server** — choose **1 Install K3s and GoldenHoop on this server**. Use a clean systemd host with a private IPv4 address and a default route. Review the Pod and Service networks, ports and dedicated namespace. The installer sets up its own containerd and gVisor, with persistent volumes for PostgreSQL and S3-compatible storage.
- **Several servers** — choose **2 Set up K3s on multiple servers** on the control node. Complete that installation, then [join each worker](#join-node). The nodes need direct private Layer 2 connectivity for `host-gw`.

A full installation runs a real gVisor sandbox and checks commands, file operations and cleanup. Keep the API address and token file location. After an interruption, resume on the original cluster with the same namespace, node and storage. Use the same installer version unless the recovery menu explicitly supports migration. The installer checks the previous records before reusing the installation identity, data and token.

<a name="existing-cluster"></a>
<a name="connect-an-existing-cluster"></a>

## Set up Kubernetes

On the **Linux x86-64 node that will execute sandboxes**, select **3 Kubernetes cluster → 3 Use an existing Kubernetes cluster**. This installs the full GoldenHoop service for gVisor.

1. Prepare `kubectl` and a trusted kubeconfig. Full setup requires static credentials and server certificate verification. Check the context to identify the cluster that will change.
2. Check this node's name, a RuntimeClass using `runsc-loopback` and the containerd CRI socket. Set a fixed kubelet Pod PID limit in advance. The cluster network plugin must enforce ingress and egress NetworkPolicy.
3. For new PostgreSQL and S3 services, choose a StorageClass that can provision persistent volumes. To use external storage, give the absolute path to a root-private JSON file containing `metadataUrlFile`, `journalUrlFile`, `s3Endpoint`, `s3Bucket`, `s3Region`, `s3AccessKeyFile` and `s3SecretKeyFile`. Verify TLS certificates for remote connections.
4. Enter a new dedicated namespace. Review the cluster and node again. Installation uses administrator access. The node service, operator, worker and storage port forwards use separate scoped credentials.

For Kata, Firecracker or individual components, [select a cluster role](#roles). The [Kubernetes administrator guide](kubernetes-installation.md) includes prerequisites and verification commands.

<a name="join-node"></a>

## Join a worker to a dedicated K3s cluster

1. **Control node** — generate a join file after setup. You can also create a credential and bind it to a target later under **Management → 5 Cluster nodes → 1 Manage workers and join files on the control node**. Supply an unused node name, the target's 32 lowercase hex digits from `/etc/machine-id` and its private IPv4 address.
2. **Transfer the file securely**. The join credential lasts ten minutes and can be reused until it expires or is revoked. The file also contains a long-lived management key. Use a root-owned directory with mode `0700` and file mode `0600`. Avoid symlinks and ancestors writable by other users.
3. **New node** — run the same installer and select **3 Kubernetes cluster → 4 Join this server to a managed K3s cluster**. Have the installer prepare dependencies or provide `runsc`, K3s and offline images. For an isolated network, [select the offline bundle](#offline) first.
4. **Back on the control node**, select **6 Confirm join and revoke credentials** under **5 Cluster nodes**. The installer checks the node name, machine ID, private address and `Ready` state, records the Node UID and revokes the credential. After an interruption keep the join record and check revocation.

`Ready` confirms K3s membership. To run GoldenHoop work on the new node, [configure the node service and route](kubernetes-installation.md#run-the-api-and-worker-together-using-the-signed-installer) and [verify a workload there](kubernetes-installation.md#verify-the-installation).

<a name="both"></a>

## Install on a host and a cluster

Choose **4 Single host and cluster**. Select the local service first, then a new single-node or multi-node K3s deployment or an existing cluster. The two services have separate API endpoints, tokens and storage. To run two runtimes behind one local endpoint, choose **Dual runtime** below.

| Local service | Local address | Requirements |
| --- | --- | --- |
| 1 Single-host sandbox | `127.0.0.1:18080` | Docker, Compose, gVisor |
| 2 Resumable desktop | `127.0.0.1:17892` | A [desktop-capable KVM host](#desktop) |
| 3 Dual runtime | `127.0.0.1:17892` | Both sets of requirements |
| 4 Firecracker command mode | `127.0.0.1:17892` | Same KVM requirements as a desktop, Docker optional |

Review both plans and confirm. The installer sets up the local service before rechecking and applying the cluster plan. If the cluster step fails, the local service may already be running. Check the management menu and records under `/var/lib/goldenhoop-installer/cluster-plans/`. Test creation, file access, commands and deletion on each endpoint using its own token and profile.

<a name="custom"></a>

## Custom installation

| Option | When to use it |
| --- | --- |
| 1 Dual runtime | One local API and SQLite database serve `local-gvisor` and `local-firecracker`. Choose the runtime when creating a sandbox. |
| 2 Firecracker command mode | Run commands in a VM without a viewer. This uses the same port as the desktop, so choose one. |
| 3 Selected cluster components | [Install one cluster component](#roles), optionally alongside a local service. |
| 4 Trusted development mode | Explicitly enable `local-runc-dev` for your own trusted code. |
| 5 Import or export a deployment plan | [Repeat a deployment on similar hosts](#batch). |
| 6 Agent tools | [Configure MCP, build templates or adjust desktop networking](agent-workspaces.md). |
| 7 Manage an existing installation | [Check, restart, back up, upgrade or remove services](operations.md#manage). |

<a name="roles"></a>

## Choose an individual cluster role

Under **5 Custom installation → 3 Selected cluster components**, choose **1 Cluster components only** or **2 Also install a local service**, then **gVisor**, **Kata** or **Firecracker**. Each installation uses one backend. gVisor and Kata require matching RuntimeClasses. Firecracker runs command sandboxes in a registered KVM node pool. For a resumable desktop, use the local desktop installation.

| Component | Prepare | What happens next |
| --- | --- | --- |
| Management scope | Administrator kubeconfig, exact context, dedicated namespace and network plugin enforcing NetworkPolicy | Applies and verifies permissions and policies. Prepare the services next. |
| Pod Operator | PodAllocation CRD, dedicated identity and private node access for gVisor or Kata | The program and permissions are ready. Supply private configuration and start it under supervision. |
| One node | gVisor or Kata runtime, or KVM, verified VM disk and placement journal for Firecracker | Configure mutual TLS and start the node service on that host. |
| API and worker | Required services running, systemd, PostgreSQL, S3, limited worker credentials and a root-owned `0600` config | Starts both services and checks identity, heartbeat and profile. [Run a real task](kubernetes-installation.md#verify-the-installation). |

Firecracker uses the node service directly. Run `goldenhoop-kube-firecracker-node` on every eligible host. The worker connects over mutual TLS. See [node pool setup](kubernetes-installation.md#firecracker-kvm-node-pool) and [service configuration](kubernetes-installation.md#run-the-api-and-worker-together-using-the-signed-installer).

<a name="offline"></a>

## Install a specific version or work offline

On a connected machine, follow the [offline download checklist](download.md#offline) for an installer and `goldenhoop-offline-linux-amd64-<version>.tar.gz` from one release. Put dependency packages for the target Ubuntu release in the same directory. Select Docker dependencies for single-host sandboxes, K3s for full cluster setup, or the combined package when deploying both a cluster and a local Docker service.

Start the installer on the target server, press **S** and enter the absolute path of the offline archive. After the version and manifest match, choose your deployment. The installer checks individual files before use and uses a local package source. Offline K3s still needs a private address and default route. Press **S** again to return to online downloads.

To prepare custom dependencies, run `sudo python3 scripts/prepare_installer_offline.py --help` from matching sources on a connected Ubuntu host. Use the target's dpkg status and [signed Ubuntu snapshots](https://snapshot.ubuntu.com/). Verify the produced SHA-256 independently and pass `--offline-deps "$dependencies" "$sha256"` to the installer. The K3s pack includes pinned executables, system images and the PostgreSQL and S3 images.

Dependency preparation uses the requested signed snapshot by default. The CI builder explicitly passes `--allow-signed-archive` to recover from transient repository failures. It starts with clean APT lists, uses Ubuntu's archive signing keyring, and records the three verified InRelease digests in a format 2 manifest. Use a matching installer for these bundles. Signature, certificate and integrity failures stop preparation. For an exact historical rebuild omit the fallback option.

<a name="batch"></a>

## Repeat an installation on similar hosts

Choose **5 Custom installation → 5 Import or export a deployment plan → 1 Generate a reusable configuration**. Select local components and optionally a separate K3s installation. The plan records only the version, components and namespace. Copy it to the target with root ownership and mode `0600` under root-controlled directories.

Choose **2 Install from configuration**, review and confirm. For unattended deployment, review the plan before running `sudo bash goldenhoop-install.sh --apply-plan /root/goldenhoop.json`. Each host repeats port, dependency and ownership checks. For an existing cluster, review its identity on the target node.

For an existing managed Docker service, choose **3 Export or check a managed Docker configuration** under the deployment plan menu. From the management menu, use **9 Add or remove components → 1 Add installation → 5 Custom installation**. The configuration records the version, runtime, Compose digest and image identity. Use a root-owned directory with mode `0700` and file with mode `0600`. Reapplication checks the local installation record and Compose file, reusing the original credentials and volumes. To restore data, use a [backup](operations.md#backup).

<a name="back-up-or-upgrade-a-managed-docker-installation"></a>
<a name="restart-an-existing-installation"></a>

## Already installed?

Open the [management menu](operations.md#manage) for connection details, logs and restart options. Before upgrading, review [backup and recovery](operations.md#backup) and [upgrade and rollback](operations.md#upgrade).
