# GoldenHoop architecture

[简体中文](design.zh-CN.md)

The API records what should happen. A separate worker asks the runtime to make it happen and records what it can verify. Inside the sandbox, a trusted agent runs commands and handles workspace files. A client can retry creation with the same idempotency key, resume an event stream after disconnecting, and check whether cleanup actually finished.

<a name="confirmed-decisions"></a>

## Read by development task

| What are you trying to understand? | Where to start |
| --- | --- |
| The SDK has an ID. Why isn't the sandbox or command ready, and what if the worker restarts? | [Requests, execution and recovery](development/control-flow.md): follow transactions, runtime calls and event acknowledgements. |
| How does the same SDK reach a container or a microVM? Where would a new driver capability go? | [Runtime internals](development/runtime-internals.md): follow profile probing through the driver and private transport to the agent. |
| What survives sandbox deletion? What happens to an interrupted upload or a snapshot still in use? | [Storage, snapshots and templates](development/storage.md): distinguish the record, the bytes, their owners and the evidence needed to reclaim them. |
| A service is reachable. Why might its HTTPS request still carry no credential? | [Network and credential enforcement](development/network.md): follow a request across the workload boundary and interpret the broker's observations. |

For a first read, start with the component map below and follow `hello.txt` through the system. For a change or an investigation, go straight to the matching chapter.

## Components

An installation serves one tenant on Linux x86-64 execution hosts. The Rust and Python SDKs and CLI use the same public HTTP API; clients do not connect to a container, VM or Kubernetes node directly.

[![SDKs and CLI connect to the API. The API and worker share metadata. The worker manages the runtime and communicates with the sandbox agent.](site/api-worker.svg)](site/api-worker.svg)

[Open the full-size diagram (SVG)](site/api-worker.svg)

| Component | What it owns | Start reading |
| --- | --- | --- |
| Clients | The SDKs call the public HTTP API. The CLI uses the Rust client. | [Rust SDK](../crates/client/src/lib.rs) · [Python SDK](../sdk/python/src/goldenhoop/client.py) · [CLI](../crates/cli/src/main.rs) |
| Public API (`goldenhoopd api`) | Authenticates callers, validates requests and records intent. Serves operation status and execution events from metadata. | [HTTP routes](../crates/control/src/api.rs) · [public Rust types](../crates/protocol/src/models.rs) |
| Metadata store | Keeps sandbox IDs, desired and observed state, quota reservations, idempotency keys and event cursors across restarts. | [Sandbox transactions](../crates/store/src/lifecycle.rs) · [execution transactions](../crates/store/src/executions.rs) |
| Worker (`goldenhoopd worker`) | Probes profiles, compares desired state with observations, drives the runtime and collects expired resources. | [Reconciliation loop](../crates/control/src/worker/mod.rs) · [sandbox lifecycle](../crates/control/src/worker/lifecycle.rs) |
| Runtime driver | Creates, inspects and removes resources for the selected backend and provides a private transport to the agent. | [`RuntimeDriver` and `AgentTransport`](../crates/runtime/src/lib.rs) |
| Sandbox agent | Runs commands and accesses workspace files inside the sandbox. It receives private agent requests. | [Agent protocol](../crates/protocol/src/agent.rs) · [request handler](../crates/agent/src/service.rs) |

The API and worker share a private metadata database and the same loopback interface; clients outside the host use a TLS reverse proxy. The default single-host store is SQLite, with a file lock for the active worker. PostgreSQL uses a session lock for that role. Artifact bytes go to the configured local or S3-compatible store; the metadata database holds their records. See [service setup](control.md) and [artifact storage](artifacts.md).

<a name="public-surface"></a>
<a name="lifetimes-and-execution"></a>

## Follow one sandbox through the system

The [Rust](quickstart-rust.md) and [Python](quickstart.md) quickstarts perform the same task. Here is what happens behind the SDK calls:

1. **Create.** `POST /v1/sandboxes` selects a named profile. The API stores the request and returns HTTP 202 with a sandbox ID and a create operation. Retrying the same request with the same idempotency key returns the same IDs. The worker reconciles the sandbox against the selected runtime; the client waits for readiness before sending work.
2. **Write.** The SDK writes `hello.txt`. Unlike creation, this call needs an answer from the running sandbox. The API forwards a scoped private file request to the worker. The [agent file handler](../crates/agent/src/filesystem.rs) resolves the path under `/workspace` and replaces the file.
3. **Execute and read.** `POST /v1/sandboxes/{id}/commands` records the command and returns an execution ID. The [worker](../crates/control/src/worker/executions.rs) dispatches `/bin/cat /workspace/hello.txt` to the agent. It commits the output events, cursor and terminal result before acknowledging the final output to the agent. A client that disconnects can [resume the event stream](control.md#execution-and-recovery); reaching the end of a connection does not prove success. The quickstart checks the command result and also reads back the file.
4. **Delete.** `DELETE /v1/sandboxes/{id}` records termination intent and returns an operation. The worker removes resources belonging to that sandbox. The client checks `state: terminated` and `cleanup: complete`. A lost worker or unavailable runtime cannot confirm removal; uncollected resources remain charged. The worker also enforces the original expiry time while the API is offline or the sandbox is paused.

## Runtime abstraction

A profile names both **where** a sandbox runs and **how** it is isolated. On a single host, the [Docker driver](../crates/docker/src/lib.rs) uses runc for explicitly enabled trusted development or gVisor for `local-gvisor`; [native Firecracker](../crates/firecracker/src/lifecycle/driver.rs) runs a microVM on KVM. On Kubernetes, [gVisor and Kata](kubernetes-reservation.md) use approved Pod RuntimeClasses. [Kubernetes Firecracker](kubernetes-firecracker.md) instead places a microVM on a registered KVM node.

When extending a backend, distinguish an implemented method from a usable feature. [Optional operation groups](../crates/runtime/src/operations.rs) separate, for example, rootfs capture from restore. The worker probes the installed runtime before advertising capabilities via `GET /v1/profiles`. An unavailable profile never falls back to weaker isolation. If a capability disappears after dispatch, keep its reservation until the original resources can be verified as collected. See the [capability matrix](runtime-capabilities.md) for differences between profiles, including the unverified NVIDIA hardware path.

## Boundaries

- Workloads receive neither the API credential nor the host daemon socket. Networking defaults to denied. Where protected egress is enabled, policy enforcement and credential handling stay outside the workload. Read the [network and credential design](development/network.md).
- A file in a sandbox workspace and a [retained artifact](artifacts.md) have different lifetimes. Disks, volumes and memory snapshots also have different ownership and restore rules; see the [storage design](development/storage.md) and [Firecracker guest boundaries](development/firecracker.md#guest-authority-and-capture).

<a name="defaults"></a>

By default, a request asks for one CPU, 1 GiB of memory, a budget of 256 tasks and a 30-minute lifetime. These are [request defaults](../crates/protocol/src/models.rs); the profile sets the admission limits. The [API contract test](../tests/api_contract.py) exercises commands, stream recovery and cleanup against a real backend. Use the [verification guide](development/verification.md) to select checks for your change and the [HTTP contract and OpenAPI schema](control.md#rest-surface) for wire-level changes.
