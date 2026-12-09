# Install GoldenHoop with the interactive installer

[简体中文](interactive-installation.zh-CN.md)

If someone has given you a service URL and a token, [connect with an SDK](clients.md). The installer is for operators of Linux x86-64 servers. Windows can host the browser or SDK. Check the assets on the [release](https://github.com/mark0-cn/GoldenHoop/releases) you intend to install. If it does not include `goldenhoop-install.sh`, use the [Docker or host package instructions for that release](quickstart.md#docker-compose). Do not mix releases.

Download the entry script from the release and verify its digest against the release manifest. On the server, run:

```bash
bash goldenhoop-install.sh --check
sudo bash goldenhoop-install.sh
```

The first command inventories the host. The second displays a numbered menu. Read the target and ports; enter `1` to approve the plan. For a disconnected host, also copy the matching `goldenhoop-offline-linux-amd64-<version>.tar.gz`, select `4`, enter its path, then choose the installation. The archive contains GoldenHoop assets. Provision the OS, Docker/runsc, or your existing cluster and databases separately.

| Task | Menu | Requirements and result |
| --- | --- | --- |
| Hibernate a desktop and resume the same programs | `1` | Native Firecracker, KVM, systemd 254+ and cgroup v2. The API listens on 127.0.0.1:17892. |
| Run isolated commands with Docker | `2` | Docker Engine, Compose v2 and a registered runsc runtime. The API listens on 127.0.0.1:18080. |
| Use both runtimes on one host | `3 → 2` | One API, worker and SQLite database. Choose a profile per sandbox. Only the native Firecracker desktop can hibernate. |
| Run native Firecracker commands without serving a desktop | `3 → 6` | Requires KVM and uses the desktop installation's port. Choose one of the two modes. |
| Run trusted local development code | `3 → 7` | Explicitly enables local-runc-dev. The normal installer stops if runsc is missing. |
| Use an existing Kubernetes cluster, optionally alongside a local service | `3 → 3` or `3 → 5` | Choose one backend per cluster installation. A local and a cluster instance use separate endpoints, stores and credentials. |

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

## Connect an existing cluster

Prepare a trusted kubeconfig, exact context, dedicated namespace and a CNI that enforces network policies. For gVisor and Kata, prepare the matching RuntimeClass and nodes. For Firecracker, prepare the KVM node pool. The [cluster installation guide](kubernetes-installation.md) covers node routes, images and storage. Provision another independent scope, store and credentials if you need a second backend.

Choosing the administrative scope applies and reads back Kubernetes objects. Choosing just Operator or Node stages that role and its permissions. API and worker are configured as a pair and require the installation's PostgreSQL, artifact storage and private connection credentials. Keep those credentials and the installer kubeconfig out of workloads. The installer records plans and receipts under `/var/lib/goldenhoop-installer/cluster-plans/`. Read what each receipt actually verified: staged configuration, a running service, an available profile, or a real sandbox command and cleanup.

To start the API and worker, follow [the service role instructions](kubernetes-installation.md#run-the-api-and-worker-together-using-the-signed-installer) for the service file, plan check and supervisor command.

When combining local and cluster services, you preview the cluster plan first. The installer then starts the local service and rechecks the cluster target. A cluster error leaves the local service intact. Check their separate receipts and endpoints before retrying. Run a command against each installation and verify its exit code and `cleanup: complete`.
