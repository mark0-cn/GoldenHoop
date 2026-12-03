# Inside a GoldenHoop runtime

[简体中文](runtime-internals.zh-CN.md) · [Architecture overview](../design.md)

Where does a request to read `hello.txt` go on a Kata node? Why can a worker that implements disk snapshots still refuse to create one? To answer either question, start with the selected profile. It identifies both the placement and the isolation mechanism. GoldenHoop keeps that choice through dispatch, recovery and deletion.

## Two interfaces for one sandbox

The worker keeps a driver for each configured profile. [`RuntimeDriver`](../../crates/runtime/src/lib.rs) manages the resource: `probe` checks the installation, `create` returns a `RuntimeHandle`, `inspect` observes it, `discover` finds resources owned by this installation, and `remove` succeeds only after confirmed absence. The handle ties a sandbox ID and profile to a backend reference. A Kubernetes reservation can produce a handle before the guest is ready; readiness needs independent observation.

[`AgentTransport`](../../crates/runtime/src/lib.rs) uses that handle to send a private [`AgentRequest` and receive an `AgentReply`](../../crates/protocol/src/agent.rs). Provisioning a VM and running a command in that VM are separate operations. An agent that rejects a write has answered. A broken connection after sending the write leaves its outcome uncertain. Keep that distinction in `rpc_reply`; a transport adapter cannot safely infer that the operation never ran.

## Four paths to the agent

[![Four worker-to-agent paths: Docker exec and a Unix socket; a native manager and vsock; Kubernetes node routing and CRI exec; or Kubernetes node routing to the native VM manager.](../site/runtime-routes.svg)](../site/runtime-routes.svg)

[Open the four transport paths at full size (SVG)](../site/runtime-routes.svg)

| Profile | Who starts the workload? How does an agent request arrive? |
| --- | --- |
| `local-runc-dev`, `local-gvisor` | The [Docker driver](../../crates/docker/src/lib.rs) selects runc (explicitly enabled for trusted development) or runsc. It verifies the container belongs to the installation, then executes a fixed agent bridge as root in that container. The bridge talks to the supervisor's private Unix socket. The worker checks the bridge's exit status as well as its bounded reply. The workload receives neither the Docker socket nor these privileges. |
| `local-firecracker` | The [host manager](../../crates/firecracker/src/lifecycle/manager.rs) manages the jailed VMM and guest. Before sending a request, the [guest transport](../../crates/firecracker/src/agent.rs) checks the VMM identity and the virtio-vsock connection. A guest network interface is not required. |
| `kubernetes-gvisor`, `kubernetes-kata` | The [gateway](../../crates/kubernetes/src/gateway.rs) reconciles the original reservation, and the Pod uses an approved RuntimeClass. The [node route](../../crates/kubernetes/src/node_route/agent.rs) checks allocation and Pod identities, routes to the trusted node and uses a CRI exec bridge to the supervised container. GoldenHoop does not address the agent by Pod IP; a replacement Pod of the same name cannot receive the request. |
| `kubernetes-firecracker` | A reservation Pod gets the [placement](../kubernetes-firecracker.md), but **does not run the guest**. The [gateway](../../crates/kubernetes/src/gateway/firecracker.rs) routes to the registered KVM node. Its [node worker](../../crates/kubernetes/src/node_vm/native.rs) checks the original binding and uses the native Firecracker manager and guest transport. |

For the `hello.txt` request, the result of every route is a reply from the [workspace file handler](../../crates/agent/src/filesystem.rs). The caller has access to a workspace path, not an arbitrary host path. A protected Docker network has a separate host-side [control interface](../../crates/control/src/worker/driver/protected_network.rs). Its [bootstrap](../../crates/control/src/worker/network_bootstrap.rs) persists the quarantined container's physical handle **before** starting it, then binds its source identity and applies protection. A gap in that record must not trigger an ordinary unprotected launch.

## What makes a capability available?

1. **Configured implementation.** [`RuntimeOperations`](../../crates/runtime/src/operations.rs) can return six groups: managed volumes, rootfs pins, rootfs capture, rootfs restore, memory capture and memory restore. Returning a group commits the driver to all its methods. Pinning retains existing content; capture produces a snapshot; restore consumes it to create an independent target. Implementing capture does not supply restore.
2. **Observed functionality.** The [worker registers profiles](../../crates/control/src/worker/mod.rs) using backend probes. For example, the [CSI volume probe](../../crates/kubernetes/src/gateway/volumes/probe.rs) provisions a volume, writes through a read-write mount, checks the original bytes and refusal of writes on a read-only mount, and collects the probe resources. A configured CSI provider alone does not enable `ManagedVolumes`. Some capabilities also depend on other services: `Artifacts` requires a successful blob-store probe and an available profile with `Files`.
3. **Request admission.** [`GET /v1/profiles`](../../crates/control/src/api.rs) reads the worker's registered observations. [Create validation](../../crates/core/src/lib.rs) checks the exact profile, availability, required capabilities, limits and network policy. A missing feature does not redirect the request. The [full matrix](../runtime-capabilities.md) distinguishes an installation-dependent capability from a tested configuration. In particular, the candidate Kubernetes NVIDIA path still lacks physical acceptance.

## Why a lost snapshot reply does not start a second capture

Consider a local Firecracker rootfs snapshot. The native manager might accept the operation just before the worker loses its connection. On restart, the worker must decide between making a new request and looking up the first one. The decision comes from durable dispatch state, not from whether the last connection returned success.

[![Rootfs capture persists dispatch before calling the provider. A first dispatch starts capture, a later pass inspects the original. Both verify snapshot and source identity before publishing a result or collecting resources.](../site/rootfs-dispatch.svg)](../site/rootfs-dispatch.svg)

[Open the dispatch and recovery diagram at full size (SVG)](../site/rootfs-dispatch.svg)

In the [rootfs reconciler](../../crates/control/src/worker/snapshots/rootfs.rs), preflight validates an undispatched request without modifying the source. `begin_snapshot_capture` records dispatch for the snapshot and original source handle. Only its first caller invokes `capture_rootfs`; subsequent passes call `inspect_rootfs_capture`. A reply with a different snapshot ID or source handle cannot settle this request.

The diagram shows three common outcomes. A ready result can publish its manifest and reference only after the source is released; an uncertain result keeps the record for another observation. Failure leads to collection of the original capture, not termination of the running source. The code also handles explicit refusal and content already collected. If the provider disappears, its missing operation cannot certify deletion; the collection record and its outstanding reservation stay with the original provider.

## When changing or adding a backend

| Change | Where to implement it | Evidence to ask for in review |
| --- | --- | --- |
| Add placement or isolation | Implement the [lifecycle and transport contracts](../../crates/runtime/src/lib.rs). Wire the driver into [worker setup and registration](../../crates/control/src/worker/mod.rs). Decide which immutable backend identity survives a restart before implementing `discover`. | Create, reach the original agent, execute, read/write and delete on the real backend. Recover the original resource after restart and leave a similarly named foreign resource untouched. |
| Add an optional operation | Define or implement its whole [operation group](../../crates/runtime/src/operations.rs), keep dispatch and observation distinct in the worker, and add a probe before advertising the feature. Inspect the [Firecracker groups](../../crates/firecracker/src/lifecycle/manager.rs) and the [Kubernetes managed-volume implementation](../../crates/kubernetes/src/gateway/volumes.rs) for two different providers. | Refuse an unsupported request before dispatch. After a lost reply, verify the number of actual starts, the original identity and eventual collection. Loss of the provider must leave cleanup pending. |
| Change an agent message or transport | Follow both ends: [protocol](../../crates/protocol/src/agent.rs), [agent handler](../../crates/agent/src/service.rs), then each transport affected above. Preserve the difference between agent rejection and transport failure. | Check a successful reply, a definite rejection and a lost reply. For commands, verify terminal state **and** output, not just a clean bridge exit. |

The [worker restart tests](../../crates/control/src/worker/snapshots/rootfs/tests.rs) use real SQLite but synthetic runtime observations: they test dispatch decisions, not functioning KVM. The [public Firecracker rootfs contract](../../tests/firecracker_rootfs_public_contract.py) exercises the public path with a real guest. Use the [verification guide](verification.md) to select a case for the affected backend and the [Firecracker guide](firecracker.md) for generation ownership, guest barriers and restore.
