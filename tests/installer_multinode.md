# Multi-node installer acceptance

This guest contract tests menu `6 → 2` on the target of a prepared two-node
cluster. It uses the same file transfer, execution, same-version repair and
collection checks as the online installer contract. It is not a provisioning
tool for an existing user cluster.

The fixture owner must prepare two disposable Ubuntu 24.04 x86-64 guests with
distinct machine IDs, addresses and hostnames. Keep their control network
private. The K3s `host-gw` backend in the seed installer requires a shared
layer-2 network, as described in the
[K3s network options](https://docs.k3s.io/networking/basic-network-options).
Use the same pinned K3s release on both guests. Run the seed `6 → 1` install
on the target, join the peer as an agent, and wait for both Nodes to become
Ready. For the cached online path, restrict package and image downloads to the
fixture. Use a private per-run join credential; leave it out of reports and logs.

On the peer, have the fixture owner start a Pod with one container from a
pinned image. Pin the witness to the peer, write a fresh 32-character lowercase
hex marker to `/tmp/gh-peer-nonce` and keep the process alive through the check.
Create the descriptor below from the actual kube-system, Node, namespace and
Pod UIDs reported by the fixture; do not use stable placeholders. Hash the
marker bytes without a trailing newline. Place the descriptor in a root-only
file on the target.

```json
{
  "cluster_uid": "<kube-system namespace UID>",
  "seed_namespace": "<target seed installation namespace>",
  "target": {"name": "<target node name>", "uid": "<target Node UID>"},
  "peer": {
    "name": "<peer node name>",
    "uid": "<peer Node UID>",
    "namespace": "<peer probe namespace>",
    "namespace_uid": "<peer probe namespace UID>",
    "pod": "<peer probe Pod name>",
    "pod_uid": "<peer probe Pod UID>",
    "marker_sha256": "<SHA-256 of marker bytes>"
  }
}
```

Run on the prepared target in the owned, GitHub-hosted fixture. Restore the
matching `installer-bootstrap-cluster` files by producer ID and digest before
launching. When copying the test off the checkout, use the module's declared
`SOURCES` together. Leave `GITHUB_SHA` set to the tested GitHub merge SHA.

```sh
/usr/bin/python3 -IB tests/installer_multinode_contract.py "$assets" "$fixture" "$guest_report"
```

The report requires the exact machine identity refusal before user confirmation
for the peer target and checks that the request created no installation state.
The positive route requires the RuntimeClass hostname selector, the actual
Pod's node and the local containerd CRI entry to agree on placement and
gVisor. Public and native cleanup must complete. The script then stops the
trial's own units and deletes only its UID-matched namespaces and RuntimeClass
while K3s keeps running. The peer must retain its original Pod/container
identity, restart count and readable marker.

The guest can observe its sandbox cleanup while the neighbor is still serving.
The fixture owner must then confirm its separate teardown of both owned
guests and temporary inputs. The guest report deliberately says
`fixture_teardown: awaiting_owner_receipt`; it alone does not prove the
two-node acceptance passed. Keep the run, attempt, artifact and input hashes
with both receipts. No workflow calls this contract until a fixture can
provide those observations.
