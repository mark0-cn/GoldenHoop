# Troubleshoot common problems

[简体中文](troubleshooting.zh-CN.md) · [Handbook](README.md)

Start where the problem occurred. The installer runs on the **Linux server**. Your browser, SDK or CLI can run on another computer. Each machine's `127.0.0.1` points to itself.

| Symptom | Check |
| --- | --- |
| Different menu or missing software | [Installation and version](#install) |
| Page fails to load or token rejected | [Address and permissions](#connection) |
| Creation fails, image missing or no terminal output | [Runtime and image](#runtime) |
| Desktop unavailable or will not resume | [Desktop](#desktop) |
| Node is Ready but tasks fail | [Cluster](#cluster) |
| Command timed out or capacity still occupied | [Find the original request](#cleanup) |

<a name="install"></a>

## My installer menu looks different

Compare its version with the [download page](download.md). Release and development builds can have different menus. An existing installation usually opens the management menu. Choose **1 Connection details** for its address or **9 Add or remove components → 1 Add installation** to add another service.

- Press **D** to identify missing dependencies for the selected path. Container sandboxes use `runsc`, desktops use KVM and an existing cluster needs `kubectl`.
- If an offline archive fails verification, check that the installer and bundle come from the same release. Ubuntu dependencies must match both the OS and deployment choice. Review the [offline checklist](download.md#offline), then press **S** to reselect.
- For a port conflict, run `sudo ss -lntp` on the server. Identify the listener before deciding whether to connect to it or use another host.

### A download was interrupted

If you see `curl: (28)`, `(56)` or `(92)`, check the filename. For a failure fetching the installer or `SHA256SUMS`, rerun the [complete download and verification block](download.md#installer). For a component download, choose **Retry** or reopen the same installer. If **N** is available, [test sources or add a mirror](interactive-installation.md#downloads). Press **S** for a local offline bundle.

<a name="connection"></a>

## The console is unreachable or rejects my token

On the server, select **Management → 1 Connection details**. The usual ports are `18080` for container sandboxes and `17892` for desktops. For a cluster use the installation summary.
On the **server**, run this command with the actual port to check whether the API responds.

```bash
curl -i --noproxy '*' http://127.0.0.1:18080/livez
```

A `204` means the API responds. For a refused connection, [read the service logs](#logs). On older builds without this route, use authenticated `/healthz` or `goldenhoop doctor`.

- If it works locally but fails from Windows, check that the [SSH tunnel](getting-started.md#console) is open. If the local port is busy, change the first `18080` after `-L` to `28080` and open `http://127.0.0.1:28080/console/`. Keep the original remote port.
- Use `/console/` or `/desktop/` in the browser and the root URL for SDKs. For `401` check for an expired token, a copied variable name or a token from another installation. For `403` check [key permissions and scope](operations.md#tokens).

<a name="runtime"></a>

## I can connect but cannot create a sandbox

In a terminal with [client settings](clients.md), run these two read-only commands.

```bash
goldenhoop doctor
goldenhoop profiles
```

| Result | Next step |
| --- | --- |
| `worker_ready` is `false` | The worker that starts sandboxes is unavailable. Check its service logs and database connection. |
| The requested profile is unavailable | Read its `reason`. On Docker hosts, run `sudo docker info --format '{{json .Runtimes}}'` and check for `runsc`. |
| Missing image | Choose a previously verified image in **Images and templates → Previously used images**. Ask the administrator to confirm it still exists on the actual execution host. |
| Quota exceeded | [Check usage and limits](operations.md#quota), including sandboxes still releasing resources. For clusters check node capacity too. |
| No terminal output | Open **Execution log**. Check that the image includes `/bin/sh` and the programs you need. Check the original request in case it is still running. |

<a name="desktop"></a>

## A desktop will not open or resume

On the desktop host, run `sudo /usr/local/bin/goldenhoop-desktop doctor`. For a new installation, press **D** to check the OS, KVM and disk space. Allow 3 GiB for `/opt` and 12 GiB for `/var/lib`.

- **Missing Create desktop button.** Check the connected instance. If the only profile is `kubernetes-gvisor`, use the separate [desktop address and token](desktop.md#windows). If `local-firecracker` lacks `memory_snapshot`, check the desktop host, disk speed and `sudo journalctl -u goldenhoop-desktop-worker -n 50`.
- **Windows shows `ERR_CONNECTION_REFUSED`.** Run `curl --noproxy '*' -fsS -o /dev/null -w '%{http_code}' http://127.0.0.1:17892/desktop/` on the desktop server. If it returns `200`, reconnect the [SSH tunnel](desktop.md#windows) on the computer running your browser and leave the terminal open.
- **Expired viewer link.** Return to the desktop page with the original workspace ID. Choose **Check status → Connect desktop**. Each viewer link works once.
- **Stuck hibernating.** Close all viewer tabs for that workspace. Check disk space and service logs. Wait for **Hibernated** on the original workspace before resuming.
- **Web access lost after resume.** [Renew network access](agent-workspaces.md#network-and-browser-control). The same workspace now has a new sandbox.
- **Lost workspace ID.** Look under **Cloud desktops** in the desktop console. See [Hibernate and resume](desktop.md#resume).

<a name="cluster"></a>

## My cluster node is Ready but tasks fail

Verify the kubeconfig and context. In a terminal with read access to the cluster, run these checks.

```bash
kubectl config current-context
kubectl get nodes -o wide
kubectl get runtimeclass
```

`Ready` means Kubernetes has admitted the node. Check the node service, its mutual TLS route to the worker and the runtime. For gVisor verify `runsc-loopback`, for Kata check virtualization and networking, and for Firecracker check the node pool, KVM and disk image. [Run a cluster workload](kubernetes-installation.md#verify-the-installation) to verify file access and execution.

<a name="cleanup"></a>

## Check a disconnected task or missing capacity

Keep the original sandbox and operation IDs. Replace the placeholders below. Use the second command when you have the operation ID, and the third if your runtime and permissions allow diagnostics.

```bash
goldenhoop get SANDBOX_ID
goldenhoop doctor --sandbox SANDBOX_ID --operation OPERATION_ID
goldenhoop diagnostics SANDBOX_ID
```

- Remote work can continue after a local timeout. [Look up the execution](clients.md#outcomes-retries-and-observation). If you never received an ID, retry the identical request with the original key.
- Capacity returns once the worker confirms the resources are gone. Look for `cleanup` set to `complete`. For `unknown`, keep the worker connected to its original database and runtime so it can investigate.

<a name="logs"></a>

## Where are the logs?

On the server, open **Management → 2 Service status and logs**. Alternatively, run the command matching your installation on that server.

| Installation | Last 80 lines |
| --- | --- |
| Installer-managed Docker | `sudo docker compose -p goldenhoop-managed --project-directory /var/lib/goldenhoop-installer/docker logs --tail 80` |
| Local desktop | `sudo journalctl -u goldenhoop-desktop-api -u goldenhoop-desktop-worker -n 80` |
| Installer-created K3s control node | `sudo journalctl -u goldenhoop-k3s -n 80` |
| Manual systemd services | `sudo journalctl -u goldenhoop-api -u goldenhoop-worker -n 80` |

See [runtime diagnostics](diagnostics.md) for CPU and memory details or continuous monitoring.

When asking for help include the version, time, installation type, failed step and relevant IDs. Redact tokens, passwords, private keys, join file contents and internal addresses before sharing.
