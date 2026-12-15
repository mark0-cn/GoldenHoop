# Manage an installation

<a name="installation-quotas-and-recovery"></a>

[简体中文](operations.zh-CN.md) · [Troubleshooting](troubleshooting.md) · [Install more components](interactive-installation.md)

<a name="manage"></a>

## Open the management menu

Rerun the original installer on the Linux server. For the shell version, run `sudo bash goldenhoop-install.sh` from the directory containing the script. The installer opens **Management** when it finds an installation. You can also choose **5 Custom installation → 7 Manage an existing installation**.

| Task | Choose |
| --- | --- |
| Find the console address, token file location and Windows tunnel command | **1 Connection details**. For a joined worker, use the control node. |
| Check availability and errors | **2 Service status and logs**. After checking the API, [run a command](getting-started.md#first-sandbox). |
| Start, stop, restart or repair local services | **3 Start, stop or restart**. Pause submissions and wait for work to finish. [Prepare desktops](#desktop-maintenance) first. |
| Change [resource limits](#quota) or [manage nodes](#nodes) | **4 Resource quotas** or **5 Cluster nodes** |
| [Save data](#backup), upgrade or [roll back](#upgrade) | **6 Backup and recovery** or **7 Upgrade** |
| Connect an AI assistant, build images or enable desktop networking | **8 Configure agent tools**. See [agent workspaces](agent-workspaces.md). |
| Add components or [remove a local service](#remove) | **9 Add or remove components** |

After a cluster interruption, select **1 Repair and resume** or press **M** to manage other services. Connection and quota actions appear for ready services. If several are available, choose the target endpoint before changing quotas. Check external clusters using their kubeconfig. Repairing a local Docker installation reuses existing credentials and volumes. For read-only inspection, choose **2 Service status and logs**.

<a name="tokens"></a>

## Issue a key to a user or application

As administrator, [open the console](getting-started.md#console) and choose **API keys**.

1. Choose read-only, read and execute, or read, write and execute. One unified key covers sandboxes and cloud desktops according to its grant. Select a specific resource for a single task. Creating new tasks requires a global write grant.
2. Set the lifetime and select **Issue key**. The token appears once. Deliver it securely and keep the key ID for later.
3. Verify an authorized operation with the replacement key before revoking the old key. Use **Manage** in the issued keys list. Existing single-service keys retain their original scope and can be looked up by ID.

## Use an Agent Skill

Select **Agent Skill** and copy the installation prompt into a compatible agent. The link uses the current console address. The agent must be able to reach that endpoint and verify its certificate. Supply `GOLDENHOOP_ENDPOINT` and `GOLDENHOOP_API_TOKEN` through the agent's private configuration. The console refreshes its capability list from registered environments and runtime status. The agent's own key determines access.

### Run a task with the Skill

1. Open **Agent Skill** and copy the installation prompt. The client can fetch the file inventory and SHA-256 digests from `manifest.json` beside the entry point, then verify `bundle.tar`. You can also download the complete package and review it first.
2. Set `GOLDENHOOP_ENDPOINT` and `GOLDENHOOP_API_TOKEN` privately on the agent device. For private HTTPS deployments, use a verified PEM file with `GOLDENHOOP_CA_FILE` in Python or `NODE_EXTRA_CA_CERTS` when launching Node.js. The Rust client uses the system trust store.
3. Run `python scripts/doctor.py` in the skill folder or `goldenhoop mcp --check` on a configured client. Both checks are read-only. Review changes before replacing locally customized files. The console shows the current login's grant. An independent agent must check its own permissions.
4. To process a workbook, configure the MCP process with `GOLDENHOOP_TRANSFER_DIR` set to a dedicated local exchange directory. Binary tools accept relative paths and a maximum of 16 MiB per file. Downloads verify integrity and refuse to overwrite local files.

Try asking the agent to summarize sales.xlsx by month in a data analysis sandbox, reconcile the totals and return summary.xlsx with a chart. Creating a task and returning files requires global read, write and execute permissions.

### Select an environment through an SDK

With a matching Python SDK, a context manager closes the newly created sandbox and verifies collection.

```python
from goldenhoop import GoldenHoop

with GoldenHoop.from_env() as client:
    report = client.capabilities()
    with client.sandboxes.create(environment="python") as box:
        result = box.run(["python3", "--version"])
        assert result.execution["exit_code"] == 0
        print(result.stdout.decode())
```

For an existing target, use `client.sandboxes.connect(id)`. Closing a borrowed handle only detaches it. Async Python and Rust expose `create_environment(name, key)` and return a receipt to follow. TypeScript exposes `createEnvironment(name, key)` and `withEnvironment(name, callback)`. For batches and warm pools use `environment_batch` and `environment_pool`, or `environmentBatch` and `environmentPool` in TypeScript. Reuse the same idempotency key and parameters only for retries.

`GET /v1/capabilities` reports the current grant, operation readiness, registered environments and optional quota estimates. A unified gateway accepts `POST /v1/environments/{name}/sandboxes` with an empty JSON object for defaults. The `/sandbox-batches` and `/sandbox-pools` suffixes accept `{"replicas": 2}`. On a standalone installation without a registered catalog, continue to use the verified profile and image.

## Check node usage and capacity

**Cluster and nodes** shows health, sample time and usage. Managed K3s samples CPU, memory, root disk and KVM access on the verified local node. Remote nodes can supply [capacity samples](agent-workspaces.md#cluster-capacity). Sandbox and desktop estimates share node resources. Prewarmed instances and pending cleanup count against reservations.

<a name="quota"></a>

## Adjust the installation budget

Choose **4 Resource quotas** in the management menu or **Overview → Adjust quotas** in the console. The defaults are 16 sandboxes, 16 CPU cores, 32 GiB of memory and 4096 processes in total. Installation-wide read keys can inspect the limits. Use the bootstrap token for changes.

For the CLI, [connect to the service](clients.md), then run `goldenhoop quota get`. Set `INSTALLATION_ID` and `REVISION` to the returned installation ID and revision. Adjust this example and save it as `quota.yaml`.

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

The last query should show the revised limits. Capacity returns once resource cleanup is confirmed. A decrease below current reservations or a concurrent edit will reject the update. Read the values again before retrying. CPU is in millicores and memory in bytes under `used` and `available`. Actual placement also depends on available node capacity.

<a name="nodes"></a>

## Add, maintain and remove workers

To add a host, [join the dedicated K3s cluster](interactive-installation.md#join-node). The following actions apply to worker nodes joined and confirmed by this installer.

- **Temporary maintenance.** On the control node choose **5 Cluster nodes → 1 Manage workers and join files on the control node**. Cordon the node, drain workloads and uncordon after maintenance. Evictions honor Pod disruption budgets. Standalone Pods, temporary local volumes and unsupported volumes may block eviction. Handle DaemonSet and mirror Pods separately.
- **Permanent removal.** After the administrator confirms the node has no Pods, generate a removal request on the control node and securely transfer it to the worker. On the worker, choose **5 Cluster nodes → 2 Remove this worker from the cluster** and supply the request file. The installer checks service identity and an empty container runtime, disables autostart, stops the node service and writes a receipt.
- **Confirm removal.** Securely return the receipt to the control node and confirm removal. The installer uses the original Node UID to delete the node object. Data stays on the worker. After interruption or a mismatch, keep the node cordoned while reviewing both records.

<a name="monitoring"></a>

## Check health and capacity

Use **Overview** and **Cluster and nodes** in the console. To estimate how much work you can admit, [collect node usage and reserve capacity](agent-workspaces.md#cluster-capacity).

| Endpoint | What to look for |
| --- | --- |
| `/livez` | `204` means the API responds. |
| `/readyz` | Use a read key. `204` means metadata and the worker are ready. For `503`, [check logs](troubleshooting.md#logs). |
| `/metrics` | Use a dedicated installation-wide read key. Scrape one active endpoint per installation. |

Load the [Prometheus rules](../packaging/monitoring/alerts.yaml) and import the [dashboard](../packaging/monitoring/grafana.json) into Grafana. See [monitoring](diagnostics.md#monitor-operations) for scrape settings, metrics and OpenTelemetry tracing.

<a name="backup"></a>

## Choose what to back up

| Situation | Under **6 Backup and recovery**, choose |
| --- | --- |
| Restore or upgrade an installer-managed Docker service | [1 Managed Docker volumes, backups and rollback](#upgrade) |
| Back up configuration, databases, files, snapshots, volumes or object storage | [2 Full backup, restore to a new directory or isolated drill](#full-backup) |
| Restart, hand off or recover a dedicated desktop host | [3 Desktop snapshots, archives and handoff](#desktop-maintenance) |

<a name="full-backup"></a>

## Prepare a consistent recovery set

Choose **2 Full backup** or use the CLI on a trusted Linux backup host. Create a private repository outside all sources with `install -d -m 0700 /srv/recovery`. Keep it on protected storage separate from the installation. Record the real UUID reported by authenticated `/healthz`. Adapt the paths and save the plan as `/etc/goldenhoop/recovery.yaml` with mode 0600.

```yaml
installation_id: 11111111-1111-4111-8111-111111111111
repository: /srv/recovery
sqlite: /var/lib/goldenhoop-api/control.db
directories:
  config: /etc/goldenhoop
  artifacts: /var/lib/goldenhoop-worker/artifacts
```

The plan defines the entire scope. Include a `config` directory and add every required `snapshots`, `volumes`, `pvc` and `node_disks` directory under its own name. Mount retained PVCs and node disks as consistent offline copies. Use ordinary files and directories with UTF-8 names. Symlinks and special files are rejected. Protect the backups as credentials and retain the manifest ID separately.

For a PostgreSQL and S3 installation replace the top-level `sqlite` field with the following fields. Use libpq services in a private `PGSERVICEFILE`, matching `psql`, `pg_dump` and `pg_restore` tools, and a local digest-pinned PostgreSQL image on the drill host. Set `GOLDENHOOP_ARTIFACT_ACCESS_KEY`, `GOLDENHOOP_ARTIFACT_SECRET_KEY` and optionally `GOLDENHOOP_ARTIFACT_SESSION_TOKEN` for capture. Only the installation's object prefix is copied. Optional top-level `witnesses` maps payload paths such as `directories/pvc/marker` or `objects/<uuid>` to expected SHA-256 hex digests.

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

### Include the unified gateway

For a gateway configured by the updated installer, add `gateway_owner: /opt/goldenhoop-access/owner.json` at the top level of **each** member's plan. Stop the gateway as well as the member services for the entire capture. The installer records the gateway ID, member IDs and routing database path. Without this field a single-installation backup does not cover the gateway. Use a separate repository directory for each member. Keep the repository encrypted and private. The gateway payload includes access credentials and the TLS private key.

Run the capture and drill below for each member before resuming traffic. Use `goldenhoop backup verify-set "$id" --config "$plan" --peer-config "$desktop_plan" --peer-id "$desktop_id"` for two members. Repeat both peer options for each additional member in the same order. Missing members, different gateway snapshots or changed files fail verification. Restore all members from that set and stage the matching `payload/gateway` files before reconnecting the gateway. Verify a previous request ID, resource ownership and a revoked key on the isolated recovery host.

### Pause writes, create and verify

Drain and stop all writers, including both control replicas, workers, guests, storage jobs and external clients. Keep the database servers and object store available. Close SQLite cleanly after checkpointing. Any WAL, SHM or rollback journal blocks capture. Keep writes paused until create succeeds. The `--quiesced` flag confirms you have already paused those writes. The commands require `jq`. Wait for each one to succeed before proceeding.

```bash
plan=/etc/goldenhoop/recovery.yaml
id=$(goldenhoop backup create --config "$plan" --quiesced | jq -er .id) || exit 1
goldenhoop backup list --config "$plan"
goldenhoop backup verify "$id" --config "$plan"
goldenhoop backup drill "$id" --config "$plan"
```

Verify checks the manifest, inventory, object namespace, configured directory roles, witnesses and database readability. Drill restores a private copy, checks SQLite integrity or loads both PostgreSQL archives into a network-isolated Docker server, compares installation identity, pending operations, uncollected sandboxes and the allocation ledger, and removes the rehearsal. Record the JSON result and `elapsed_ms`.

For local artifact storage, map `directories.artifacts` to the root containing `goldenhoop/<installation_id>/`. Creation compares every available artifact with the digest committed in the database, including when no witnesses are configured. A missing or damaged original blocks publication of the backup.

### Restore to a fresh directory

Check that `id` identifies the intended backup and choose a new absolute path. The command stages files there. Running services still use their original data.

```bash
goldenhoop backup restore "$id" --config "$plan" --destination "/srv/restore-$id"
```

Review its `payload/directories` and `payload/objects` against the original mounts and `goldenhoop/<installation_id>/` prefix. Rebuild in isolation with `payload/metadata.sqlite` or load `metadata.dump` and `journal.dump` into clean databases using `pg_restore --exit-on-error --single-transaction` for each. Reapply ownership, access controls and storage bindings. Fence the old installation before restarting a single writer. Check the original UUID, reconcile unsettled IDs, read a retained witness and run a create/execute/delete cycle before opening traffic.

## Schedule the latest backup drill

On the recovery host install the verified client at `/usr/local/bin/goldenhoop` and prepare the same plan. Run from the source tree. The timer runs Sundays at 03:00 local time and catches up missed runs. Monitor the service exit status and backup age separately. A drill uses an existing backup and needs space for another copy.

```bash
sudo install -m 0644 packaging/systemd/goldenhoop-backup-drill.{service,timer} /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl start goldenhoop-backup-drill.service
sudo journalctl -u goldenhoop-backup-drill.service -n 20
sudo systemctl enable --now goldenhoop-backup-drill.timer
```

<a name="upgrade"></a>

## Upgrade and roll back

For native systemd services, follow the [offline SQLite upgrade guide](single-host-upgrade.md). For clusters, [back up cluster data](kubernetes-installation.md#recovery) first. The steps below apply to an installer-managed service using local Docker volumes.

1. Pause submissions and drain sandboxes and warm pools. Choose **6 Backup and recovery → 1 Managed Docker volumes, backups and rollback → 1 Back up**. The installer stops services and saves configuration, credentials, SQLite and artifacts. Record the backup ID and choose **2 Verify backup**. Limit access to `/var/lib/goldenhoop-installer/docker-backups` to administrators because it contains credentials.
2. Use the **target release** installer. Choose **7 Upgrade → 1 Managed Docker backup and upgrade**. Select **4 Back up and prepare upgrade** or **3 Restore to new volumes**. The target service image migrates a database copy with networking disabled. Save its candidate ID.
3. To proceed, choose **5 Activate candidate and start**. Verify the installation ID and a saved file, run a new workload and confirm cleanup. The previous configuration and volumes remain available. To abandon an unused candidate, discard it and use the original installer to repair and start the original service.

To **rehearse rollback**, choose **7 Switch to candidate with writes paused**. Check the volume mapping and installation record. With the same ID, choose **8 Roll back a switch before startup**, then use the original installer to repair and start the service. Both sets of volumes must be unmounted with unchanged digests. Starting a service can introduce writes that a rollback would lose.

<a name="desktop-maintenance"></a>

## Restart or hand off a desktop host

In the unified console, review **Storage → Recovery points → Used snapshots** before a supervisor upgrade or host restart. Save current work, wait for each resumed instance to finish collection, then remove only used snapshots you have verified by ID and no longer need. Keep snapshots you plan to resume. If you see `unsettled or unbound checkpoint at desktop handoff`, pause the upgrade, verify the source and snapshot, and restore the original service before continuing. Never remove backing files manually or edit collection records.

[Hibernate desktops](desktop.md#resume) and wait for other tasks to release their resources. Choose **3 Start, stop or restart → 2 Resumable desktop → 2 Drain and stop the desktop service before a reboot**. Wait for `drained` before restarting the server. Choose **1 Start or repair** when it comes back, then resume the workspace from the console.

For a dedicated desktop choose **6 Backup and recovery → 3 Desktop snapshots, archives and handoff**. A compatible target needs exclusive transfer of the original storage, retaining device identity, file identity and paths. You can archive checkpoints to S3-compatible storage and fetch missing objects using the retained local manifest. See [handoff requirements](firecracker-installation.md#plan-a-dedicated-desktop-restart-or-handoff).

<a name="remove"></a>

## Uninstall local services and keep data

Pause submissions, confirm sandbox cleanup and finish backups. Choose **9 Add or remove components → 2 Remove a local service and keep data**. Check the target before confirming. Docker retains volumes and credentials. Firecracker removes the launcher and retains data. Return to **2 Service status and logs** to check the service has stopped. To remove a cluster installation, [verify ownership first](kubernetes-installation.md#remove).
