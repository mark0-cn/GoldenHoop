# Continue a running command in a new sandbox

<a name="public-memory-continuation"></a>

[简体中文](public-snapshot-restoration.zh-CN.md) · [Hibernate a desktop](desktop.md#resume) · [Copy a disk](public-snapshot-api.md)

A command has already written part of its output. Starting it again would repeat that work. A `memory_and_disk` snapshot can move the running command to a new Firecracker sandbox with its memory and disk intact. The source stops accepting normal work after capture; there is never a point where you can run both copies. If you want two independent workspaces, use [rootfs snapshots](public-snapshot-api.md) instead.

**Normal resume has one target. Administrators can create independent copies before resuming.** Prepare the restore configuration before deleting the source sandbox. Once restored, use the new execution ID to read further output.

The [public KVM test](../tests/firecracker_memory_public_contract.py) shows what “continue” means: a process generates a random value in RAM, appends `once` to a file, prints the value and waits. After restoration it prints `resumed:` with the **same** value. The file still contains just `once`. A fresh boot or rerun could not give both results.

<a name="requests-and-durable-identity"></a>
<a name="clients"></a>

## Capture the command and release its source

Use a running, disposable `local-firecracker` sandbox with no managed data volumes attached. The native backend cannot checkpoint RAM and separate data volumes together. Check `goldenhoop profiles` for `available` and `memory_snapshot`. This capability is enabled only after a [local continuation and cleanup probe](development/firecracker.md#memory-restoration-and-collection). The backend supports the configured guest image and compatible [prepared images](../tests/firecracker_memory_prepared_contract.py); the target needs the same source image and compatible host, guest and VMM configuration.

Before starting, save the sandbox ID in `SOURCE`, the path to its original `CreateSandbox` JSON in `SPEC` and, to follow a particular command, its execution ID in `OLD_EXEC`. Confirm `goldenhoop execution "$OLD_EXEC"` shows `running` with a `started_at` value. Pending starts and cancellations must settle before capture. Use the configured CLI, `jq` and a token that can read and write all resources. Run the commands in one shell.

Prepare the restore request **before deleting the source**. Copy its profile, image, resource limits and feature ceiling. The target uses the default deny network policy, cannot reserve a child budget, and can have a new TTL and metadata. The example changes only the TTL to ten minutes.

```bash
set -eu
: "${SOURCE:?set SOURCE to the sandbox to move}"
: "${SPEC:?set SPEC to its saved CreateSandbox JSON file}"
move_dir=$(mktemp -d)
move_id=${move_dir##*/}
jq '{target: (. + {ttl_seconds: 600})}' "$SPEC" > "$move_dir/restore.json"
goldenhoop snapshots create "$SOURCE" --kind memory_and_disk \
  --idempotency-key "capture-$move_id" > "$move_dir/snapshot.json"
snapshot=$(jq -er 'select(.state == "ready") | .id' "$move_dir/snapshot.json")

goldenhoop delete "$SOURCE" --idempotency-key "stop-source-$move_id"
goldenhoop get "$SOURCE" | jq -e '.cleanup == "complete"'
```

Do this only when you intend to give up the original sandbox. Capture holds its workload so the same command cannot advance on two VMs. A `ready` snapshot alone is therefore not enough: trying to restore while the source is still live returns `invalid_state`. Deleting the source doesn't delete the snapshot. Continue only after source cleanup is `complete`.

## Create independent memory copies

For a hibernated desktop, open **Snapshots → Create memory copies** before resuming. Each copy gets a new desktop and a writable disk. The original stays hibernated. For an offline Firecracker command sandbox, finish source cleanup first. Confirm that it is safe to repeat the work. Each copy inherits process memory, including application secrets, random values, logged-in sessions and queued work. Use only trusted snapshots without network access, managed volumes, injected credentials, child reservations or GPUs.

An administrator can submit two copies with the CLI. Use a unique key per copy and keep that key for retries.

```bash
for copy in first second; do
  goldenhoop snapshots fork-memory "$snapshot" --acknowledge-private-state \
    --ttl-seconds 600 --idempotency-key "experiment-17-$copy"
done
```

The API is `POST /v1/snapshots/{id}/fork` with `{"acknowledge_private_state":true,"ttl_seconds":600}` and an `Idempotency-Key` header. Python and Rust provide `fork_memory`, TypeScript provides `forkMemory`. Wait for each operation to succeed and check its own sandbox ID. Collect all targets before deleting the snapshot. Each copy consumes quota. The native store accepts up to 64 distinct fork claims over the snapshot's lifetime.

Firecracker faults in guest memory from a private file mapping. Live siblings can share verified immutable pages. Writes become private. Verification still reads the snapshot before launch and the first restore prepares the backing file. Plan for disk I/O and the full memory limit of every active copy.

## Restore once and find the new execution ID

```bash
goldenhoop snapshots restore "$snapshot" --request "$move_dir/restore.json" \
  --idempotency-key "restore-$move_id" > "$move_dir/target.json"
target=$(jq -er 'select(.sandbox.state == "running") | .sandbox.id' "$move_dir/target.json")
goldenhoop snapshots restoration "$target" | jq '.executions[] | {
  old: .source_execution_id, new: .execution.id, state: .execution.state
}'
```

The restore operation belongs to the new sandbox. Its success means GoldenHoop saw the target running and checked the retained executions against the guest. The command itself can still be running, fail later, or need input. If you expected a specific command, find its old ID in `executions`; don't assume the first entry belongs to it.

If the call times out, repeat it with the **same snapshot, request file and key**. It returns the original target and operation, even after a worker restart. A different body under that key conflicts. A new restore key cannot create a second ordinary continuation, even if the first restore failed or the target has since been removed. If you already know the target ID, `goldenhoop snapshots restoration "$target"` reads the binding directly.

Restore creates a resource outside the source sandbox's grant, so even an exact retry requires Write on all resources. Once the target exists, a token scoped to it can inspect its state and read its events with Read permission; cancelling a retained command needs Execute on the target. A source-only token cannot follow or cancel the new execution.

<a name="retained-execution-and-events"></a>

## Where does the output resume?

```bash
new_exec=$(jq -er --arg old "$OLD_EXEC" \
  '.executions[] | select(.source_execution_id == $old) | .execution.id' "$move_dir/target.json")
goldenhoop execution "$new_exec"
printf 'Authorization: Bearer %s\n' "$GOLDENHOOP_API_TOKEN" |
  curl --fail --silent --show-error --no-buffer --noproxy '*' --header @- \
    "${GOLDENHOOP_ENDPOINT%/}/v1/executions/$new_exec/events?after=0"
```

Start at `after=0` for the **new execution**. Its first public event is numbered 1; the contents continue after the guest cursor recorded at capture. Output already persisted under the old ID remains there. Read it from the source execution if your client hadn't consumed it. Passing the old stream's `Last-Event-ID` to the new stream is an error. If the new connection drops, reconnect with its own last sequence number; don't submit the command again.

A stream closing does not tell you how the process exited. Look for its `completed` event and inspect the new execution's terminal state and exit code. A retained command may have a `started_at` earlier than the new sandbox's creation time: it started in the original guest. If a retained process cannot be found during restore, the operation fails; the worker doesn't start a replacement command.

<a name="authorization-and-collection"></a>

## Release the target and its backing

The running target still uses the snapshot's memory backing. Deleting the snapshot while it is in use is refused. When you are done with this workload, collect the target **first**, then the snapshot:

```bash
goldenhoop delete "$target" --idempotency-key "stop-target-$move_id"
goldenhoop snapshots delete "$snapshot" --idempotency-key "drop-$move_id"
goldenhoop snapshots get "$snapshot" | jq -e '.state == "collected" and .cleanup == "complete"'
rm -- "$move_dir/restore.json" "$move_dir/snapshot.json" "$move_dir/target.json"
rmdir -- "$move_dir"
```

After an interruption, keep the target ID, snapshot ID and keys. A failed restore or a disconnected delete is not a cleanup receipt. Inspect the original resources and operations: don't assume the VM or backing objects are gone while cleanup is `pending` or `unknown`. The snapshot's public history can remain readable after its content is collected.

<a name="acceptance-boundary"></a>

The [storage architecture](development/storage.md#snapshots-and-independent-disks) explains how the worker tracks references. The [verification guide](development/verification.md#retained-acceptance-by-milestone) links the KVM runs that exercise these paths. Check the capability on the host where you intend to run the workload.
