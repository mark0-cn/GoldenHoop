# Choose a runtime

[简体中文](choose-runtime.zh-CN.md) · [Documentation](README.md)

Choose the profile that fits your workload and the host or cluster you
can configure. A profile is the name you pass to `goldenhoop create --profile`
or as `profile` in an API request. The operator makes profiles available on
the service; specifying a name does not install a runtime.

| When to choose it | Profile | What you need | Setup |
| --- | --- | --- | --- |
| Try the API, CLI, or SDK with trusted local workloads | `local-runc-dev` | Linux x86-64 with Docker Engine; explicitly enable the runc development profile | [Docker quickstart](quickstart.md) |
| Run a single host service with gVisor | `local-gvisor` | Linux x86-64 with systemd and Docker Engine; `runsc` registered with Docker | [Single host with gVisor](single-host-installation.md) |
| Run native microVMs on one host | `local-firecracker` | Linux x86-64 with KVM, cgroup v2, systemd 254 or newer, and pinned Firecracker, jailer, and guest assets | [Native Firecracker](firecracker-installation.md) |
| Run gVisor sandboxes as Kubernetes Pods | `kubernetes-gvisor` | gVisor on eligible nodes, an approved RuntimeClass, and a trusted agent and guard | [Kubernetes prerequisites](kubernetes-installation.md#prerequisites) |
| Run Kubernetes Pods in Kata VMs | `kubernetes-kata` | KVM/QEMU on eligible nodes, an approved Kata RuntimeClass, and the supported detached CNI and guard setup | [Kubernetes prerequisites](kubernetes-installation.md#prerequisites) |
| Run native Firecracker microVMs on Kubernetes nodes | `kubernetes-firecracker` | A registered KVM node pool, pinned guest assets, and a trusted node manager | [Kubernetes prerequisites](kubernetes-installation.md#prerequisites) |

The Kubernetes paths use a dedicated workload namespace, a CNI that enforces
NetworkPolicy, and PostgreSQL placement journals. For Firecracker the node
manager starts the microVM; this path does not use a RuntimeClass.

## Check what your installation offers

Point the [CLI](clients.md#cli) at your service and run `goldenhoop profiles`.
Check that the selected profile reports `availability: available`. If it is
unavailable, read its `reason` and check the worker configuration. GoldenHoop
does not fall back to another runtime. Optional capabilities depend on the
deployment passing their own checks; see the [capability matrix](runtime-capabilities.md).

The published [v0.1.0-alpha.1](releases/0.1.0-alpha.1.md) covers the tested
Linux x86-64 configurations and does not offer GPU support. The
[NVIDIA path on `main`](kubernetes-gpu.md) is available for validation and
has not passed physical hardware acceptance.
