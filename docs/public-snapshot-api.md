# Capture a sandbox snapshot

<a name="public-snapshots-and-durable-deletion"></a>

[简体中文](public-snapshot-api.zh-CN.md) · [Hibernate a desktop](desktop.md#resume) · [Keep a single file](artifacts.md)

Suppose you want to run two tests against the same prepared workspace. A `rootfs` snapshot lets each test boot with its own writable copy of the files. Neither test inherits a running command. If you need to continue a command from the instruction where it stopped, use a [memory-and-disk snapshot](public-snapshot-restoration.md) instead. That choice changes what happens to the original sandbox.

| What you need to keep | Snapshot kind | What a restore gives you |
| --- | --- | --- |
| Files on the root disk | `rootfs` | A fresh boot with an independent writable disk. You can start several targets from one ready capture, subject to capacity. |
| Data on attached managed volumes | `volumes` | New volume IDs on a new target, with the captured mount names, capacities and read-only settings. Leave `target.volumes` empty; the service assigns the copies. See [managed volumes](managed-volumes.md). |
| RAM, disk and running commands | `memory_and_disk` | One continuation on a new sandbox. Capture holds the source; you must collect it before restoring. |

If all you want is to download a result after a sandbox ends, [capture the file as an artifact](artifacts.md). You won't need to provision another sandbox to read it.

The example requires a Firecracker server that supports snapshots. Check the available capabilities below before you [create a copy](#clients-and-cli).

## Check the source

Run `goldenhoop profiles` against the service you will use. Look for `local-firecracker`, `availability: available` and the capability for your kind: `rootfs_snapshot`, `volume_snapshot` or `memory_snapshot`. Volume capture also needs `managed_volumes` and an attached managed volume. On a VM booted with managed data volumes, the native backend refuses rootfs and memory capture: it cannot checkpoint them together with the data volumes. These features have separate [runtime probes](runtime-capabilities.md); seeing one doesn't enable the others. The Docker quickstart profile doesn't offer snapshots.

Use a running source that allows the selected capability. Capture won't silently discard an active session, code context or isolated child. A command that is still being dispatched or cancelled can also prevent capture; let that operation settle before retrying.

<a name="clients-and-cli"></a>

## Copy a workspace and check the result

Use a disposable Firecracker sandbox without attached volumes for this example; you will delete both the source and the copy at the end. Set `SOURCE` to its ID and `SPEC` to the JSON request originally used to create it. The request must contain the installation's image reference, not a sandbox record returned by `get`. See the [Firecracker installation guide](firecracker-installation.md) for the image and host requirements. You need the configured CLI, `jq`, and a token with read and write access to all resources to complete the restore. Run the blocks in the same shell.

Write a different marker on each run. Writing it to the source before capture lets you verify later that the target booted from this snapshot.

```bash
set -eu
: "${SOURCE:?set SOURCE to the disposable sandbox ID}"
: "${SPEC:?set SPEC to its saved CreateSandbox JSON file}"
demo=$(mktemp -d)
run=${demo##*/}
printf '%s\n' "$run" > "$demo/marker"
goldenhoop file-put "$SOURCE" "$demo/marker" "$run.txt"

goldenhoop snapshots create "$SOURCE" --kind rootfs \
  --idempotency-key "capture-$run" > "$demo/snapshot.json"
snapshot=$(jq -er 'select(.state == "ready") | .id' "$demo/snapshot.json")
```

The CLI waits for capture by default. It prints the snapshot and operation IDs to stderr before waiting, then writes the ready snapshot as JSON to stdout. If the wait times out, see [Recover an interrupted request](#recover-an-interrupted-request) before starting again.

Wrap the original creation request in `target` and restore. The CLI waits for the new sandbox to be running. Read back the file through the **target** ID; `cmp` should exit successfully without printing anything.

```bash
jq '{target: .}' "$SPEC" > "$demo/restore.json"
goldenhoop snapshots restore "$snapshot" --request "$demo/restore.json" \
  --idempotency-key "restore-$run" > "$demo/target.json"
target=$(jq -er 'select(.sandbox.state == "running") | .sandbox.id' "$demo/target.json")
goldenhoop file-get "$target" "$run.txt" "$demo/from-target"
cmp "$demo/marker" "$demo/from-target"
```

For another independent target, submit the same restore request with a **new** key while the snapshot is ready. For a retry of the first restore, keep its original key. Only the former allocates another sandbox.

<a name="source-safe-deletion"></a>

## Delete the snapshot without losing the copy

Once the target has its own root disk, deleting this snapshot does not delete that disk or the source. You can check this directly: remove the snapshot, read the marker from the target again, then delete the two sandboxes created for the exercise.

```bash
goldenhoop snapshots delete "$snapshot" --idempotency-key "drop-$run"
goldenhoop file-get "$target" "$run.txt" "$demo/after-delete"
cmp "$demo/marker" "$demo/after-delete"

goldenhoop delete "$target" --idempotency-key "stop-target-$run"
goldenhoop delete "$SOURCE" --idempotency-key "stop-source-$run"
rm -- "$demo/marker" "$demo/snapshot.json" "$demo/restore.json" \
  "$demo/target.json" "$demo/from-target" "$demo/after-delete"
rmdir -- "$demo"
```

For a volume restore, the copied volumes also have an independent lifetime: collect the target to release its mounts, then delete the new volumes if you no longer need them. A memory restore is different: its target still uses the snapshot backing. [Collect the target first](public-snapshot-restoration.md#release-the-target-and-its-backing). A pending disk copy or a [published template](template-management.md) may also hold a reference. Follow the holder instead of retrying deletion with a new key.

<a name="verification-boundary"></a>

## Recover an interrupted request

Lost the capture or restore response? Repeat the same command with the same source or snapshot, request body and `--idempotency-key`, even if the worker has since restarted. The server looks up the original admission first. A changed request under the same key conflicts. If you still have the operation ID, `goldenhoop operation ID` reads its status without submitting work. `--no-wait` returns the accepted operation immediately.

After deletion, `snapshots get` can still return a record: `state: collected` and `cleanup: complete` mean the snapshot content has been released. The ID and manifest may remain so old requests can be recognized. A failed operation, `cleanup: unknown` or a lost connection does not establish that content was removed.

<a name="routes-and-source-authorization"></a>

## HTTP and SDK reference

| Action | HTTP request | Which sandbox authorizes it |
| --- | --- | --- |
| Capture | `POST /v1/sandboxes/{source}/snapshots` with `{"kind":"rootfs"}` | Write on the source |
| Inspect or list | `GET /v1/snapshots/{id}` or `GET /v1/snapshots?sandbox_id={source}` | Read on the source; an unfiltered list requires an all-resource grant |
| Restore | `POST /v1/snapshots/{id}/restore` with `{"target": …}` | All-resource Write, including retries |
| Read the restore result | `GET /v1/sandboxes/{target}/restoration` | Read on the target |
| Delete captured content | `DELETE /v1/snapshots/{id}` | Write on the source |
| Follow an operation | `GET /v1/operations/{id}` | Read on the source for capture/deletion, on the target for restore |

Capture, restore and delete require an `Idempotency-Key` header and return HTTP 202 on admission. List pages take `limit` (1–1000, default 100); use the returned `next_cursor` as `after` until it is null. A sandbox-scoped token must include its authorized `sandbox_id` when listing.

The [Rust and Python clients](clients.md) expose `create_snapshot`, `snapshot`, `list_snapshots`, `restore_snapshot`, `snapshot_restoration` and `delete_snapshot`. For JSON field definitions, look up `CreateSnapshot` or `SnapshotRestored` in the [OpenAPI components](../spec/domain.openapi.json). The snapshot routes are listed above.
