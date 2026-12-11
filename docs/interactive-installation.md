# Install GoldenHoop with the interactive installer

[简体中文](interactive-installation.zh-CN.md)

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

## Choose a deployment

| Task | Menu | Requirements and result |
| --- | --- | --- |
| Hibernate a desktop and resume the same programs | `1` | Native Firecracker, KVM, systemd 254+ and cgroup v2. The API listens on 127.0.0.1:17892. |
| Run isolated commands with Docker | `2` | Docker Engine, Compose v2 and a registered runsc runtime. The API listens on 127.0.0.1:18080. |
| [Use an existing Kubernetes cluster](#connect-an-existing-cluster) | `6` | Choose a backend, then the role to install. No local sandbox service is installed. |
| [Run a local service alongside an existing cluster](#install-on-a-host-and-a-cluster) | `7` | Choose the local service first, then the cluster backend and role. Each installation has its own endpoint, credentials and storage. |
| Use both runtimes on one host | `3 → 2` | One API, worker and SQLite database. Choose a profile per sandbox. Only the native Firecracker desktop can hibernate. |
| Run native Firecracker commands without serving a desktop | `3 → 6` | Requires KVM and uses the desktop installation's port. Choose one of the two modes. |
| Run trusted local development code | `3 → 7` | Explicitly enables local-runc-dev. The normal installer stops if runsc is missing. |

If your release’s main menu ends at `5`, look under **Advanced** (`3`): choose `3 → 3` for a cluster or `3 → 5` for local and cluster together. These paths still work in installers with main-menu choices `6` and `7`.

## Restart an existing installation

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

Choose `7` from the main menu to keep two independent installations: one on this Linux host and one using an existing Kubernetes cluster. The next number selects **only the local service**:

| Local choice | What starts on this host | Requirements |
| --- | --- | --- |
| `1` Docker/gVisor | A command sandbox API at `127.0.0.1:18080` | Docker Engine, Compose v2, registered `runsc` |
| `2` Firecracker desktop | A desktop and command API at `127.0.0.1:17892`; desktop workspaces can hibernate | Read/write `/dev/kvm`, systemd 254+, cgroup v2 |
| `3` Both runtimes | One local API at `127.0.0.1:17892` for Docker/gVisor and native Firecracker | Both sets of prerequisites above |
| `4` Firecracker commands | The native API at `127.0.0.1:17892`, without a desktop viewer | Same KVM host as choice 2; Docker is not required for this local service |

For example, to run native commands locally and use Kata in Kubernetes, choose `7 → 4` (local Firecracker commands), then `2` (Kata) in the cluster backend menu. If you only want the local command service, choose `3 → 6` instead. The cluster side has its own endpoint, credentials and metadata. Give its API a different free port if it shares a host with the local API.

<a name="connect-an-existing-cluster"></a>

## Choose the cluster backend and role

For a cluster alone, start at `6` in the main menu; with a local installation, continue from the previous menu. The backend numbers are **1 gVisor, 2 Kata, 3 Firecracker**. Pick one per cluster installation. gVisor and Kata require prepared nodes and the corresponding RuntimeClass. Firecracker uses a registered KVM node pool and runs command sandboxes; it does not expose the hibernating desktop.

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
