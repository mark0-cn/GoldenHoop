# Network and credential enforcement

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
  acknowledges the matching source grant. Lease lifetime and expiry survive
  controller replacement. Overlapping name grants must not renew a revoked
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

Bind credentials to one canonical scheme, host, port, method and path; the
workload's headers cannot choose identity or authority. Recheck the current
binding and policy after asynchronous exchange. Redirects, ambiguous origins
and unmatched requests must not receive a credential. Keep provider secrets,
API keys, the vault key and private CA material out of workloads, logs and
artifacts. The sandbox sees only the public trust certificate when required.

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
