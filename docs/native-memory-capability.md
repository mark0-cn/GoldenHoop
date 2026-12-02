# Native memory capability

[Prepared-memory continuation](prepared-memory.md) is accepted by17 actual KVM
groups with Complete collection on sourcedc67118. It covers direct and
rootfs-derived prepared sources with sealed source/boot proofs. The older
configured-baseline metadata increment below did not admit prepared sources.

Original rootfs provenance is [sealed through memory restoration](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-memory-origin-main-acceptance-summary.json).
New captures reserve their validated configured/prepared origin before effects,
store it in the immutable memory manifest/reference and require the same origin
at publication and single-use restore claim. Original image identity remains
separate from the current captured disk digest. Legacy absent-origin records keep
their original private reference. This metadata does not authorize a prepared
memory source; prepared-memory admission remained disabled at that accepted cut.

The increment passes893 Rust/72 SDK CI checks and14 actual configured-baseline
KVM groups with Complete collection. Actual restoration retains configured
origin while continuing RAM/commands and preserving backing lifetime. Prepared
memory continuation and combined M4 stage acceptance remain separate gates.

`local-firecracker` advertises `memory_snapshot` only when checkpoint storage is
configured and an actual native continuation probe has passed for the exact
configuration, host boot and PID namespace. Basic command/file/pause support does
not imply memory support. A failed or uncollected probe leaves memory support
absent while preserving independently verified basic support.

For the reference baseline image, enable storage in the existing native driver
configuration with `"checkpoints": {"max_bytes": 4294967296, "max_checkpoints": 2}`.
Size the byte budget for both captured files and restored target backing, and
the count budget for concurrent captures. A setting alone does not grant support:
the worker must complete its real startup probe. Operators can inspect the private
probe receipt's bounded `error` field when memory support remains absent.
The private `collection_errors` and `observation_errors` histories each retain at
most eight bounded entries. The durable `step` identifies the active check even
when later cleanup discovers a checkpoint reference. Only file-lock contention
is a retryable busy observation: the probe continues inspecting its same original
capture within the existing120-second deadline. Ready still requires the writer's
lease to be released and all content to be verified. Source collection retains
its original stop/absence contract and raw private diagnostics.

The manager publishes a private probe intent before allocating anything. It
starts one original guest command that generates a random token in guest RAM,
writes a one-time disk marker, and waits for a release file. It captures the live
source, positively collects that source, and restores one new native generation.
The restored original command must keep its ID and start time, see the disk
payload and single marker, and print the original RAM token after release. The
manager never sends Start to that target. Execution completion requires explicit
success, exit code zero and completed descendant cleanup.

Support is recorded only after positive source and target collection, permanent
target closure and snapshot object/quota collection. Completed receipts are
private evidence under `memory-probes`; they contain no workload launch authority.
An interrupted probe is recovered by collecting its original owners, without
continuing the interrupted experiment. An exact completed receipt can be reused
on the same configuration/boot only after re-observing physical collection,
closure and zero snapshot reservation. Probes are serialized within the manager.

Public restore requests preserve the expected original native source handle in
their private target binding and request digest. A validly encoded handle for
another generation fails against the captured manifest before target allocation
or claim. Optional absent bindings preserve legacy private request serialization
and digest; they do not acquire stronger public source proof.

Temporary native VM capacity and capture validation slot pressure keep the
original pending target, operation and references. They can reconcile on the
same idempotency key until TTL or cancellation. Invalid identity, unsupported
constraints and missing retained executions still fail and require collection.
Host artifact retention remains a composed worker capability; it does not become
a native guest capability during restoration.

`firecracker-memory-public.yml` is the separate actual KVM gate. It exercises the
real API, Python SDK and Rust CLI: probed capability, capture source fencing,
explicit source collection, foreign generation refusal, all-resource restoration
creation, exact new-target grants, stable retry, retained execution IDs/events/
cancel, manager SIGKILL/reconnect, RAM/disk continuation and physical VM/object
collection. Normal commands serialize within each sandbox, as described in [the agent
contract](agent.md). The gate uses separate source/restore pairs for successful
RAM continuation and retained running-job cancellation. Its evidence binds the
source and all runtime inputs. A skipped or
failed run is unverified; compilation and synthetic fixtures are not KVM evidence.

[Actual run46116996541](https://github.com/mark0-cn/GoldenHoop/actions/runs/46116996541)
passes14 groups with399 verified inputs and Complete collection on the configured
baseline image. The [acceptance summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-public-memory-acceptance-summary.json)
also binds matching392-input full Windows/Ubuntu CI, explicit RAM-job success and
separate retained cancellation. The gate does not establish guest wall-clock
synchronization; retained guest timestamps are distinct from host observations.

This gate covers public memory continuation. Rootfs/volume snapshots, templates,
combined M4 acceptance and complete M5-M6 remain separate required work.
