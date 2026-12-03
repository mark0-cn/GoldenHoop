# Storage, snapshots and templates

[Architecture overview](../design.md) · [简体中文](storage.zh-CN.md)

Suppose a job writes `/workspace/result.json`, captures it as an artifact, then deletes its sandbox. The next download is served from verified artifact bytes, even though the process and its workspace are gone. A VM checkpoint has a different contract: another sandbox can still depend on it. Before changing a delete path, work out which identity owns the bytes and which observation can release them.

## Artifact and volume ownership

| Resource | Identity to follow | What survives |
| --- | --- | --- |
| Workspace file | Sandbox and relative workspace path | Ordinary workspace files belong to the sandbox. An artifact is a separate copy, not a durable link to that path. |
| Artifact | Installation namespace and artifact UUID; stored size and SHA-256 | Source deletion does not delete the object. An explicit artifact deletion targets the generated key, not the source file. |
| Managed volume | Volume ID, backing identity and attachment to a specific sandbox generation | Detaching a mount and reclaiming its backing are separate observations. A new VM generation cannot release the old one's lease. |
| Snapshot / template | Capture identity and source handle; references held by restores and template versions | Immutable captured content can be shared. A restored writable disk belongs to its target, not to the snapshot. |

### If the worker stops during an upload

[![After a restart the worker checks the prepared object first. Matching bytes can be published; a missing object requires rechecking the original source; an unavailable provider must be retried.](../site/artifact-recovery.svg)](../site/artifact-recovery.svg)

[Open the artifact recovery diagram at full size](../site/artifact-recovery.svg)

1. **Reserve identity.** In one [store transaction](../../crates/store/src/artifacts.rs), `create_artifact` admits work, reserves the idempotency key and inserts the artifact and its capture operation. At this point no object need exist.
2. **Prepare before writing.** The [worker](../../crates/control/src/worker/artifacts.rs) reads the authorized source and records its size and digest via `prepare_artifact`. The [provider adapter](../../crates/artifacts/src/lib.rs) creates the generated key only if absent and reads it back. An existing key is acceptable only when the bytes match.
3. **Recover the gap.** If the worker dies after PUT but before committing availability, its successor tries the prepared object first. Matching bytes complete the original operation without the source. Confirmed absence leads back to the source: wait if paused, fail if expired, reject changed bytes. A transport error doesn't authorize reading a new version or allocating another ID.
4. **Collect separately.** Deletion must be followed by a fresh HEAD reporting absence. If a late object appears for a deleted or failed record, the sweeper reopens cleanup and removes it; the artifact does not become readable again.

For a mounted volume follow the [attachment records](../../crates/store/src/volumes/attachments.rs). Native Firecracker disk formatting runs outside the workload; only the authorized producer can publish the expected format and digest. The [Kubernetes CSI path](../kubernetes-managed-volumes.md) verifies the claim and backing volume identities, capacity, access mode and reclaim policy; it does not hash the contents of a PVC.

## Snapshots and independent disks

Capture requires current source authority and an observation of the
original generation. Respect filesystem barriers and the distinction
between rootfs, volume and memory state. Immutable content carries format
and digest metadata; publishing readiness requires inspected content,
not the producer's assertion alone. Restore and cold boot allocate
independent writable disks with their own identities. Uncertain dispatch
retains the original operation and must be settled before a retry can
allocate another target.

For a delete that is refused, start at [`delete_snapshot`](../../crates/store/src/snapshots/collection.rs). In its write transaction, [`require_unreferenced`](../../crates/store/src/restorations.rs) checks rootfs, template and restoration references. An undispatched snapshot with no content can complete immediately. A dispatched capture may need the original source released; memory-and-disk collection also checks source collection. The worker rechecks references when it begins collection. A timed-out runtime call cannot mark the snapshot collected. The artifact adapter's HEAD rule above must not be transplanted into this path.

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

Follow [version publication](../../crates/store/src/templates/publication.rs) for a rejected pin and [startup dispatch](../../crates/store/src/templates/startups/dispatch.rs) for a version that published but did not start. To verify a change, use the [artifact contract](../../tests/artifact_contract.py) for provider behavior, the [public API fixture](../../tests/api_contract.py) for capture across worker loss, and the [template pins fixture](../../tests/firecracker_template_pins_contract.py) for content held by a published version. Setup and required hosts are in the [verification guide](verification.md).
