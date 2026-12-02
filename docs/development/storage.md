# Storage, snapshots and templates

For public behavior and examples, see [artifacts](../artifacts.md),
[managed volumes](../managed-volumes.md), [snapshots](../public-snapshot-api.md)
and [templates](../template-management.md).

## Artifact and volume ownership

Durable content metadata and the provider's actual content are separate.
A successful capture requires an exact source and verified output. A read
or retry identifies the original content; a release must verify the
provider object's absence and active references before marking it collected.
A temporary outage does not prove disappearance.

Volume formatting is isolated from the workload and from existing backing
files. Only an authenticated producer may publish the expected format and
digest. Preserve identity, data and read-only semantics across worker loss.
A subsequent VM generation cannot adopt or release a previous generation's
private mount or attachment leases. Confirm mount removal and backing
reclamation separately. See [Kubernetes CSI volumes](../kubernetes-managed-volumes.md)
for the claim, provider and reclaim-policy contract.

## Snapshots and independent disks

Capture requires current source authority and an observation of the
original generation. Respect filesystem barriers and the distinction
between rootfs, volume and memory state. Immutable content carries format
and digest metadata; publishing readiness requires inspected content,
not the producer's assertion alone. Restore and cold boot allocate
independent writable disks with their own identities. Uncertain dispatch
retains the original operation and must be settled before a retry can
allocate another target.

Source deletion, retained readers and template references have separate
lifetimes. Collection must fence new references and wait for existing
references to close. Interrupted conversion, inspection and materialization
reconcile the original producer and its owned outputs. See [image preparation](../image-preparation.md)
for the converter workflow and [Firecracker lifecycle](firecracker.md) for
guest quiescence and VM recovery.

## Template publication and startup

Pin immutable catalog versions to the exact snapshot content and runtime
constraints. Allocation holds those pins during create; removing or changing
the catalog must not silently select newer content or free content still in
use. An allocation replay reuses its original operation and runtime identity.

Startup state and retained memory require authentication of original
generation and captured task state, plus the correct running/paused state
before opening admission. A successful version publication alone proves
neither boot nor startup completion. Run the affected real runtime
fixtures and verify owned object and generation collection.
