# Warm sandbox pools

A pool keeps 1–8 idle sandboxes running from one immutable template. A
claim exposes one ready instance to the public API. It keeps the same
sandbox ID, create operation, native Pod, and absolute expiry. The pool
replenishes with a fresh sandbox; a claimed instance never returns to
inventory. Terminate it through the ordinary sandbox API, or let its
original deadline collect it.

The `kubernetes-gvisor` profile exposes `warm_pool` when the configured
worker passes its guarded runtime readiness probe. The template requires
the administrator's approved Agent digest and native resource limits. It
uses the profile's default network and cannot include volumes or a child
budget. A claim has no request-specific launch configuration.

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

For demand-based sizing, set `template.metadata["goldenhoop.pool.min_idle"]`
to a decimal string from 1 through `idle_replicas`. The worker adds one
standby per claim in the preceding 60 seconds up to `idle_replicas` and
retires the oldest excess unclaimed slots first. Omit the key for fixed sizing.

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
