# Network and credential enforcement

[Architecture overview](../design.md) · [简体中文](network.zh-CN.md)

## Follow a credentialed request

The native desktop has a separate opt-in path. The worker reads administrator grants from
`GOLDENHOOP_DESKTOP_NETWORK` and opens generation-fenced GHP1 channels over vsock.
The guest shares one loopback SOCKS listener while channels are attached. The worker
matches the requested host and port against pinned endpoints and rechecks ownership.
Removing a grant drops live channels. The snapshot barrier closes them before freeze.
See [Agent workspaces](../agent-workspaces.md) for configuration.

Direct boots of the operator-pinned desktop image set a per-user limit of 32 user
namespaces for Chromium's sandbox. The desktop guest permits V8 to reserve sparse
virtual address ranges. Firecracker and the host cgroup enforce the physical memory
budget of 512 MiB by default. Guest PID limits and `no_new_privs` apply to the
browser. Other guest boots keep the user namespace limit at zero.

Consider a protected **Docker** sandbox allowed to call an HTTPS reports service. A network rule can make that service reachable. A credential binding can authorize adding a header to a particular request. These are separate decisions: adding a binding alone cannot grant connectivity. This path requires the installed profile to advertise the relevant capabilities; it is not the default network of every sandbox.

[![The workload makes a request without the upstream secret. Trusted packet and DNS enforcement checks reachability; the broker verifies the request identity and binding before forwarding to the upstream.](../site/egress-boundary.svg)](../site/egress-boundary.svg)

[Open the full-size trust-boundary diagram](../site/egress-boundary.svg)

1. **Before traffic.** The worker binds a protected endpoint to its original runtime identity. Desired policy is an instruction; the controller's [native readback](../../crates/egress/src/policy_readback.rs) is evidence of installed rules. Startup or recovery must not admit a workload on a stale revision or another endpoint.
2. **When a name resolves.** The [DNS leases](../../crates/egress/src/dns/leases.rs) track grants by source, record type and expiry. A name-based allowance requires the matching packet grant. If two names resolve to one address, retiring one name does not transfer or extend its authorization through the other.
3. **When the request reaches the broker.** [Credential ingress](../../crates/egress/src/credential_runtime.rs) establishes connection identity outside the workload. The [broker](../../crates/credentials/src/broker.rs) checks the original destination, scheme, host, port, method and path against the binding. The submitted headers cannot select a sandbox. After any credential exchange, authorization is checked again before forwarding.
4. **When reading an audit trail.** `DispatchIntent` records permission to attempt upstream I/O; `UpstreamResponded` records that headers arrived; `BodyCompleted` records the end of the body. `DeliveryUnknown` cannot establish whether the receiver acted. Inspect the request's binding and policy revision alongside that outcome, without logging the credential.

For operator configuration, see [network policy](../network-policy.md) and
[credential bindings](../credentials.md). The implementation is split between
the [policy compiler](../../crates/policy), [egress controller](../../crates/egress),
[credential store](../../crates/credentials) and [Docker driver](../../crates/docker).

## Policy, DNS and applied state

- With no administrator configuration, Docker sandboxes have no network
  and do not offer policy or credential injection. With protected networking
  configured, the worker must prove actual policy and cleanup before
  publishing support. It must not fall back to an unprotected allocation.
- Canonicalize and bound user policy independently of applying it. Effective
  policy combines the sandbox policy, every ancestor and the immutable
  administrator floor. User rules cannot open protected host or control
  addresses or change the operator's limits.
- A DNS answer must not authorize an address before the packet layer
  acknowledges the matching source grant. Replacing the controller does not
  extend sandbox expiry. It quarantines the endpoint and rebuilds [DNS
  grant state](../../crates/egress/src/manager/resolver.rs) rather than inheriting
  a previous process's in-memory grants. Overlapping name grants must not renew a revoked
  source. IP reachability alone does not establish a TLS or HTTP origin.
- Desired revision, applied revision and original native identity are
  separate. An update, tightening or revocation is complete only after
  observed enforcement and affected-flow handling. A worker interruption
  leaves known enforcement or quarantine. Unknown is an observation, never
  a successful acknowledgement.

## Network ownership and recovery

The trusted controller owns only its installation's network resources.
The tested Docker path runs enforcement outside the workload in the
engine's Linux network namespace. It scopes source validation, host input
and forwarding to the owned bridge. Check both L2 and routed traffic,
including IPv4, IPv6, DNS and original endpoint ownership. Do not change
Docker's firewall rules or reuse an unrelated same-name resource. Packet
enforcement should remain effective without the application proxy.

Quarantine and install policy before admitting workloads. Bind controller,
bridge, endpoint and runtime generations to authenticated ownership records.
Replacement must observe the original state before accepting or releasing
authority. Bound setup, lease sampling and collection by actual identities
and deadlines; expired readiness cannot be reconstructed from metadata.

## Credentials and authentication

The canonical scheme, host and port must match. Each [binding](../../crates/credentials/src/binding.rs)
has a set of allowed methods and a path prefix matched on segment boundaries:
`/reports` can include `/reports/daily`, but not `/reports-old`. The query is not part of that prefix. The
workload's headers cannot choose identity or authority. Recheck the current
binding and policy after asynchronous exchange. Redirects, ambiguous origins
and unmatched requests must not receive a credential. Keep provider secrets,
API keys, the vault key and private CA material out of workloads, logs and
artifacts. The sandbox receives only the public trust certificate when required.
The upstream is trusted with the injected value: the broker neither follows
redirects nor scrubs response bodies, so the receiver must not echo credentials.

Keep bootstrap administration separate from scoped and revocable API keys.
Check the action and resource for every request, including retained reads,
streams and interactive controls. A grant on a source sandbox does not
authorize creating or operating an independent target.
Audit actor, target, intended revision and actual outcome without recording
secret inputs or injected values. Report revocation intent separately from
applied revocation and effective cleanup.

## Verification

See the [CI verification guide](verification.md#read-a-pr-check) for the
network cases selected by PR changes. Use the
[Ethernet fixture](../../tests/ethernet_contract.py) for a local boundary test.
Confirm a live positive control, actual policy denial and the
absence of owned resources after cleanup. The credential deployment probe
separately requires HTTP and TLS success from a normal workload UID against
the approved receiver, followed by confirmed collection. Packet prerequisites
and readiness metadata cannot establish enforcement.
See [retained M3 acceptance](verification.md#retained-acceptance-by-milestone).
