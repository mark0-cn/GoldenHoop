# Template startup execution binding

This private increment fixes a fresh startup execution in the same SQLite
transaction as the original template target and restoration operation. It does
not schedule startup or enable it on any live runtime profile. Public requests
containing startup remain UnsupportedCapability until the worker, clients and
actual acceptance are complete.

[Matching frozen software checks](evidence/m4-template-startup-bindings-local-validation.json)
pass409 Windows Rust/43 SDK and142 GNU store/core/protocol tests, formatting
and strict workspace/all-target lint on470 inputs. The GNU check image is
positively collected. Four new SQLite contracts cover the binding; the initial
schema-assertion failure and corrected historical downgrade fixtures are retained.

Schema25 adds a retained binding between the original target, explicit frozen
version, fresh execution UUID, version hash, command hash and a domain-separated
binding hash. Each allocation key resolves its original target and execution
before current availability or retirement checks. A different key receives a
different target and execution. A rejected current capability ceiling rolls back
the target, command and idempotency reservation together.

The existing execution table holds the original pending CommandSpec. The
ordinary command path still requires a Running sandbox before using the shared
transaction-local insertion helper. SQL guards prevent startup identity/command
mutation, deletion and regression of future dispatch/acknowledgement flags.
Reads revalidate the frozen version, original allocation and execution binding.
Neither a copied runtime disk nor a successful ping can bypass the activation
fence: a startup-bearing version needs its original acknowledged execution and
observed Running or Succeeded/exit0/Complete status. A missing binding refuses
activation even after its SQL retention trigger is deliberately removed.

The [pinned OpenSandbox source review](evidence/m4-template-startup-bindings-upstream-review.json)
informs preservation of the original command and separation of entrypoint launch
from endpoint/health waiting. Its Docker/SDK implementation does not establish
GoldenHoop's SQLite, cgroup or guest behavior. Local tests exercise actual SQLite
concurrent retries, reopen after retirement, full admission rollback, original
command retention, activation refusal and schema24 upgrade; backend receipts are
synthetic and no startup workload executes.

Required next work is worker dispatch fencing before RPC, inspection after lost
replies without replay, startup status in public responses and clients, explicit
failure/cancellation/TTL policy, pause/rootfs/memory continuation integration and
actual guest startup acceptance. Memory-retained execution IDs must never grant
a fresh Start. Application health needs an explicit future contract; process
launch alone cannot establish it. Volumes and full M4-M6 remain required.
