# Immutable template target references

Private admission binds an explicit Ready template version to one new rootfs
target and operation in a single SQLite write transaction. It freezes the full
original version/pin/restoration digests and exact machine defaults. A changed
current pointer cannot redirect an accepted request or prevent explicit use of
an older Ready version. Exact retries resolve before live availability and
retirement checks, including after target and source collection. Failed
admission rolls back the sandbox, reference and idempotency reservation together.

Schema 24 adds immutable allocation identities without relabeling existing
snapshot restorations. Native copies reuse the original rootfs restoration
reconciliation and operation kind (`snapshot_restore`); allocation does not
create memory/execution bindings, reopen a source VM or look up a collected
prepared-image job. Closed legacy content-only versions cannot acquire this
authority. There is no public allocation route or advertised template execution
capability in this increment.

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
[catalog probe diagnosis](evidence/m4-template-catalog-probe-recovery-diagnosis.json).

Six store contracts exercise concurrent replay, allocation/retirement races,
failure rollback, current-pointer changes, crossed copy receipts, corruption,
actual database reopen and schema 23 migration. A worker contract verifies that
cancelled operations and restart cannot send native close before the original
target is positively collected. Their runtime receipts are synthetic.

Required next steps remain public allocation authorization and projections,
original native-hold preflight, REST/Rust/Python/CLI, actual independent target disks after image/source GC,
lost copy replies, cancellation/retirement races, full-capacity manager/worker
recovery, per-task startup ownership, volumes and combined M4-M6 acceptance.
