# Stateful workloads and durable dispatch

[简体中文](workloads.zh-CN.md)

See [clients](../clients.md) for how to run a command, an interactive session
or a stateful context, and [code language configuration](../code-languages.md)
for the image and probe contract.

## Stateful code contexts

The [agent](../../crates/agent) and [Jupyter adapters](../../crates/jupyter)
use private authenticated kernel transport. Contexts have separate
interpreter identities and bounded, sequenced requests. Kernel connection
material stays outside the workload-visible workspace. Each configured
language requires a successful stateful probe on the actual image and
profile. Executing a one-shot interpreter is not acceptance of a context;
missing dependencies or an unavailable transport must not select a
different language.

Require a matching authenticated reply and idle event to complete a run.
Interpreter results are separate from OS process status. Persist public
event cursors and outcomes before acknowledging source events. A
disconnect does not cancel or retry a remote run. A cancel closes the
affected context and requires kernel, descendant and private file
collection. Uncertain collection keeps the context charged until the
worker verifies resource absence.

The [language contract test](../../tests/language_contract.py) checks
retained state, protocol observations and resource collection. The TSLab
fixture [pins the bind-order change](../../images/languages/patches/tslab-1.0.19-bind-ready.json)
and [tests the socket initialization order](../../tests/tslab_bind_contract.cjs).
Those checks complement the actual runtime probe.

## Durable dispatch

The [control service](../../crates/control), [store](../../crates/store)
and [Kubernetes operator](../../crates/kubernetes) distinguish committed
intent, dispatch, observed runtime identity and completion. Use durable
operation identities and idempotency keys for replay. Recover the original
dispatch after interruption; do not assume that a lost reply means the
operation was not executed. Fence stale actors and retain the original
runtime identity until collection is confirmed. The
[PostgreSQL read/write contract](../control.md#postgresql-metadata) and
[persistent state](../store.md) describe deployment and acknowledgement
recovery.
