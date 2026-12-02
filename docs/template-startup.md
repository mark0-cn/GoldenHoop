# Template startup execution and continuation

Public native startup is [accepted at a2ce7f7](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-native-acceptance.json)
and integrated on main. [CI46254083593](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-native-candidate-ci-46254083593.json)
passes1079 Rust/86 SDK checks on481 Git-exact product inputs.
[Actual KVM46254150962](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-native-46254150962-archive.json)
passes all19 groups, including13 public groups, with510 immutable source checks.
Complete collection verifies16 VM generations, eight rootfs target references,
six version pins, two rootfs content disks and two checkpoints. This accepts the
public startup component. Volumes, combined M4 and all M5-M6 remain required.

## Capability and captured authority

A native profile advertises TemplateStartup only after its current protected
rootfs probe has checked independent task ownership against the complete
configured boot contract and positively collected its original effects. Old
format1/basic-only, failed task, changed context/boot and uncollected proofs
cannot enable it. Native create admits the feature only from that observed
profile; unsupported features and resource limits still reject before effects.
Docker's serial ownership mode supplies no startup authority.

The authenticated TaskOwnership request derives its result from the agent's
actually opened/probed rooted cgroup2 mode and four parallel-command limit. It
carries no host identity or credential. A version-only Ping or unknown old method
does not qualify. Capture obtains this bounded observation through PID1's
connection to the root-owned agent after admission drains and before freezing.
Transport uncertainty fails capture. Format1 retains old hashes without new
authority; format2 binds the observed mode to the original source and barrier.

Fresh pin verification binds the complete immutable publication request, source
reference and protected RootfsBoot digest: kernel, agent, init, configuration,
control port and workload PID configuration. Prepared origins retain their own
configuration digest. Publication and new allocation require current independent
task evidence and fresh Held content verification. Inspection or a saved JSON
receipt cannot substitute for a fresh typed verification; closure grants no new
startup authority.

Publication/new allocation compose the live native profile with the same worker's
separately probed host Artifacts support. This requires available registered
storage and live native Files/Available. All other backend checks remain live.
Missing storage refuses new effects; already admitted exact retries keep their
original target, operation and execution UUIDs.

## Public identity and lifecycle

Allocation responses include an optional `startup` Execution. Content-only
responses omit it and older responses still decode. Exact retries retain the
original execution, target and operation after retirement or collection. Existing
execution GET, cancellation and SSE routes require the target sandbox's read or
execute grant. Source or catalog authority alone cannot read/cancel the startup.
Public views redact private diagnostics while preserving stored evidence, exit
code, timestamps and output.

Rust and Python sync/async clients validate target identity and launch/terminal
observations. The CLI prints `startup_execution_id`; waiting checks that same
execution and refuses Pending/Unknown or unsuccessful startup even if the
historical allocation operation succeeded. Running records launch. Finite
Succeeded requires exit0 and Complete cleanup. Neither proves application health.

Schema25 fixes the target and startup execution in one transaction. Forward
schema26 preserves their UUIDs/v1 hashes and adds captured execution lineage and
original observed start time. SQL guards retain identity/spec, spent dispatch,
acknowledgement and start time; reads validate the original allocation/version,
command and execution payload. Before initial Start, an immediate transaction
checks the independent copy/handle, lifetime, desired state and snapshot fence,
then permanently spends dispatch. Exactly one caller receives that permit.

A lost reply is reconciled by Inspect on the same execution. Missing previously
dispatched work, including a crash before the RPC was sent, fails and collects the
original target. It never authorizes another Start. Raw guest executions carry
no host sandbox UUID; the host validates the authenticated original handle/task
and projects the public identity through its stored binding.

Activation waits for authenticated original status/events to persist and become
acknowledged. A resident can be Running; a finite startup can already be Succeeded
with exit0 and Complete cleanup. Ordinary work requires a Running target and an
acknowledged eligible startup. Unknown or cancellation closes new admission.
Later Failed, Cancelled or TimedOut startup collects the whole original target,
retaining its immutable terminal execution while collection remains uncertain.
Paused startup is still bounded by its original absolute deadline, independently
of the worker and manager processes.

## Captured memory continuation

SnapshotRestored exposes `executions`: original source execution IDs mapped to
fresh public Execution records. It does not use the allocation response's
`startup` field. A retained startup receives a fresh public UUID while its captured
agent UUID, agent sandbox identity, start time and event offset remain authority.
The v2 startup binding includes that retained lineage and original allocation/
version identity. Chained continuation preserves it; changed identity/cursor
refuses. The worker synchronizes the retained task before activation and never
Starts it again. A startup already completed successfully before capture is
historical and is not recreated. Later failure collects its original continuation
target before backing data can be released.

The accepted actual gate proves unacknowledged original Start recovery after a
real worker SIGKILL with no injected product-row writes; ordinary same-UID work
and scoped setsid cancellation beside a resident; two independent residents after
source image/VM/content and all six pins are collected; full-capacity manager/
worker recovery; fresh public continuation with original RAM nonce/start time,
continuation recovery without replay, and exit17 with original VM collection
before checkpoint GC. Original IDs, one-shot side effects and physical absence
are checked against runtime observations.

## Verification and history

The [local software freeze](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-native-ready-validation.json)
passes430 Windows Rust/43 SDK and297 GNU cases on481 matching inputs, workspace
format/strict all-target lint and schema equality. These software records predate
actual acceptance and retain that original scope. The actual workflow is
[firecracker-template-startup.yml](../.github/workflows/firecracker-template-startup.yml).
The existing allocation workflow also selects it with `contract=startup`; its
default allocation contract remains unchanged.

All four original public failures remain unchanged: [host Artifacts composition](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-native-46245726555-archive.json),
[observed native admission](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-native-46248478303-archive.json),
[raw guest identity assertion](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-native-46250989420-archive.json)
and [restoration response projection](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-native-46252801050-archive.json).
The last correction uses the original actual response and five invalid-mapping/
shape refusals. The original GNU database-open cause remains unconfirmed; its
same-source diagnostic/full rechecks passed without production SQLite changes.
[Private captured-task acceptance](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-native-acceptance.json),
[task ownership](guest-task-ownership.md), and the pinned
[Tokio review](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-dispatch-upstream-review.json) and
[OpenSandbox review](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-bindings-upstream-review.json)
retain their own scopes. Launch remains separate from application health.

Actual run resources and owned local check images are collected. Six historical
local crash-fixture directories remain after automatic approval rejected their
recursive and bounded per-file deletion. Their receipts prohibit retries; fresh
fixtures close their stores/directories and confirm absence. Combined stage
regression and complete M4-M6 acceptance are still required.
