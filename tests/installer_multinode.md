# Multi-node installer acceptance

This guest contract tests menu `6 → 2` on the target of a prepared two-node
cluster. It uses the same file transfer, execution, same-version repair and
collection checks as the online installer contract. It is not a provisioning
tool for an existing user cluster.

The existing `Offline installer / multinode / 24.04` job restores the exact
installer, release archive and K3s dependency bundle by producer ID. It uses
the same signed Noble image as the K3s-only test, with one disk overlay, UEFI
state and NoCloud seed per guest. The owner starts both QEMU processes in a new
network namespace containing only a bridge and its taps. K3s `host-gw`
requires this shared [private layer-2 network](https://docs.k3s.io/networking/basic-network-options).
There is no uplink to the runner's network. The target uses menu `4 → 6 → 4`
and the peer uses menu `11` to select the same package's pinned K3s binary,
air-gap images and runsc without Internet access. A short-lived [agent bootstrap token](https://docs.k3s.io/cli/token#bootstrap)
and bound join file travel over SSH with separately pinned guest host keys;
the secret is absent from boot media, reports, service arguments and logs.
The controller checks the peer's machine identity, address, Ready state and
Node UID, then revokes the token. The test restarts the agent after revocation
and requires the same Node UID to become Ready again. It then verifies that a
PDB blocks eviction without changing the original Pod UID, permits eviction
after the policy changes, and confirms scheduling can resume. The token can be
reused until revocation or expiration; the test does not claim strict single use.

After both nodes are Ready the guest helper creates a one-container Pod on
the peer using a local image from the pinned K3s pack. It keeps a fresh 32-byte
hex marker in `/tmp/gh-peer-nonce`. The contract observes the actual
kube-system, Node, namespace and Pod UIDs. For an independently prepared
fixture, build this descriptor from those same observations, hash the marker
without a trailing newline and put the result in a root-only file on the target.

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

The guest observes sandbox and trial installation cleanup while the original
peer is still serving. It then deletes the fixture-owned witness namespace by
UID, drains the peer, transfers an authenticated retirement request and receipt,
and requires the peer agent to stop before the controller deletes the recorded
Node UID. The controller and seed installation must remain healthy. The owner
then powers off both guests, checks the QEMU
processes exited, removes their private network and reads the three JSON
receipts from the stopped disks. The `offline-vm.json` owner receipt is the
pass condition: it binds the raw guest hashes, source, input digests, artifact
IDs, run and attempt to observed network and disk cleanup. The guest's
`fixture_teardown: awaiting_owner_receipt` does not itself establish a pass.
