# Allocation from immutable template versions

[简体中文](template-allocations.zh-CN.md)

[Actual public allocation is accepted at652a0de](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m4-template-allocation-native-acceptance.json).
[KVM run46226607177](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m4-template-allocation-native-46226607177-archive.json)
passes19 groups on491 Git-exact inputs, including all466 frozen software inputs.
[Main CI1013 Rust/86 SDK](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m4-template-allocation-admission-main-ci-46226501343.json)
passes at the same source. Two explicit old/current-version targets preserve
their exact defaults, copy receipts and operations through an unacknowledged
copy/retirement barrier, lost original worker reply, all-pin/source GC and
full-capacity manager/worker recovery. Independent writes, target-scoped UID1000
commands and exact Python/Rust CLI retry pass. Seven generations, three target
references, three disks, five pins, both original targets and provider/fixture
objects have positive collection.

The [initial failure](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m4-template-allocation-native-46223960325-archive.json)
and Complete collection remain retained. Ordered admission respects the single
nonblocking native content verifier; the original private503 cause remains
unconfirmed. Bounded host-side exchange/worker errors now preserve diagnostics
while public projections remain redacted. [Software validation](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m4-template-allocation-admission-local-validation.json)
passes405 Windows Rust/43 SDK and205 GNU component tests, including public API
transport through the actual authenticated Worker router.

The public contract allocates the exact defaults of one explicitly selected
Ready version. It never resolves a moving current pointer or accepts source,
profile, startup or target overrides in an allocation request. Actual acceptance
applies to this explicit-version allocation scope. Actual startup acceptance, volumes
and complete M4-M6 remain required.

| Operation | Route | Grant |
| --- | --- | --- |
| Allocate | `POST /v1/templates/{id}/allocations` | `write`, `template_use`, resources `all` |
| Inspect original allocation | `GET /v1/sandboxes/{id}/template-allocation` | `read` on the target sandbox |

The create body is `{"version_id":"<immutable-version-uuid>"}` with a required
`Idempotency-Key`. Catalog management continues to require the separate
`templates` grant. Allocation replies contain only `template_id`, `version_id`,
`version_sha256`, `sandbox`, `operation`, and optional `startup` Execution;
content-only responses omit `startup`. Its ID belongs to the original target
and survives exact retries and retirement. Native handles, references and
receipts remain host-side. Original target-scoped operation reads work without
catalog authority. Backend diagnostic text is redacted from allocation,
operation and sandbox views while typed errors and lifecycle state are retained.

Rust exposes `allocate_template_version` and `template_allocation`. Python
exposes the same methods on sync/async clients with `AllocateTemplateVersion`.
Cancellation or a lost reply preserves the caller's original version/key; an
exact retry returns the original target before worker/profile availability is
checked. Retrying a changed version under that key conflicts.

```sh
goldenhoop templates allocate TEMPLATE_ID --version VERSION_ID --idempotency-key ORIGINAL_KEY
goldenhoop templates allocation SANDBOX_ID
```

The CLI prints the key before RPC and target/operation IDs after admission,
plus the original startup execution ID when present.
Default waiting requires a succeeded original operation and the same target
confirmed Running, with pending cleanup and an unexpired lifetime. A startup
must retain its original UUID and have Running or finite Succeeded/exit0/Complete
observations. A succeeded historical allocation operation cannot hide a later
Unknown, failed or cancelled startup. `--no-wait`
returns the accepted record. A timeout or failed operation does not delete an
instance or claim completed cleanup.

Admission binds an explicit Ready template version to one new rootfs
target and operation in a single SQLite write transaction. It freezes the full
original version/pin/restoration digests and exact machine defaults. A changed
current pointer cannot redirect an accepted request or prevent explicit use of
an older Ready version. Exact retries resolve before live availability and
retirement checks, including after target and source collection. Failed
admission rolls back the sandbox, reference and idempotency reservation together.

Schema 24 adds immutable allocation identities without relabeling existing
snapshot restorations. Native copies reuse the original rootfs restoration
reconciliation and operation kind (`snapshot_restore`). A startup-bearing
version also binds its fresh original startup execution atomically. Allocation
does not create retained-memory execution bindings, reopen a source VM or look up a collected
prepared-image job. Closed legacy content-only versions cannot acquire this
authority. Worker admission confirms the existing original native hold and
freshly verifies its bytes before the target transaction. Retirement committed
during verification prevents admission. Pending-copy reconciliation requires
the original pin, while an acknowledged independent copy can reconcile after
pin closure. No source VM or image preparation job is reopened.

Retirement first prevents new admission, then waits for every accepted target's
validated independent-copy receipt or positive original-target collection.
Worker reconciliation checks this before native pin closure. The store checks
again before recording closure; SQL guards prevent premature version release
and regression of acknowledged target copies/closures. Desired termination,
failed operations, missing replies and process death cannot release a hold.
Original version, target and operation identities remain durable after restart.

The resource-lifetime principle follows the comparison with
[containerd leases](https://github.com/containerd/containerd/blob/0e1fb1bf00c3e690e13e2447cd034db9ed4f96fb/docs/garbage-collection.md):
content must remain referenced while a future consumer still needs it. Native
permanent closure requires its own acknowledgement rather than containerd's
lease expiry behavior. The pinned upstream review is retained in
[catalog probe diagnosis](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m4-template-catalog-probe-recovery-diagnosis.json).

Six store contracts exercise concurrent replay, allocation/retirement races,
failure rollback, current-pointer changes, crossed copy receipts, corruption,
actual database reopen and schema 23 migration. A worker contract verifies that
cancelled operations and restart cannot send native close before the original
target is positively collected. Their runtime receipts are synthetic.

Exact-content native startup capability, volumes and combined M4-M6 acceptance
remain required. The public allocation gate covers the two independent targets,
original lost reply/retirement barrier, source GC and full-capacity recovery above;
the full retained native regression remains a combined-stage gate.

Four worker, three HTTP, two Rust SDK, one actual CLI and three Python contracts
exercise native hold refusal, retirement during verification, target-scoped
grants, exact retries with an offline worker, safe projections, crossed replies,
transport cancellation and refusal of false CLI readiness. These use synthetic
native receipts. GNU checks focus on changed components; the unchanged
privileged native fault suite remains a stage gate, with its complete baseline
retained at the preceding private-reference source.
