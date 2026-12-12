# Install GoldenHoop with the interactive installer

[简体中文](interactive-installation.zh-CN.md)

Releases with the single-file Rust wizard also accept `sudo ./goldenhoop-install-linux-amd64` after verifying its entry in the same release's `SHA256SUMS` and running `chmod +x goldenhoop-install-linux-amd64`. It embeds the matching installer and uses the same host tools and menu as the shell entry. Choose **13** for installation quotas or **14** for [backup and recovery](operations.md).

If your installer offers **12 · Agent tools**, open it for MCP setup, image builds, offline import and desktop network grants. See [Agent workspaces](agent-workspaces.md).

Run the installer on a Linux x86-64 host. If you already have a service URL and token, you can connect from Windows or another client. See the [client guide](clients.md).

<a name="start-installer"></a>

## Start the installer online

On the connected installation host, run this in an empty directory in Bash. It picks the newest version in the GitHub release feed, including prereleases, checks the script against that release's `SHA256SUMS`, and opens the installer menu.

```bash
releases=https://github.com/mark0-cn/GoldenHoop/releases
tag=$(curl -fsSL --retry 3 --proto '=https' "$releases.atom" |
  sed -nE 's@.*href="https://github\.com/mark0-cn/GoldenHoop/releases/tag/(v[0-9][a-z0-9.-]*)".*@\1@p' |
  sed -n '1p') &&
test -n "$tag" &&
curl -fsSL --retry 3 --proto '=https' "$releases/download/$tag/goldenhoop-install.sh" -o goldenhoop-install.sh &&
curl -fsSL --retry 3 --proto '=https' "$releases/download/$tag/SHA256SUMS" |
  awk '$2 == "goldenhoop-install.sh"' | sha256sum -c - &&
sudo bash goldenhoop-install.sh
```

Run `bash goldenhoop-install.sh --check` with the downloaded script to inspect the host. To install, choose a deployment, review the target, ports and paths, then enter `1` to approve the plan.

## Install a specific version or work offline

Download `goldenhoop-install.sh` and `SHA256SUMS` for the chosen version from [GitHub Releases](https://github.com/mark0-cn/GoldenHoop/releases). For offline deployment, also get `goldenhoop-offline-linux-amd64-<version>.tar.gz` from the same release. Verify the downloaded files against `SHA256SUMS` and run `sudo bash goldenhoop-install.sh` on the target host. When installing offline, choose `4` and enter the archive path, then choose a deployment from the main menu. Prepare the OS, runtimes, cluster and databases for the deployment you select.

For releases that predate the installer, use [Docker Compose or the native host package](quickstart.md#docker-compose).

For releases with Ubuntu amd64 dependency packs, place the applicable pack beside the GoldenHoop offline release archive. Choose `4` first, then select a deployment. The installer chooses a pack by Ubuntu version and mode and verifies its digest against the release's installer. Use the Docker pack for menu `2`, the K3s pack for menu `6`, or the combined pack for menu `7` with local Docker. K3s still needs a private IP and a default route within the isolated network.

To prepare a custom pack, run `sudo python3 scripts/prepare_installer_offline.py --help` from the matching source revision on a connected Ubuntu machine. Use the intended base image's dpkg status and a signed [Ubuntu archive snapshot](https://snapshot.ubuntu.com/). Check the output digest independently, then pass the pack and digest with `--offline-deps "$dependencies" "$sha256"`. The K3s pack includes the pinned binary, K3s system images and PostgreSQL/S3 images. The installer reads packages through a private file source for that run.

## Choose a deployment

| Task | Menu | Requirements and result |
| --- | --- | --- |
| Hibernate a desktop and resume the same programs | `1` | Native Firecracker, KVM, systemd 254+ and cgroup v2. The API listens on 127.0.0.1:17892. |
| Run isolated commands with Docker | `2` | On Ubuntu 22.04 and 24.04 the online installer can prepare Docker Engine, Compose v2 and runsc. Review the plan for your host. The API listens on 127.0.0.1:18080. |
| [Set up Kubernetes or join an existing cluster](#connect-an-existing-cluster) | `6` | Choose single-node K3s, a multi-node control node, a full gVisor installation on a prepared cluster, a single role, or dedicated node management. |
| [Run a local service alongside a cluster](#install-on-a-host-and-a-cluster) | `7` | Choose the local service, then the cluster deployment. Each installation has its own endpoint, credentials and storage. |
| Use both runtimes on one host | `3 → 2` | One API, worker and SQLite database. Choose a profile per sandbox. Only the native Firecracker desktop can hibernate. |
| Run native Firecracker commands without serving a desktop | `3 → 6` | Requires KVM and uses the desktop installation's port. Choose one of the two modes. |
| Run trusted local development code | `3 → 7` | Explicitly enables local-runc-dev for code you trust. |

If your release’s main menu ends at `5`, look under **Advanced** (`3`): choose `3 → 3` for a cluster or `3 → 5` for local and cluster together. These paths still work in installers with main-menu choices `6` and `7`.

On a prepared Docker host, the installer uses the existing Docker service. If it needs to register runsc on an existing systemd service, the plan lists the Docker configuration change. It reloads the daemon and verifies a sandbox using runsc. On hosts with systemd 249, choose Docker/gVisor for command sandboxes. Native Firecracker requires systemd 254 or later.

## Back up or upgrade a managed Docker installation

Choose `8 → 8` on the Linux Docker host. Suspend submissions, drain sandboxes and retire pools. Keep all writers stopped during maintenance. The wizard requires access to the dedicated local Docker volume mountpoints.

1. Choose `1` to stop the managed services and save configuration, credentials, SQLite and artifacts. Keep the backup ID and protect `/var/lib/goldenhoop-installer/docker-backups` as a private credential directory. Use `2` to verify a backup.
2. In the target release's wizard, choose `3` to restore a backup into new volumes, or `4` to back up the current instance and stage an upgrade. The verified server image prepares a database copy without network access.
3. Before admitting writes, choose `6` to discard an unused candidate and restart the original installation with its own wizard via `8 → 1 → 2`. Choose `5` to verify the stored identities, atomically exchange the configurations and start the selected candidate. Verify the original installation ID, retained artifact, new workload and cleanup. The previous volumes and configuration remain available.

To rehearse rollback, choose `7` to switch configurations while both installations remain offline. Inspect the active receipt and volume mapping. Choose `8` with the same candidate ID to switch back atomically, then use the original wizard's `8 → 1 → 2` to restart. Rollback requires both volume sets to be unmounted and their data to match the recorded digests. Starting a service can already introduce writes.

## Restart an existing installation

For repeat installations, use `3 → 8 → 1` to save a versioned deployment
plan with the local components, optional K3s instance and namespace. Import
and confirm it with `3 → 8 → 2`. For unattended execution, review the file
and run `sudo bash goldenhoop-install.sh --apply-plan /root/goldenhoop.json`.
The file must be root-owned with mode 0600. Each target repeats the normal
preflight and ownership checks. Existing clusters require a local context review.

After hibernating your desktops, see [planned restart, handoff and S3 recovery](firecracker-installation.md#plan-a-dedicated-desktop-restart-or-handoff).

In an installer with main-menu choice `8`, choose `8 → 4` to discover local Docker, Firecracker and K3s installation records and inspect the local K3s systemd state without changing them. A record or an active service does not prove health; remote clusters are outside this local check. The existing `3 → 4 → 4` path offers the same discovery.

In a matching installer with plan management, `8 → 5` exports, checks or reapplies the existing Docker configuration. The plan contains only the version, runtime profile, Compose digest and workload image identity, never the token. Its parent directory must be root-owned with mode 0700 and the file root-owned with mode 0600. An imported plan must match the local receipt and actual Compose file; reapplication retains the local credentials and volumes. A plan is not a backup and cannot create a new installation or restore data.

In an installer offering offline SQLite preparation, `8 → 6` invokes the candidate's offline preparer. First drain and stop every writer as described in the [offline upgrade guide](single-host-upgrade.md), independently verify the candidate `goldenhoopd` and its SHA-256, and supply the original installation ID, schema, database path and a new private output directory. This produces a backup and migrated copy; it does not stop or start services, switch versions, restore data, or back up artifacts and volumes. Do not overwrite the database from the backup after accepting new writes.

In an installer with dedicated K3s management, `8 → 7` lists nodes read-only and creates an agent bootstrap credential that expires after 10 minutes. It can be reused until expiration or revocation. Choose `5` to bind a node name that is not already registered, the target's `/etc/machine-id` and private IPv4 address. Transfer the resulting root:0600 join file over a protected offline channel. The two nodes need direct private Layer 2 connectivity for host-gw.

On the target, choose `11` to prepare dependencies automatically: select `4` and supply the matching K3s dependency pack offline, or let the installer download fixed-digest K3s, images and runsc online. Choice `9` remains available for manually prepared assets. Place the join file in a root:0700 directory whose path has no symlinks or ancestors writable by other users. The installer verifies host identity, asset digests and host preconditions, starts a dedicated agent and checks local CRI. On the control node choose `6 → 5 → 6` (or `8 → 7 → 6`) to verify node name, machine ID, private address and Ready, record the Node UID and revoke the credential. The join file includes a long-lived management key and must remain root-private. Retain interrupted or unconfirmed records for administrator investigation. Node listing alone does not establish management ownership. A K3s agent is not automatically enrolled as a GoldenHoop sandbox route; validate that separately on the target. Validate this flow on two actual nodes in the intended deployment environment.

For a non-control-plane agent confirmed by this installer, control-node choices `8 → 7 → 7/8/9` cordon, drain and resume scheduling. Drain uses Kubernetes Eviction and respects PDBs; standalone Pods, temporary local volumes and unsupported volume types block eviction. DaemonSet and mirror Pods are not automatically evicted. Before retirement an administrator must safely remove all remaining Pods. Control-node choice `8 → 7 → 10` creates a short-lived authenticated request; transfer it securely to the target and choose `10` there. Only after local CRI has no sandboxes or containers and the service identity matches does the target fence automatic starts, stop the agent and write a private receipt. Transfer the receipt back and use `8 → 7 → 11` to validate it and delete the Node object with its recorded UID as a precondition. The target data directory is retained. Investigate interrupted, mismatched or unconfirmed states rather than assuming completion.

Use the installer from the **same release** and choose `3 → 4`. For a managed Docker installation, choose Docker, then **diagnose and restart**: Compose starts the services using the existing credentials and named volumes. For an installed Firecracker desktop that has not been retired, run `sudo /usr/local/bin/goldenhoop-desktop doctor`; if its services have stopped, run `sudo /usr/local/bin/goldenhoop-desktop repair`. These steps restart services; they do not roll back a database or resume a hibernated workspace.

For a version change, keep the original instance and consult the [offline SQLite upgrade guide](single-host-upgrade.md). It explains how to stop writes and verify a migration on a copy of the metadata database. Keep the original credentials, artifact files and data volumes separately. The guide does not switch Compose versions or restore desktop disks.

## Connect to the desktop

Open `http://127.0.0.1:17892/desktop/` on the server. For Edge on a Windows client, forward the loopback port over SSH:

```bash
ssh -N -L 127.0.0.1:17892:127.0.0.1:17892 user@linux-host
```

Leave SSH running and open the same URL in Edge. Enter the token from the server's root-only `/etc/goldenhoop-desktop/token` in the page. Keep the token out of URLs, screenshots and guest commands. Save the **workspace ID** returned on creation. Wait for `hibernated` before disconnecting; on your next visit, enter the same ID, resume it, wait for `active`, and request a fresh viewer link. The sandbox ID and generation change on restore.

With the matching SDK version, call `client.create_workspace_desktop(key)` in Python or `client.create_workspace_desktop(key).await` in Rust. Generate and save one unique key for each new workspace; reuse that key if the connection drops during creation. Read the state using the returned `workspace_id`, and pass its current generation to `hibernate_workspace` or `resume_workspace`. Poll the state after submission. A timeout leaves the workspace intact.

## Install on a host and a cluster

Choose `7` from the main menu to keep a local installation and a separate cluster installation. The next number selects **only the local service**:

| Local choice | What starts on this host | Requirements |
| --- | --- | --- |
| `1` Docker/gVisor | A command sandbox API at `127.0.0.1:18080` | Docker Engine, Compose v2, registered `runsc` |
| `2` Firecracker desktop | A desktop and command API at `127.0.0.1:17892`; desktop workspaces can hibernate | Read/write `/dev/kvm`, systemd 254+, cgroup v2 |
| `3` Both runtimes | One local API at `127.0.0.1:17892` for Docker/gVisor and native Firecracker | Both sets of prerequisites above |
| `4` Firecracker commands | The native API at `127.0.0.1:17892`, without a desktop viewer | Same KVM host as choice 2; Docker is not required for this local service |

For example, with the K3s submenu, choose `7 → 4 → 3 → 2` for local Firecracker commands and the advanced Kata installation. In v0.1.0-beta.3, omit the `3` because that installer opens the backend menu directly. If you only want the local command service, choose `3 → 6`.

<a name="connect-an-existing-cluster"></a>

## Set up Kubernetes

If menu `6` offers a K3s submenu, choose `1` to create a dedicated single-node K3s cluster with gVisor, `2` to install gVisor into an existing cluster, or `3` to install an individual role. Installers with multi-node support also offer `4` to create a dedicated control node and prepare the first agent join file, and `5` to manage registered dedicated nodes. Full installation requires a systemd host and reachability to the private cluster and storage. In an offline environment, supply the matching system dependency pack. The individual role path can use a prepared offline cluster. In v0.1.0-beta.3, menu `6` opens the individual role path directly.

For a new K3s host, free the private listener ports shown in the plan and check that the pod and service networks do not overlap the host's routes. The installer sets up a dedicated K3s service, a private containerd, PostgreSQL and S3 with persistent volumes, and a loopback GoldenHoop API. The plan lists the system package changes, paths, and ports before you approve it.

For an existing cluster, run the installer on the target Linux amd64 node. Prepare a working `runsc-loopback` handler and RuntimeClass on that node, a fixed kubelet Pod PID limit, and a CNI that enforces NetworkPolicy. Select the kubeconfig and context, then a new dedicated namespace. Choose a StorageClass for a private PostgreSQL and S3 installation, or supply a root-only JSON file with `metadataUrlFile`, `journalUrlFile`, `s3Endpoint`, `s3Bucket`, `s3Region`, `s3AccessKeyFile`, and `s3SecretKeyFile` for dedicated external storage. Use verified TLS for external endpoints. The administrator kubeconfig is used during installation. The long-running node, operator, worker, and storage port forwards use separate scoped credentials.

After installation, use the printed API URL and token-file path. The full path runs a sandbox to verify gVisor, file operations, a command, and collection. To resume an interrupted installation, use the same installer release, cluster, namespace, node, and storage. The installer checks ownership and reuses the original installation identity and data.

## Choose an individual cluster role

On the individual role path the backend numbers are **1 gVisor, 2 Kata, 3 Firecracker**. Pick one per cluster installation. gVisor and Kata require prepared nodes and the corresponding RuntimeClass. Firecracker uses a registered KVM node pool for command sandboxes. The hibernating desktop uses native Firecracker on a local host.

Next choose **what to install**. The role numbers stay the same for every backend; Firecracker has no role 2.

| Role | When to choose it | What the installer does |
| --- | --- | --- |
| `1` Scope | First, with a trusted kubeconfig, the exact context and a dedicated namespace with working NetworkPolicy | Applies and reads back the selected permissions and policies. No API or node service starts. |
| `2` Pod operator | gVisor or Kata only; prepare the PodAllocation CRD, scoped operator identity and private node routes | Stages the operator and its permissions. Supply its private config and run it under supervision. |
| `3` One node | Choose the exact prepared Linux amd64 node. gVisor/Kata need their runtime and node route; Firecracker needs KVM, the fixed guest disk and the node placement journal | Stages the backend-specific node executable and reader identity. Start it on that node with its private mTLS configuration. |
| `4` API and worker | After the complete scope and node services are in place; also run the operator for gVisor/Kata. The systemd host needs access to the prepared PostgreSQL databases and S3 bucket, scoped worker credentials and a root-owned `0600` service configuration | Starts the pair and checks the API identity, worker heartbeat and selected profile. It does not submit a user task. |

For a Firecracker pool, the node executable is `goldenhoop-kube-firecracker-node`. Run it on **each node on which this installation may place a VM**. The worker connects over private mTLS to the registered node; the node service starts and collects the VM. See [Firecracker node setup](kubernetes-installation.md#firecracker-kvm-node-pool) and the [API and worker configuration](kubernetes-installation.md#run-the-api-and-worker-together-using-the-signed-installer).

The wizard previews the cluster plan before starting the local installation. Check both targets, then enter `1` to proceed or `0` to cancel before installing either side. It starts the local service first, then rechecks and applies the cluster plan. If this second step fails, the local service stays up. Read the saved plan and receipt under `/var/lib/goldenhoop-installer/cluster-plans/` before retrying.

To verify both sides, use each endpoint with **its own token and profile**. [Write a file, read it back with a sandbox command, delete the sandbox and check its cleanup](kubernetes-installation.md#verify-the-installation) against each service. A ready worker on one endpoint tells you nothing about the other.
