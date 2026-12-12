# Which setup should I choose?

[简体中文](choose-runtime.zh-CN.md) · [Download](download.md) · [Installer](interactive-installation.md#start-installer)

**To run commands or work with files**, start with [single-host sandboxes](interactive-installation.md#single-host) on one Linux server. To return to open desktop applications later, choose a [resumable desktop](desktop.md). Windows clients can connect to either setup.

- **Share work across machines.** [Create a K3s cluster](interactive-installation.md#cluster) or [use an existing cluster](interactive-installation.md#existing-cluster).
- **Run containers and VMs on one host.** Choose **双运行时** (two runtimes) under [custom installation](interactive-installation.md#custom). Pick a runtime when you create each sandbox.
- **Test local and cluster services separately.** [Install on a host and a cluster](interactive-installation.md#both). Each service has its own credentials and data.
- **Already have a URL and token?** [Connect directly](clients.md). Your administrator has configured the available runtimes.

<a name="choose-a-runtime"></a>
<a name="profiles"></a>

## Which profile do I use to create a sandbox?

The runtime determines how your program is isolated. Use the exact name below with `goldenhoop create --profile` or the API's `profile` field. [Connect your client](clients.md#connect) and run `goldenhoop profiles` to list the options on your service.

| When to choose it | Profile | What you need | Setup |
| --- | --- | --- | --- |
| Run a single host service with gVisor | `local-gvisor` | Linux x86-64 with systemd and Docker Engine; `runsc` registered with Docker | [Single host with gVisor](single-host-installation.md) |
| Run native microVMs on one host | `local-firecracker` | Linux x86-64 with KVM, cgroup v2, systemd 254 or newer, and pinned Firecracker, jailer, and guest assets | [Native Firecracker](firecracker-installation.md) |
| Run gVisor sandboxes as Kubernetes Pods | `kubernetes-gvisor` | gVisor on eligible nodes, an approved RuntimeClass, and a trusted agent and guard | [Configure the gVisor RuntimeClass](kubernetes-installation.md#runtimeclass-for-gvisor-and-kata) |
| Run Kubernetes Pods in Kata VMs | `kubernetes-kata` | KVM/QEMU on eligible nodes, an approved Kata RuntimeClass, and the supported detached CNI and guard setup | [Configure the Kata RuntimeClass](kubernetes-installation.md#runtimeclass-for-gvisor-and-kata) |
| Run native Firecracker microVMs on Kubernetes nodes | `kubernetes-firecracker` | A registered KVM node pool, pinned guest assets, and a trusted node manager | [Configure the Firecracker KVM node pool](kubernetes-installation.md#firecracker-kvm-node-pool) |
| Try the API, CLI, or SDK with trusted local workloads | `local-runc-dev` | Linux x86-64 with Docker Engine; explicitly enable the runc development profile | [Docker quickstart](quickstart.md#docker-compose) |

Kubernetes requires a dedicated workload namespace, a network plugin that enforces NetworkPolicy and a PostgreSQL placement journal. For Firecracker, the node service starts VMs directly. Review the [cluster requirements](kubernetes-installation.md#prerequisites) first.

## Check what your installation offers

Find the desired profile and check that `availability` is `available`. Otherwise, read `reason` and [check the worker and runtime](troubleshooting.md#runtime). The service uses only the requested isolation method. For snapshots, retained files or network settings, also check the relevant entries under `capabilities`.

Use the [runtime capability matrix](runtime-capabilities.md) for the tested
Linux x86-64 configurations. NVIDIA on `main` still awaits physical acceptance;
see [Kubernetes GPU](kubernetes-gpu.md) for its validation status.
