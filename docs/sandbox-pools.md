# Warm sandbox pools

A pool maintains an idle target for one immutable template. The original pool API accepts targets from 1 to 8. The shared workbench accepts up to 128 through `POST /v1/workbench/sandbox-pools`. The [resource policy](agent-workspaces.md) and the node's available resources can impose a smaller limit. A
claim exposes one ready instance to the public API. It keeps the same
sandbox ID, create operation, native container, Pod or VM, and absolute expiry. The pool
replenishes with a fresh sandbox; a claimed instance never returns to
inventory. Terminate it through the ordinary sandbox API, or let its
original deadline collect it.

Run `goldenhoop profiles` and choose an available profile advertising `warm_pool`. Pools require installation-wide read and write access. Running commands and enrolling desktops also require execute permission. To configure a pool in the console, open **Warm pools → New warm pool**. Retired pools stay visible during cleanup, then move to history. The claim count includes past tasks.

| Target | Profile | Image |
| --- | --- | --- |
| Local Docker | `local-gvisor` or explicitly enabled `local-runc-dev` for trusted tasks | A full `sha256:…` image ID. On the Docker host run `docker image inspect --format '{{.Id}}' IMAGE`. |
| Kubernetes | `kubernetes-gvisor` | The administrator-approved Agent digest and native resource limits, including the node's exact PID limit. |
| Local desktop | `local-firecracker` | The installed desktop base image. See [desktop pools](#desktop). |

Use the default network and omit volumes, child budgets, feature ceilings and GPU devices. A claim uses the original immutable template.

<a name="create"></a>

## Create a pool

Save the example as `pool.json`, set the profile and image, then run `goldenhoop pool create --request pool.json`. Use `goldenhoop pool get ID` to check `ready` and `refill_error`.

```json
{
  "idle_replicas": 2,
  "min_remaining_seconds": 120,
  "template": {
    "profile": "kubernetes-gvisor",
    "image": "<administrator-approved Agent image digest>",
    "resources": {"cpu_millis": 250, "memory_bytes": 402653184, "pids": 256},
    "ttl_seconds": 900,
    "required_capabilities": ["commands", "files"]
  }
}
```

`ttl_seconds` starts when the standby is created. Choose at least 15
seconds for `min_remaining_seconds` and leave at least 15 seconds of
difference between it and the TTL. An older idle instance is collected
before replacement. Check `allocation.sandbox.expires_at` in the claim
response for the exact deadline. Standbys, including ones still being
collected, count against installation quota.

<a name="adaptive"></a>

## Adjust idle capacity to demand

Set `template.metadata["goldenhoop.pool.min_idle"]` to a decimal string from 1 through `idle_replicas`. The worker adds one standby per claim in the previous minute, capped at `idle_replicas`. Set `goldenhoop.pool.forecast` to `"5m"` to use the higher of that count and the rounded-up five-minute average per minute.

For growth above the minimum, the worker leaves about 10% of each installation limit, or at least one template's worth, for regular work. Every allocation still requires normal quota admission. Omit `min_idle` or set it equal to the ceiling for a fixed target.

To include Kubernetes pressure, [publish recent capacity samples](agent-workspaces.md#cluster-capacity) and set `GOLDENHOOP_NODE_OBSERVER_DIR` on the worker. With `observeNodes=true`, Helm mounts read-only credentials in the API and worker. The observer role can only list Nodes.

Extra inventory uses medium or high capacity samples from the last two minutes. Nodes must be ready, schedulable, report `runsc-loopback`, and explicitly report `False` for memory, disk and PID pressure. If no node qualifies or the configured observer is unavailable, the target returns to the minimum. Without an observer the worker uses demand and installation quota. When shrinking a pool, it retires unclaimed sandboxes closest to expiry first. Cleanup still counts against quota.

<a name="claim"></a>

## Claim a running sandbox

Use the installation-wide Read or Write grant for these endpoints:

| Method and path | Result |
| --- | --- |
| `POST /v1/sandbox-pools` | Accept a definition and schedule replenishment. |
| `GET /v1/sandbox-pools` | Page through definitions with `after` and `limit`. |
| `GET /v1/sandbox-pools/{id}` | Report ready, starting, collecting, and claimed counts, and any refill error. |
| `POST /v1/sandbox-pools/{id}/claims` | Claim one ready instance using an empty body. |
| `DELETE /v1/sandbox-pools/{id}` | Stop replenishment and collect only unclaimed instances. |

Send `Idempotency-Key` for create, claim, and retirement. A successful
claim replay returns the same assignment, including after retirement or
a Worker restart. A new claim returns 429 when no standby meets the
lifetime and readiness criteria. Wait for ready capacity or submit an
ordinary sandbox request. The Gateway never cold-creates on a pool claim.
Before claim, standby IDs and operations are private and cannot be
used to run commands or modify files. After claim, ordinary sandbox
permissions apply.

Use `goldenhoop pool create --request pool.json`, `pool get`,
`pool list`, `pool claim`, and `pool retire`. The Rust and Python
clients expose `create_pool`, `pool`, `pools`, `claim_pool` and
`retire_pool`. Keep the returned sandbox ID for ordinary work and
termination.

<a name="desktop"></a>

## Preboot a desktop

The local Firecracker profile must advertise both `warm_pool` and `memory_snapshot`. Select `local-firecracker` in the console, start with one slot, and choose **Claim and open desktop** once ready. Connect through the desktop list. Each VM boots independently from the installed base disk. The first display and workspace are created only after the claim. A retained workspace, prepared user disk or checkpoint cannot supply a new standby.

Use default desktop resources (1 CPU, 512 MiB and 256 tasks), `ttl_seconds: 1200`, the `memory_snapshot` capability and at least 120 seconds of remaining lifetime. The console requests 600 seconds. The original deadline still applies. Claims use 1024×768 with automatic hibernation and snapshot expiration disabled. For custom settings, [create a desktop normally](desktop.md).

| SDK | Claim and enroll a desktop |
| --- | --- |
| Python | `client.create_workspace_desktop(key, pool_id=pool_id)` or `Desktop.create(key=key, pool_id=pool_id)`. Await the async client method. |
| Rust | `client.claim_workspace_desktop(pool_id, key).await?` |
| TypeScript | `await client.createDesktop(key, {poolId})` |

Reuse the original pool ID and key on retry. A pool with no ready capacity returns HTTP 429. Prebooted VMs consume host capacity. On a host with room for a single VM, retire the pool and wait for unclaimed members to release resources before resuming an existing workspace.

<a name="cleanup"></a>

## Stop refilling and verify cleanup

Run `goldenhoop pool retire ID`. Wait until `retired_at` is present and `ready`, `starting` and `collecting` are zero. Delete each sandbox you claimed when done with it. The lifetime count `claimed` stays available for inspection.

OpenSandbox's [pool controller](https://github.com/opensandbox-group/OpenSandbox/blob/main/docs/architecture/control-plane/operator.md)
separates ready capacity from starting workloads and defaults to replacing
used Pods. Kubernetes Agent Sandbox [checks persisted assignment before
cold creation](https://github.com/kubernetes-sigs/agent-sandbox/pull/2010)
to avoid a duplicate after warm adoption. GoldenHoop claims only a
recorded ready instance and requires an observation from the current
worker. It records assignment in the same transaction that makes the
sandbox public.

The [kind and PostgreSQL evidence](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m5-kubernetes-public-warm-pool-kind.json)
records original Pod recovery, repeated and concurrent claims, isolation
between successive workspaces, and collection of each original runtime.
