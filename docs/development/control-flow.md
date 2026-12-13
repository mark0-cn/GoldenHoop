# Sandbox lifecycle, command output and recovery

[简体中文](control-flow.zh-CN.md) · [Architecture overview](../design.md)

Suppose the SDK loses its connection halfway through `/bin/cat /workspace/hello.txt`. Creating another sandbox or sending a new command could repeat work that already happened. Three IDs let the caller recover instead: the **sandbox ID** identifies the workspace, the **operation ID** tracks a lifecycle request, and the **execution ID** identifies the command and its event stream. Each has a different completion condition.

## From create to confirmed removal

[![Six checkpoints show how desired_state, state and cleanup change from creating a sandbox through pausing and deleting it.](../site/sandbox-lifecycle.svg)](../site/sandbox-lifecycle.svg)

[Open the lifecycle diagram at full size (SVG)](../site/sandbox-lifecycle.svg)

The diagram follows a successful deletion of a paused sandbox. At checkpoint 04, `desired_state: terminated` and `state: paused` are both correct: the API accepted the request, but the worker has not yet removed the runtime. Read the three fields separately:

- **`desired_state`** is the persisted instruction. The API can change it while an earlier runtime inspection is in flight. A worker observation must preserve a concurrent termination request and the original `expires_at`.
- **`state`** records progress and observations. In the ordinary local path the sequence is `pending → starting → running`; a backend that requires a later readiness observation stays at `starting` after create returns a handle. Pause and resume pass through `pausing` and `resuming`. The [transition function](../../crates/core/src/lib.rs) lists the permitted edges, including paths through `unknown`.
- **`cleanup`** tracks the resources charged to this sandbox. Even a healthy running sandbox has `cleanup: pending`. A failure may be final for the workload and still leave cleanup pending or unknown. Quota accounting selects sandboxes whose cleanup is not complete.

**Where the transaction ends.** For an ordinary root sandbox, [`create_root`](../../crates/store/src/lifecycle.rs) reserves an idempotency key against the request fingerprint, checks the resource budget and records the sandbox, absolute expiry, create operation and any volume mount plans in one transaction. The [HTTP handler](../../crates/control/src/api.rs) returns 202 and both IDs. If the reply was lost, repeating the same request and key retrieves those IDs; reusing the key for different content conflicts. This transaction never creates the actual container, Pod or VM.

**Where the runtime enters.** [`Worker::run`](../../crates/control/src/worker/scheduler.rs) takes a concurrency permit and a per-sandbox lock before scheduling [`reconcile`](../../crates/control/src/worker/lifecycle.rs). Reconciliation uses the driver selected by the sandbox's profile and the stored handle, or asks that driver to recover the handle by sandbox ID. A sandbox previously observed running is never recreated to make its record look healthy. If the original runtime has disappeared, the worker checks termination or expiry before classifying the loss. A never-running sandbox can resume provisioning only through its backend's startup and discovery rules.

**Why deletion can outlive a request.** `DELETE /v1/sandboxes/{id}` records intent. The worker resolves outstanding creates, removes the identified runtime (or asks its backend to handle an unopened resource), settles attached mounts, children and network resources as applicable, and records cleanup. Unconfirmed removal remains work for a later pass. A normal deletion ends at `terminated / complete`; a failed workload can end at `failed / complete`. The store scans unfinished operations too: if a worker crashes after recording cleanup but before settling the delete operation, its successor can finish that operation without starting a new workload.

## How pending work wakes the scheduler

After committing a request the API wakes the scheduler through an authenticated local call for SQLite or a PostgreSQL notification. The scheduler reads bounded ID pages from the committed tables. Separate queues handle cleanup, commands, lifecycle operations, inspections and artifacts. Completing a task releases capacity immediately. Indexed catch-up scans continue from the last visited ID if notifications coalesce or go missing. A restart rebuilds the queues from the database.

PostgreSQL keeps the ownership connection pinned. A separate connection checks the owner's PID, start time and session lock. Event writes for different executions and contexts use the business pool. Each takes a shared installation lock and its own stream lock, then verifies ownership. Admission, quota, lifecycle changes and takeover retain the exclusive installation lock. A new owner waits for earlier stream writes to finish. [The fleet gateway](../fleet.md) distributes new work across independent installations.

## From command admission to the last byte

The [command handler](../../crates/control/src/api.rs) accepts a `CommandSpec` under an idempotency key scoped to the sandbox. The [execution transaction](../../crates/store/src/executions.rs) validates admission and stores a pending execution. HTTP 202 says nothing about process launch. By contrast, a file read goes through the private worker file route: it checks the sandbox under its lock, calls the original agent and returns the response. There is no execution ID or event history for that read.

The [execution worker](../../crates/control/src/worker/executions.rs) asks the agent to `Inspect` the original execution ID before deciding whether to send `Start`. The [agent](../../crates/agent/src/service.rs) associates an ID with the process specification: an identical retry finds the existing job in that agent; a different specification conflicts. A previously dispatched template startup or a command retained across memory restore has stricter rules: if the expected job is absent, the worker refuses to replay it. This behavior relies on the original runtime identity; it is not a general exactly-once guarantee for arbitrary external effects.

[![The worker commits events, terminal result, cursor and a pending acknowledgement before asking the agent to release its final output.](../site/execution-commit.svg)](../site/execution-commit.svg)

[Open the final-batch sequence at full size (SVG)](../site/execution-commit.svg)

1. **Read.** With committed cursor `k`, the worker requests `Events { id, after: k }`. The agent drops buffered events through `k` and returns the next batch. An inspect reply can already report exit while the last output batch is still unread. The public execution remains nonterminal until its matching `Completed` event arrives.
2. **Commit.** The store rejects gaps, conflicting duplicates and events for a different execution. An identical replay at an already committed sequence is harmless. For the first real terminal batch it saves the events, execution result, cursor `n` and an `execution_output_acks` row together. A successful record requires exit code zero, a finish time, completed cleanup and exactly one matching completion event. A terminal result synthesized by the controller does not schedule a guest buffer release.
3. **Release.** Only after that commit does the worker request `Events { id, after: n }`. An empty reply allows it to delete the acknowledgement. If the reply is lost or the worker restarts here, only this request is retried. The terminal result stays published and the process is not launched again. [Memory capture](../../crates/control/src/worker/snapshots.rs) drains these receipts before copying guest memory. A [restored execution](../../crates/store/src/executions.rs) uses its original agent execution ID and `public cursor + event_offset` for the private request.
4. **Replay to the client.** Public SSE reads **database history**, not the live agent buffer. Reconnect to `GET /v1/executions/{id}/events` with `Last-Event-ID: <execution-uuid>:<sequence>` or `?after=<sequence>`. Another execution's ID, a cursor ahead of stored history, or contradictory query and header cursors are rejected. Check the completed event and the execution result; losing the stream neither cancels the command nor proves success.

## Recovery decisions and how to debug them

| What you observe | What to inspect and why |
| --- | --- |
| Create returned 202; the SDK still waits | Read the create operation and sandbox separately, including `state`, `reason`, `observed_at` and `expires_at`. Follow the original handle in [initial start and reconciliation](../../crates/control/src/worker/lifecycle.rs). A second create with a new key requests a different sandbox. |
| Client disconnected; the runtime still exists | Fetch the execution by its original ID and resume after the last event the client consumed. For worker-side timing, `GOLDENHOOP_TRACE_EXECUTION_DISPATCH=1` enables structured dispatch phases keyed by sandbox and execution IDs in the [execution worker](../../crates/control/src/worker/executions.rs). |
| A command succeeded but `execution_output_ack_deferred` was logged | The result is committed. Check connectivity to the original agent; its pending receipt identifies the final cursor. Retrying the command would conflate execution with releasing memory. |
| A stateful interpreter logs `context_event_commit_deferred` | A [context event store error](../../crates/store/src/contexts/events.rs) is not evidence of invalid guest events. The [context worker](../../crates/control/src/worker/contexts.rs) ends this pass and reloads the committed cursor. A proven identity or sequence conflict takes the protective stop path instead. |
| A PostgreSQL worker reports `worker_ownership_unverified` | The [read-only observer](../../crates/store/src/postgres/worker.rs) checks the original writer's PID, backend start time, database and advisory lock; a busy writer alone does not prove loss. New dispatch pauses on an inconclusive check. [The monitor](../../crates/control/src/metadata.rs) stops the worker on confirmed loss or when ownership cannot be verified within its grace period. A new session cannot silently replace the lock holder. |
| Delete accepted; quota is still charged | Read `cleanup` in addition to the operation. Look for an unconfirmed original runtime, mount, child or network collection. [The store](../../crates/store/src/lifecycle.rs) refuses to mark a live sandbox collected. Expiry continues while paused; it does not prove that host resources have already gone. |

## Tests to read before changing these boundaries

- [Store durability tests](../../crates/store/tests/durability.rs): concurrent idempotency, stale observations after deletion, and atomic completion. To run this layer locally: `cargo test -p goldenhoop-store --test durability`.
- [Restored execution tests](../../crates/control/src/worker/restorations/tests.rs) and [snapshot tests](../../crates/control/src/worker/snapshots/tests.rs): the worker restarts or loses an acknowledgement reply, or drains acknowledgements before capturing a guest. These are controlled failure cases, distinct from a real backend run.
- [HTTP runtime contract](../../tests/api_contract.py) and [code-context runtime contract](../../tests/api_context_contract.py): use an actual sandbox to check side effects across worker restarts and interpreter state after a failed event commit. Select the appropriate runtime fixture from the [verification guide](verification.md).
